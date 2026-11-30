use chrono::Utc;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::{
    commands::AppState,
    instrument::Instrument,
    kline::{KlinePeriod, parse_bar_timestamp},
    watchlist::with_database,
};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Anchor {
    time: String,
    price: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Drawing {
    id: i64,
    period: String,
    tool: String,
    anchors: Vec<Anchor>,
    saved_at: i64,
}

fn anchor_count(tool: &str) -> Option<usize> {
    Some(match tool {
        "horizontal" | "vertical" | "cross" => 1,
        "measure" | "trend" | "ray" | "retracement" | "circle" | "long" | "short" | "gann" => 2,
        "extension" | "channel" | "forecast" => 3,
        "predict3" => 4,
        "impulse5" => 6,
        _ => return None,
    })
}

fn read_drawings(conn: &Connection, key: &str) -> anyhow::Result<Vec<Drawing>> {
    let mut statement = conn.prepare(
        "SELECT id, period, tool, anchors, saved_at FROM chart_drawing
         WHERE instrument_key=? ORDER BY saved_at DESC, id DESC",
    )?;
    let rows = statement.query_map([key], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get::<_, String>(3)?,
            row.get(4)?,
        ))
    })?;
    rows.map(|row| {
        let (id, period, tool, anchors, saved_at) = row?;
        Ok(Drawing {
            id,
            period,
            tool,
            anchors: serde_json::from_str(&anchors)?,
            saved_at,
        })
    })
    .collect()
}

fn save_drawing(
    conn: &Connection,
    key: &str,
    period: KlinePeriod,
    tool: String,
    anchors: Vec<Anchor>,
    id: Option<i64>,
) -> anyhow::Result<Drawing> {
    let valid = anchor_count(&tool) == Some(anchors.len())
        && anchors.iter().all(|a| {
            parse_bar_timestamp(&a.time, period).is_some() && a.price.is_finite() && a.price > 0.0
        })
        && (!matches!(tool.as_str(), "impulse5" | "predict3")
            || anchors.windows(2).all(|a| a[0].time < a[1].time));
    anyhow::ensure!(valid, "绘图工具或锚点无效。");
    let period = period.code().to_string();
    let saved_at = Utc::now().timestamp();
    let payload = serde_json::to_string(&anchors)?;
    let id = if let Some(id) = id {
        let updated = conn.execute(
            "UPDATE chart_drawing SET anchors=?,saved_at=? WHERE id=? AND instrument_key=? AND period=? AND tool=?",
            params![payload, saved_at, id, key, period, tool],
        )?;
        anyhow::ensure!(updated == 1, "该画线已删除或不属于当前 K 线。");
        id
    } else {
        conn.execute(
            "INSERT INTO chart_drawing (instrument_key,period,tool,anchors,saved_at) VALUES (?,?,?,?,?)",
            params![key, period, tool, payload, saved_at],
        )?;
        conn.last_insert_rowid()
    };
    Ok(Drawing {
        id,
        period,
        tool,
        anchors,
        saved_at,
    })
}

#[tauri::command]
pub(crate) async fn chart_drawings(
    instrument_key: String,
    state: State<'_, AppState>,
) -> Result<Vec<Drawing>, String> {
    let key = Instrument::lookup(&instrument_key)?.storage_key();
    with_database(state.database_path.clone(), move |conn| {
        read_drawings(conn, &key)
    })
    .await
}

#[tauri::command]
pub(crate) async fn chart_save_drawing(
    instrument_key: String,
    period: String,
    tool: String,
    anchors: Vec<Anchor>,
    id: Option<i64>,
    state: State<'_, AppState>,
) -> Result<Drawing, String> {
    let key = Instrument::lookup(&instrument_key)?.storage_key();
    let period = KlinePeriod::parse(&period)?;
    with_database(state.database_path.clone(), move |conn| {
        save_drawing(conn, &key, period, tool, anchors, id)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawings_restore_across_database_reopens_and_reject_cross_scope_edits() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("stock.sqlite3");
        let key = "SZ:stock:002241";
        let anchors = || {
            vec![Anchor {
                time: "2026-11-27".into(),
                price: 23.18,
            }]
        };
        let drawing = {
            let conn = crate::watchlist::open(&path).unwrap();
            save_drawing(
                &conn,
                key,
                KlinePeriod::Day,
                "horizontal".into(),
                anchors(),
                None,
            )
            .unwrap()
        };
        let conn = crate::watchlist::open(&path).unwrap();
        let saved = read_drawings(&conn, key).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].period, "101");
        assert_eq!(saved[0].anchors[0].price, 23.18);
        assert!(
            save_drawing(
                &conn,
                key,
                KlinePeriod::Week,
                "horizontal".into(),
                anchors(),
                Some(drawing.id)
            )
            .is_err()
        );
        assert!(
            save_drawing(
                &conn,
                "SH:index:000001",
                KlinePeriod::Day,
                "horizontal".into(),
                anchors(),
                Some(drawing.id)
            )
            .is_err()
        );
    }
}

#[tauri::command]
pub(crate) async fn chart_delete_drawings(
    instrument_key: String,
    id: Option<i64>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let key = Instrument::lookup(&instrument_key)?.storage_key();
    with_database(state.database_path.clone(), move |conn| {
        if let Some(id) = id {
            conn.execute(
                "DELETE FROM chart_drawing WHERE instrument_key=? AND id=?",
                params![key, id],
            )?;
        } else {
            conn.execute("DELETE FROM chart_drawing WHERE instrument_key=?", [key])?;
        }
        Ok(())
    })
    .await
}
