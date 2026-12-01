use std::collections::{HashMap, HashSet};

use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::{alerts, commands::AppState, instrument::Instrument, tray, watchlist::with_database};

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LabelKind {
    Group,
    Concept,
}

impl LabelKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Concept => "concept",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Label {
    id: i64,
    kind: LabelKind,
    name: String,
    sort_order: i64,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Holding {
    cost_price: f64,
    shares: i64,
    entry_price: f64,
    take_profit: f64,
    stop_loss: f64,
    sort_order: i64,
    change_alert: f64,
    price_alert: f64,
    price_below: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Asset {
    key: String,
    #[serde(flatten)]
    holding: Holding,
    labels: Vec<i64>,
}

#[derive(Serialize)]
pub(crate) struct Snapshot {
    labels: Vec<Label>,
    assets: Vec<Asset>,
    alerts: Vec<alerts::PriceAlert>,
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Change {
    Holding {
        key: String,
        holding: Holding,
        #[serde(default)]
        update_change_alert: bool,
        #[serde(default)]
        update_price_alert: bool,
    },
    Reorder {
        keys: Vec<String>,
    },
    SaveLabel {
        id: Option<i64>,
        kind: LabelKind,
        name: String,
        sort_order: i64,
        attach: Option<String>,
    },
    DeleteLabel {
        id: i64,
    },
    MoveLabel {
        id: i64,
        offset: i8,
    },
    AssignLabel {
        keys: Vec<String>,
        id: i64,
        checked: bool,
    },
}

fn snapshot(conn: &Connection) -> Result<Snapshot> {
    let mut statement = conn
        .prepare("SELECT id, kind, name, sort_order FROM watch_labels ORDER BY sort_order, id")?;
    let labels = statement
        .query_map([], |row| {
            Ok(Label {
                id: row.get(0)?,
                kind: if row.get::<_, String>(1)? == "group" {
                    LabelKind::Group
                } else {
                    LabelKind::Concept
                },
                name: row.get(2)?,
                sort_order: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut statement = conn.prepare(
        "SELECT w.id, w.market || ':' || w.kind || ':' || w.symbol, w.cost_price, w.shares, w.entry_price,
                w.take_profit, w.stop_loss, w.sort_order, COALESCE(p.threshold,0), COALESCE(c.threshold,d.threshold,0),
                COALESCE(p.rule_type = 'price_below',0)
           FROM watchlist w
           LEFT JOIN price_alerts p ON p.watch_shortcut = 'price' AND p.market=w.market AND p.kind=w.kind AND p.symbol=w.symbol AND p.removed_at IS NULL
           LEFT JOIN price_alerts c ON c.watch_shortcut = 'change_up' AND c.market=w.market AND c.kind=w.kind AND c.symbol=w.symbol AND c.removed_at IS NULL
           LEFT JOIN price_alerts d ON d.watch_shortcut = 'change_down' AND d.market=w.market AND d.kind=w.kind AND d.symbol=w.symbol AND d.removed_at IS NULL
          WHERE w.removed_at IS NULL ORDER BY w.sort_order, w.id",
    )?;
    let mut assignments: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut members = conn.prepare("SELECT watch_id, label_id FROM watch_label_members")?;
    for pair in members.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))? {
        let (watch, label) = pair?;
        assignments.entry(watch).or_default().push(label);
    }
    let assets = statement
        .query_map([], |row| {
            Ok(Asset {
                key: row.get(1)?,
                holding: Holding {
                    cost_price: row.get(2)?,
                    shares: row.get(3)?,
                    entry_price: row.get(4)?,
                    take_profit: row.get(5)?,
                    stop_loss: row.get(6)?,
                    sort_order: row.get(7)?,
                    price_alert: row.get(8)?,
                    change_alert: row.get(9)?,
                    price_below: row.get(10)?,
                },
                labels: assignments
                    .remove(&row.get::<_, i64>(0)?)
                    .unwrap_or_default(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Snapshot {
        labels,
        assets,
        alerts: alerts::list_alerts(conn)?,
    })
}

fn watch_id(conn: &Connection, instrument: &Instrument) -> Result<i64> {
    conn.query_row(
        "SELECT id FROM watchlist WHERE market=? AND kind=? AND symbol=? AND removed_at IS NULL",
        params![instrument.market, instrument.kind, instrument.symbol],
        |row| row.get(0),
    )
    .map_err(|error| match error {
        rusqlite::Error::QueryReturnedNoRows => anyhow::anyhow!("请先将该标的加入自选。"),
        other => other.into(),
    })
}

fn shortcut(
    tx: &Transaction<'_>,
    instrument: &Instrument,
    slot: &str,
    rule: &str,
    threshold: f64,
) -> Result<()> {
    let existing: Option<(i64, String, f64)> = tx.query_row(
        "SELECT id, rule_type, threshold FROM price_alerts WHERE market=? AND kind=? AND symbol=? AND watch_shortcut=? AND removed_at IS NULL",
        params![instrument.market, instrument.kind, instrument.symbol, slot],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?;
    match existing {
        Some((id, _, _)) if threshold == 0.0 => {
            tx.execute(
                "UPDATE price_alerts SET enabled=0, removed_at=CURRENT_TIMESTAMP WHERE id=?",
                [id],
            )?;
        }
        Some((id, old_rule, old_threshold)) if old_rule != rule || old_threshold != threshold => {
            tx.execute(
                "UPDATE price_alerts SET rule_type=?, threshold=?, enabled=1, last_triggered_at=NULL, last_triggered_date=NULL WHERE id=?",
                params![rule, threshold, id],
            )?;
        }
        None if threshold > 0.0 => {
            tx.execute(
                "INSERT INTO price_alerts(market,kind,symbol,name,rule_type,threshold,watch_shortcut) VALUES(?,?,?,?,?,?,?)",
                params![instrument.market, instrument.kind, instrument.symbol, instrument.name, rule, threshold, slot],
            )?;
        }
        _ => {}
    }
    Ok(())
}

fn apply(conn: &mut Connection, change: Change) -> Result<Snapshot> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match change {
        Change::Holding {
            key,
            holding: h,
            update_change_alert,
            update_price_alert,
        } => {
            ensure!(
                h.shares >= 0
                    && h.sort_order >= 0
                    && [
                        h.cost_price,
                        h.entry_price,
                        h.take_profit,
                        h.stop_loss,
                        h.change_alert,
                        h.price_alert
                    ]
                    .iter()
                    .all(|v| v.is_finite() && *v >= 0.0),
                "持仓、价格、提醒和排序须为非负数。"
            );
            let inst = Instrument::lookup(&key).map_err(anyhow::Error::msg)?;
            let id = watch_id(&tx, &inst)?;
            tx.execute(
                "UPDATE watchlist SET cost_price=?, shares=?, entry_price=?, take_profit=?, stop_loss=?, sort_order=? WHERE id=?",
                params![h.cost_price, h.shares, h.entry_price, h.take_profit, h.stop_loss, h.sort_order, id],
            )?;
            if update_change_alert {
                shortcut(&tx, &inst, "change_up", "change_pct_up", h.change_alert)?;
                shortcut(&tx, &inst, "change_down", "change_pct_down", h.change_alert)?;
            }
            if update_price_alert {
                shortcut(
                    &tx,
                    &inst,
                    "price",
                    if h.price_below {
                        "price_below"
                    } else {
                        "price_above"
                    },
                    h.price_alert,
                )?;
            }
        }
        Change::Reorder { keys } => {
            let ids = keys
                .iter()
                .map(|key| {
                    let inst = Instrument::lookup(key).map_err(anyhow::Error::msg)?;
                    watch_id(&tx, &inst)
                })
                .collect::<Result<Vec<_>>>()?;
            let selected: HashSet<_> = ids.iter().copied().collect();
            ensure!(ids.len() == selected.len(), "排序标的重复。");
            let all = {
                let mut stmt = tx.prepare(
                    "SELECT id FROM watchlist WHERE removed_at IS NULL ORDER BY sort_order, id",
                )?;
                stmt.query_map([], |row| row.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            let mut order = ids.into_iter();
            for (idx, id) in all
                .into_iter()
                .map(|id| {
                    if selected.contains(&id) {
                        order.next().unwrap_or(id)
                    } else {
                        id
                    }
                })
                .enumerate()
            {
                tx.execute(
                    "UPDATE watchlist SET sort_order=? WHERE id=?",
                    params![idx as i64 + 1, id],
                )?;
            }
        }
        Change::SaveLabel {
            id,
            kind,
            name,
            sort_order,
            attach,
        } => {
            let name = name.trim();
            ensure!(
                !name.is_empty() && name.chars().count() <= 64 && sort_order >= 0,
                "名称须为 1–64 字，排序须为非负数。"
            );
            let key = name.to_lowercase();
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT id FROM watch_labels WHERE kind=? AND name_key=?",
                    params![kind.as_str(), key],
                    |row| row.get(0),
                )
                .optional()?;
            let label = match (id, existing) {
                (Some(id), Some(other)) if id != other => anyhow::bail!("该名称已存在。"),
                (None, Some(other)) if kind == LabelKind::Concept => other,
                (None, Some(_)) => anyhow::bail!("该分组名称已存在。"),
                (id, _) => {
                    let sort: i64 = tx.query_row(
                        "WITH RECURSIVE slot(n) AS (
                            SELECT ?1 UNION ALL SELECT n+1 FROM slot WHERE EXISTS (
                                SELECT 1 FROM watch_labels WHERE kind=?2 AND sort_order=n AND id IS NOT ?3))
                         SELECT MAX(n) FROM slot",
                        params![sort_order, kind.as_str(), id], |row| row.get(0),
                    )?;
                    if let Some(id) = id {
                        ensure!(tx.execute("UPDATE watch_labels SET name=?, name_key=?, sort_order=? WHERE id=? AND kind=?",
                            params![name, key, sort, id, kind.as_str()])? == 1, "标签不存在。");
                        id
                    } else {
                        tx.execute("INSERT INTO watch_labels(kind,name,name_key,sort_order) VALUES(?,?,?,?)",
                            params![kind.as_str(), name, key, sort])?;
                        tx.last_insert_rowid()
                    }
                }
            };
            if let Some(stock) = attach {
                let inst = Instrument::lookup(&stock).map_err(anyhow::Error::msg)?;
                tx.execute(
                    "INSERT OR IGNORE INTO watch_label_members VALUES(?,?)",
                    params![watch_id(&tx, &inst)?, label],
                )?;
            }
        }
        Change::DeleteLabel { id } => {
            tx.execute("DELETE FROM watch_labels WHERE id=?", [id])?;
        }
        Change::MoveLabel { id, offset } => {
            let operator = match offset {
                -1 => "<",
                1 => ">",
                _ => anyhow::bail!("无效的移动方向。"),
            };
            let direction = if offset < 0 { "DESC" } else { "ASC" };
            let neighbor: Option<(i64, i64, i64)> = tx.query_row(
                &format!("SELECT x.id, x.sort_order, y.sort_order FROM watch_labels x JOIN watch_labels y
                    ON x.kind=y.kind AND x.sort_order {operator} y.sort_order WHERE y.id=? ORDER BY x.sort_order {direction} LIMIT 1"),
                [id], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
            ).optional()?;
            if let Some((other, other_sort, own_sort)) = neighbor {
                tx.execute(
                    "UPDATE watch_labels SET sort_order=? WHERE id=?",
                    params![other_sort, id],
                )?;
                tx.execute(
                    "UPDATE watch_labels SET sort_order=? WHERE id=?",
                    params![own_sort, other],
                )?;
            }
        }
        Change::AssignLabel { keys, id, checked } => {
            for key in keys {
                let inst = Instrument::lookup(&key).map_err(anyhow::Error::msg)?;
                let watch = watch_id(&tx, &inst)?;
                if checked {
                    tx.execute(
                        "INSERT OR IGNORE INTO watch_label_members VALUES(?,?)",
                        params![watch, id],
                    )?;
                } else {
                    tx.execute(
                        "DELETE FROM watch_label_members WHERE watch_id=? AND label_id=?",
                        params![watch, id],
                    )?;
                }
            }
        }
    }
    let result = snapshot(&tx)?;
    tx.commit()?;
    Ok(result)
}

#[tauri::command]
pub(crate) async fn watch_assets(state: State<'_, AppState>) -> Result<Snapshot, String> {
    with_database(state.database_path.clone(), |conn| snapshot(conn)).await
}

#[tauri::command]
pub(crate) async fn change_watch_assets(
    change: Change,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Snapshot, String> {
    let snapshot =
        with_database(state.database_path.clone(), move |conn| apply(conn, change)).await?;
    let latest = state
        .latest_alert_event
        .lock()
        .ok()
        .and_then(|event| event.clone());
    tray::refresh_tray(
        &app,
        snapshot.alerts.iter().filter(|alert| alert.enabled).count(),
        latest.as_ref(),
    );
    state.monitor_wake.notify_one();
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watchlist;

    #[test]
    fn labels_holdings_and_shortcuts_round_trip_without_disturbing_hidden_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("asset.sqlite3");
        let mut conn = watchlist::open(&path).unwrap();
        let [first, hidden, third] =
            ["000001.SZ", "002241.SZ", "AAPL.US"].map(|code| Instrument::lookup(code).unwrap());
        watchlist::update(&mut conn, |tx| {
            for inst in [&first, &hidden, &third] {
                watchlist::add(tx, inst, &inst.name)?;
            }
            Ok(())
        })
        .unwrap();
        let key = first.storage_key();
        for kind in [LabelKind::Group, LabelKind::Concept] {
            apply(
                &mut conn,
                Change::SaveLabel {
                    id: None,
                    kind,
                    name: " Core ".into(),
                    sort_order: 1,
                    attach: Some(key.clone()),
                },
            )
            .unwrap();
        }
        let deduped = apply(
            &mut conn,
            Change::SaveLabel {
                id: None,
                kind: LabelKind::Concept,
                name: "core".into(),
                sort_order: 99,
                attach: Some(third.storage_key()),
            },
        )
        .unwrap();
        assert_eq!(deduped.labels.len(), 2);
        assert_eq!(deduped.assets[0].labels.len(), 2);
        apply(
            &mut conn,
            Change::Holding {
                key: key.clone(),
                update_change_alert: true,
                update_price_alert: true,
                holding: Holding {
                    cost_price: 12.5,
                    shares: 100,
                    sort_order: 1,
                    change_alert: 3.0,
                    price_alert: 10.0,
                    price_below: true,
                    ..Holding::default()
                },
            },
        )
        .unwrap();
        apply(
            &mut conn,
            Change::Reorder {
                keys: vec![third.storage_key(), key.clone()],
            },
        )
        .unwrap();
        drop(conn);
        let mut conn = watchlist::open(&path).unwrap();
        let saved = snapshot(&conn).unwrap();
        assert_eq!(
            saved
                .assets
                .iter()
                .map(|a| a.key.as_str())
                .collect::<Vec<_>>(),
            [third.storage_key(), hidden.storage_key(), key.clone()]
        );
        assert_eq!(saved.assets[2].holding.cost_price, 12.5);
        assert_eq!(saved.assets[2].holding.shares, 100);
        assert_eq!(saved.alerts.len(), 3);
        assert!(
            saved
                .alerts
                .iter()
                .any(|rule| rule.rule_type == alerts::AlertRuleType::PriceBelow)
        );
        let up = saved
            .alerts
            .iter()
            .find(|rule| rule.rule_type == alerts::AlertRuleType::ChangePctUp)
            .unwrap();
        alerts::delete_alert(&mut conn, up.id).unwrap();
        let edited = apply(
            &mut conn,
            Change::Holding {
                key: key.clone(),
                holding: Holding {
                    cost_price: 12.5,
                    shares: 200,
                    sort_order: saved.assets[2].holding.sort_order,
                    change_alert: 3.0,
                    price_alert: 10.0,
                    price_below: true,
                    ..Holding::default()
                },
                update_change_alert: false,
                update_price_alert: false,
            },
        )
        .unwrap();
        assert_eq!(edited.assets[2].holding.shares, 200);
        assert_eq!(edited.alerts.len(), 2);
        assert!(
            !edited
                .alerts
                .iter()
                .any(|rule| rule.rule_type == alerts::AlertRuleType::ChangePctUp)
        );
        let group = saved
            .labels
            .iter()
            .find(|l| l.kind == LabelKind::Group)
            .unwrap()
            .id;
        let ungrouped = apply(&mut conn, Change::DeleteLabel { id: group }).unwrap();
        assert_eq!(ungrouped.assets[2].labels.len(), 1);
        watchlist::update(&mut conn, |tx| watchlist::remove(tx, &first)).unwrap();
        let removed = snapshot(&conn).unwrap();
        assert_eq!(removed.assets.len(), 2);
        assert!(removed.alerts.is_empty());
    }
}
