use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

use anyhow::{Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use futures_util::{StreamExt, stream};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::watch;

use crate::{
    alerts::{self, HolidayCache, MarketSessionKind, TradingPhase, beijing_now},
    commands::AppState,
    instrument::Instrument,
    signal_delivery::{self, Channel, Channels},
    signal_monitor, tencent, tray,
    watchlist::with_database,
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Pending,
    Executing,
    Completed,
    Expired,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Executing => "executing",
            Self::Completed => "completed",
            Self::Expired => "expired",
        }
    }
    fn active(self) -> bool {
        matches!(self, Self::Pending | Self::Executing)
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlanChannel {
    App,
    Feishu,
    Dingtalk,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Buy,
    Wait,
    Observe,
    StopLoss,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Threshold {
    TriggerMin,
    TriggerMax,
    StopLoss,
    FirstMin,
    FirstMax,
    SecondMin,
    SecondMax,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scenario {
    title: String,
    action_type: Action,
    ideal: bool,
    condition: String,
    action: String,
    position: String,
    buy_range: String,
    stop_loss_text: String,
    first_target_text: String,
    second_target_text: String,
    notes: String,
    trigger_min: f64,
    trigger_max: f64,
    stop_loss: f64,
    first_min: f64,
    first_max: f64,
    second_min: f64,
    second_max: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    manual_thresholds: Option<Vec<Threshold>>,
}

impl Scenario {
    fn thresholds(&self) -> [f64; 7] {
        [
            self.trigger_min,
            self.trigger_max,
            self.stop_loss,
            self.first_min,
            self.first_max,
            self.second_min,
            self.second_max,
        ]
    }
}

#[derive(Serialize, Deserialize)]
struct Discipline {
    principle: String,
    description: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    assessment: String,
    channels: Vec<PlanChannel>,
    scenarios: Vec<Scenario>,
    disciplines: Vec<Discipline>,
    summary: String,
    risk: String,
    notes: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlanInput {
    id: Option<i64>,
    revision: Option<i64>,
    instrument_key: String,
    start_date: NaiveDate,
    end_date: Option<NaiveDate>,
    status: Status,
    enable_alert: bool,
    details: Details,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    id: i64,
    instrument: Instrument,
    start_date: NaiveDate,
    end_date: Option<NaiveDate>,
    status: Status,
    enable_alert: bool,
    revision: i64,
    soft_deleted: bool,
    details: Details,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    rules: HashMap<usize, RuleState>,
}

impl Plan {
    fn effective(&self, today: NaiveDate) -> bool {
        self.enable_alert
            && self.status.active()
            && !self.soft_deleted
            && self.start_date <= today
            && today <= self.end_date.unwrap_or(self.start_date)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Rule {
    StopLoss,
    Trigger,
    First,
    Second,
}

impl Rule {
    fn as_str(self) -> &'static str {
        match self {
            Self::StopLoss => "stop_loss",
            Self::Trigger => "trigger",
            Self::First => "first",
            Self::Second => "second",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::StopLoss => "止损预警",
            Self::Trigger => "情景触发",
            Self::First => "第一目标",
            Self::Second => "第二目标",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleState {
    inside_trigger: bool,
    stop_at: Option<i64>,
    first_date: Option<NaiveDate>,
    second_date: Option<NaiveDate>,
}

fn evaluate(
    s: &Scenario,
    state: &mut RuleState,
    price: f64,
    now: i64,
    day: NaiveDate,
) -> Vec<Rule> {
    if s.stop_loss > 0.0 && price <= s.stop_loss {
        return if state
            .stop_at
            .is_none_or(|last| now >= last.saturating_add(1800))
        {
            state.stop_at = Some(now);
            vec![Rule::StopLoss]
        } else {
            vec![]
        };
    }

    let mut hits = Vec::new();
    let inside = s.trigger_min > 0.0 && (s.trigger_min..=s.trigger_max).contains(&price);
    if inside && !state.inside_trigger {
        hits.push(Rule::Trigger);
    }
    state.inside_trigger = inside;
    if s.first_min > 0.0 && price >= s.first_min && state.first_date != Some(day) {
        state.first_date = Some(day);
        hits.push(Rule::First);
    }
    if s.second_min > 0.0 && price >= s.second_min && state.second_date != Some(day) {
        state.second_date = Some(day);
        hits.push(Rule::Second);
    }
    hits
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    id: i64,
    plan_id: i64,
    scenario: usize,
    title: String,
    rule: &'static str,
    price: f64,
    triggered_at: i64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MonitorStatus {
    active: usize,
    triggered: usize,
    unread: Vec<Event>,
    today: NaiveDate,
    feishu: bool,
    dingtalk: bool,
}

#[derive(Serialize)]
pub(crate) struct Snapshot {
    plans: Vec<Plan>,
    status: MonitorStatus,
}

fn read_plans(conn: &Connection, with_rules: bool) -> Result<Vec<Plan>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.instrument_key, p.start_date, p.end_date, p.status, p.enable_alert, p.revision, p.details,
                EXISTS(SELECT 1 FROM watchlist w WHERE p.instrument_key=w.market || ':' || w.kind || ':' || w.symbol AND w.removed_at IS NOT NULL)
                AND NOT EXISTS(SELECT 1 FROM watchlist w WHERE p.instrument_key=w.market || ':' || w.kind || ':' || w.symbol AND w.removed_at IS NULL)
         FROM operation_plans p WHERE p.removed_at IS NULL ORDER BY p.start_date DESC, p.id DESC",
    )?;
    let mut plans = stmt
        .query_map([], |row| {
            let convert = |idx, error: Box<dyn std::error::Error + Send + Sync>| {
                rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, error)
            };
            let key: String = row.get(1)?;
            let details: String = row.get(7)?;
            let status: String = row.get(4)?;
            Ok(Plan {
                id: row.get(0)?,
                instrument: Instrument::lookup(&key).map_err(|e| convert(1, e.into()))?,
                start_date: row.get(2)?,
                end_date: row.get(3)?,
                status: match status.as_str() {
                    "executing" => Status::Executing,
                    "completed" => Status::Completed,
                    "expired" => Status::Expired,
                    _ => Status::Pending,
                },
                enable_alert: row.get(5)?,
                revision: row.get(6)?,
                details: serde_json::from_str(&details).map_err(|e| convert(7, e.into()))?,
                soft_deleted: row.get(8)?,
                rules: HashMap::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if with_rules {
        let mut stmt = conn.prepare("SELECT plan_id, scenario, inside_trigger, stop_at, first_date, second_date FROM operation_plan_rule_state")?;
        let mut per_plan: HashMap<i64, HashMap<usize, RuleState>> = HashMap::new();
        for row in stmt.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get::<_, i64>(1)? as usize,
                RuleState {
                    inside_trigger: row.get(2)?,
                    stop_at: row.get(3)?,
                    first_date: row.get(4)?,
                    second_date: row.get(5)?,
                },
            ))
        })? {
            let (id, scenario, rules) = row?;
            per_plan.entry(id).or_default().insert(scenario, rules);
        }
        for plan in &mut plans {
            plan.rules = per_plan.remove(&plan.id).unwrap_or_default();
        }
    }
    Ok(plans)
}

fn status_snapshot(
    conn: &Connection,
    plans: &[Plan],
    channels: &Channels,
    today: NaiveDate,
) -> Result<MonitorStatus> {
    let triggered = conn.query_row(
        "SELECT COUNT(*) FROM operation_plan_events WHERE day=?",
        [today],
        |row| row.get::<_, i64>(0),
    )? as usize;
    let mut stmt = conn.prepare(
        "SELECT e.id,e.plan_id,e.scenario,e.title,e.rule,e.price,e.triggered_at FROM operation_plan_events e
         JOIN operation_plans p ON p.id=e.plan_id AND p.removed_at IS NULL
         WHERE e.local=1 AND e.acknowledged_at IS NULL ORDER BY e.id DESC LIMIT 30",
    )?;
    let unread = stmt
        .query_map([], |row| {
            let rule: String = row.get(4)?;
            Ok(Event {
                id: row.get(0)?,
                plan_id: row.get(1)?,
                scenario: row.get::<_, i64>(2)? as usize,
                title: row.get(3)?,
                rule: match rule.as_str() {
                    "stop_loss" => "stop_loss",
                    "first" => "first",
                    "second" => "second",
                    _ => "trigger",
                },
                price: row.get(5)?,
                triggered_at: row.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(MonitorStatus {
        active: plans.iter().filter(|plan| plan.effective(today)).count(),
        triggered,
        unread,
        today,
        feishu: !channels.feishu.is_empty(),
        dingtalk: !channels.dingtalk.is_empty(),
    })
}

#[tauri::command]
pub(crate) async fn operation_plans(state: State<'_, AppState>) -> Result<Snapshot, String> {
    with_database(state.database_path.clone(), |conn| {
        let plans = read_plans(conn, true)?;
        let today = beijing_now().date_naive();
        let status = status_snapshot(
            conn,
            &plans,
            &signal_monitor::read_settings(conn)?.channels,
            today,
        )?;
        Ok(Snapshot { plans, status })
    })
    .await
}

#[tauri::command]
pub(crate) async fn operation_plan_save(
    plan: PlanInput,
    state: State<'_, AppState>,
) -> Result<i64, String> {
    with_database(state.database_path.clone(), move |conn| save(conn, plan)).await
}

fn save(conn: &mut Connection, plan: PlanInput) -> Result<i64> {
    let key = Instrument::lookup(&plan.instrument_key)
        .map_err(anyhow::Error::msg)?
        .storage_key();
    ensure!(
        plan.end_date.is_none_or(|date| date >= plan.start_date),
        "结束日期不能早于开始日期。"
    );
    ensure!(
        !plan.details.scenarios.is_empty() && !plan.details.disciplines.is_empty(),
        "至少添加一个情景和一条操作纪律。"
    );
    for s in &plan.details.scenarios {
        ensure!(
            s.thresholds().iter().all(|v| v.is_finite() && *v >= 0.0),
            "量化价位须为非负数。"
        );
        ensure!(
            (s.trigger_min == 0.0 && s.trigger_max == 0.0)
                || (s.trigger_min > 0.0 && s.trigger_max >= s.trigger_min),
            "请填写有效的触发区间上下限。"
        );
        ensure!(
            (s.first_max == 0.0 || (s.first_min > 0.0 && s.first_max >= s.first_min))
                && (s.second_max == 0.0 || (s.second_min > 0.0 && s.second_max >= s.second_min)),
            "目标区间上限不得小于下限。"
        );
    }
    let details = serde_json::to_string(&plan.details)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let id = if let Some(id) = plan.id {
        let old: (String, NaiveDate, String, i64) = tx.query_row(
            "SELECT instrument_key,start_date,details,revision FROM operation_plans WHERE id=? AND removed_at IS NULL", [id],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)),
        )?;
        ensure!(
            plan.revision == Some(old.3),
            "操作计划已更新，请重新打开编辑。"
        );
        tx.execute(
            "UPDATE operation_plans SET instrument_key=?,start_date=?,end_date=?,status=?,enable_alert=?,details=?,revision=revision+1 WHERE id=?",
            params![key,plan.start_date,plan.end_date,plan.status.as_str(),plan.enable_alert,details,id],
        )?;
        let old_details: Details = serde_json::from_str(&old.2)?;
        if old.0 != key || old.1 != plan.start_date {
            tx.execute(
                "DELETE FROM operation_plan_rule_state WHERE plan_id=?",
                [id],
            )?;
        } else {
            for (index, previous) in old_details.scenarios.iter().enumerate() {
                if plan
                    .details
                    .scenarios
                    .get(index)
                    .is_none_or(|scenario| scenario.thresholds() != previous.thresholds())
                {
                    tx.execute(
                        "DELETE FROM operation_plan_rule_state WHERE plan_id=? AND scenario=?",
                        params![id, index as i64],
                    )?;
                }
            }
        }
        id
    } else {
        tx.execute("INSERT INTO operation_plans(instrument_key,start_date,end_date,status,enable_alert,details) VALUES(?,?,?,?,?,?)",
            params![key,plan.start_date,plan.end_date,plan.status.as_str(),plan.enable_alert,details])?;
        tx.last_insert_rowid()
    };
    tx.commit()?;
    Ok(id)
}

#[tauri::command]
pub(crate) async fn operation_plan_update(
    id: i64,
    status: Option<Status>,
    enabled: Option<bool>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    with_database(state.database_path.clone(), move |conn| {
        ensure!(conn.execute("UPDATE operation_plans SET status=COALESCE(?,status),enable_alert=COALESCE(?,enable_alert),revision=revision+1
                             WHERE id=? AND removed_at IS NULL", params![status.map(Status::as_str),enabled,id])? == 1, "该计划不存在。");
        Ok(())
    }).await
}

#[tauri::command]
pub(crate) async fn operation_plan_delete(
    id: i64,
    state: State<'_, AppState>,
) -> Result<(), String> {
    with_database(state.database_path.clone(), move |conn| {
        conn.execute("UPDATE operation_plans SET removed_at=CURRENT_TIMESTAMP WHERE id=? AND removed_at IS NULL", [id])?;
        Ok(())
    }).await
}

#[tauri::command]
pub(crate) async fn operation_plan_ack(
    id: Option<i64>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    with_database(state.database_path.clone(), move |conn| {
        conn.execute("UPDATE operation_plan_events SET acknowledged_at=CURRENT_TIMESTAMP WHERE local=1 AND acknowledged_at IS NULL AND (?1 IS NULL OR id=?1)", [id])?;
        Ok(())
    }).await
}

struct Delivery {
    event: Event,
    label: &'static str,
    body: String,
    channels: Vec<PlanChannel>,
}

struct PlanQuote {
    price: f64,
    exchange_day: NaiveDate,
}

fn record(
    conn: &mut Connection,
    active: HashMap<i64, i64>,
    quotes: HashMap<String, PlanQuote>,
    today: NaiveDate,
    stamp: i64,
) -> Result<(Vec<Delivery>, MonitorStatus, Channels)> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut plans = read_plans(&tx, true)?;
    let channels = signal_monitor::read_settings(&tx)?.channels;
    let mut outgoing = Vec::new();
    for p in &mut plans {
        if active.get(&p.id) != Some(&p.revision) || !p.effective(today) {
            continue;
        }
        let key = p.instrument.storage_key();
        let Some(&PlanQuote {
            price,
            exchange_day,
        }) = quotes.get(&key)
        else {
            continue;
        };
        for (idx, scenario) in p.details.scenarios.iter().enumerate() {
            let state = p.rules.entry(idx).or_default();
            let before = *state;
            let hits = evaluate(scenario, state, price, stamp, exchange_day);
            if before != *state {
                tx.execute(
                    "INSERT INTO operation_plan_rule_state VALUES(?,?,?,?,?,?) ON CONFLICT(plan_id,scenario) DO UPDATE SET
                     inside_trigger=excluded.inside_trigger,stop_at=excluded.stop_at,first_date=excluded.first_date,second_date=excluded.second_date",
                    params![p.id,idx as i64,state.inside_trigger,state.stop_at,state.first_date,state.second_date],
                )?;
            }
            let notification_channels = &p.details.channels;
            let local = notification_channels.is_empty()
                || notification_channels.contains(&PlanChannel::App);
            for rule in hits {
                let scenario_title = if scenario.title.trim().is_empty() {
                    format!("情景 {}", idx + 1)
                } else {
                    scenario.title.clone()
                };
                let title = format!("{} · {}", p.instrument.name, scenario_title);
                tx.execute(
                    "INSERT INTO operation_plan_events(plan_id,instrument_key,scenario,title,rule,price,day,triggered_at,local) VALUES(?,?,?,?,?,?,?,?,?)",
                    params![p.id,key,idx as i64,title,rule.as_str(),price,today,stamp,local],
                )?;
                let guidance = match rule {
                    Rule::StopLoss => format!("止损 {:.3}，按计划执行止损。", scenario.stop_loss),
                    Rule::Trigger => format!(
                        "触发区间 {:.3}–{:.3} · {} {}",
                        scenario.trigger_min,
                        scenario.trigger_max,
                        scenario.action,
                        scenario.position
                    ),
                    Rule::First => format!("目标 {:.3}，按计划减仓 1/2。", scenario.first_min),
                    Rule::Second => format!("目标 {:.3}，按计划止盈。", scenario.second_min),
                };
                let shown_price = alerts::format_price_for_market(
                    price,
                    &p.instrument.market,
                    &p.instrument.kind,
                );
                outgoing.push(Delivery {
                    event: Event {
                        id: tx.last_insert_rowid(),
                        plan_id: p.id,
                        scenario: idx,
                        title,
                        rule: rule.as_str(),
                        price,
                        triggered_at: stamp,
                    },
                    label: rule.label(),
                    body: format!("{} · 现价 {shown_price} · {guidance}", p.instrument.symbol),
                    channels: notification_channels.clone(),
                });
            }
        }
    }
    let status = status_snapshot(&tx, &plans, &channels, today)?;
    tx.commit()?;
    Ok((outgoing, status, channels))
}

fn monitored_session(
    instrument: &Instrument,
    now: DateTime<Utc>,
) -> Option<(MarketSessionKind, TradingPhase)> {
    let kind = MarketSessionKind::from_instrument_parts(&instrument.market, &instrument.symbol)?;
    let phase = alerts::market_trading_phase(kind, now, false);
    alerts::is_phase_active(kind, phase).then_some((kind, phase))
}

async fn poll(
    app: &AppHandle,
    path: PathBuf,
    prices: &reqwest::Client,
    webhook_client: &reqwest::Client,
    holidays: &HolidayCache,
) -> Result<(), String> {
    let now = Utc::now();
    let today = now.with_timezone(&alerts::beijing_offset()).date_naive();
    let plans = with_database(path.clone(), move |conn| read_plans(conn, false)).await?;
    let mut active = HashMap::new();
    let mut instruments = HashMap::new();
    let mut kinds = HashSet::new();
    for p in plans.iter().filter(|p| p.effective(today)) {
        let inst = &p.instrument;
        if let Some((kind, phase)) = monitored_session(inst, now) {
            kinds.insert(kind);
            active.insert(p.id, p.revision);
            instruments.insert(inst.storage_key(), (inst.clone(), kind, phase));
        }
    }
    let closed = stream::iter(kinds)
        .map(|kind| {
            let path = &path;
            async move {
                (
                    kind,
                    holidays
                        .is_market_holiday(prices, Some(path), kind, now)
                        .await,
                )
            }
        })
        .buffer_unordered(3)
        .filter_map(|(kind, closed)| async move { closed.then_some(kind) })
        .collect::<HashSet<_>>()
        .await;
    instruments.retain(|_, (_, kind, _)| !closed.contains(kind));
    let requested = instruments
        .values()
        .map(|(inst, _, _)| inst.clone())
        .collect::<Vec<_>>();
    let mut quotes = HashMap::new();
    if !requested.is_empty()
        && let Ok(batch) = tencent::fetch_any_batch_detailed(prices, &requested).await
    {
        for quote in batch.quotes {
            let key = quote.storage_key();
            if let Some((_, kind, phase)) = instruments.get(&key) {
                let exchange_day = now.with_timezone(&kind.timezone()).date_naive();
                if let Some(price) =
                    alerts::market_observation_price(&quote, *phase, &exchange_day.to_string())
                {
                    quotes.insert(
                        key,
                        PlanQuote {
                            price,
                            exchange_day,
                        },
                    );
                }
            }
        }
    }
    let (outgoing, status, channels) = with_database(path, move |conn| {
        record(conn, active, quotes, today, now.timestamp())
    })
    .await?;
    let _ = app.emit("operation-plan-status", status);
    stream::iter(outgoing)
        .for_each_concurrent(4, |delivery| {
            let channels = &channels;
            async move {
                let title = format!("{} · {}", delivery.label, delivery.event.title);
                let selected =
                    |channel| delivery.channels.is_empty() || delivery.channels.contains(&channel);
                if selected(PlanChannel::App) {
                    let _ = app
                        .notification()
                        .builder()
                        .title(&title)
                        .body(&delivery.body)
                        .extra("operationPlanId", delivery.event.plan_id)
                        .extra("operationEventId", delivery.event.id)
                        .show();
                }
                let message = format!("{title}\n{}", delivery.body);
                let feishu = async {
                    if selected(PlanChannel::Feishu) && !channels.feishu.is_empty() {
                        let _ = signal_delivery::webhook(
                            webhook_client,
                            Channel::Feishu,
                            channels,
                            &message,
                        )
                        .await;
                    }
                };
                let dingtalk = async {
                    if selected(PlanChannel::Dingtalk) && !channels.dingtalk.is_empty() {
                        let _ = signal_delivery::webhook(
                            webhook_client,
                            Channel::Dingtalk,
                            channels,
                            &message,
                        )
                        .await;
                    }
                };
                tokio::join!(feishu, dingtalk);
            }
        })
        .await;
    Ok(())
}

pub(crate) fn spawn(
    app: AppHandle,
    path: PathBuf,
    prices: reqwest::Client,
    webhook_client: reqwest::Client,
    mut shutdown: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let holidays = HolidayCache::default();
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = interval.tick() => {
                    tokio::select! {
                        _ = shutdown.changed() => break,
                        _ = poll(&app, path.clone(), &prices, &webhook_client, &holidays) => {},
                    }
                }
            }
        }
    });
}

pub(crate) fn focus(app: &AppHandle, id: Option<i64>, event: Option<i64>) {
    tray::show_and_focus_main_window(app);
    let _ = app.emit(
        "focus-operation-plan",
        serde_json::json!({ "id": id, "event": event }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_scenario() -> Scenario {
        Scenario {
            title: "回调".into(),
            action_type: Action::Buy,
            ideal: true,
            condition: String::new(),
            action: String::new(),
            position: String::new(),
            buy_range: String::new(),
            stop_loss_text: String::new(),
            first_target_text: String::new(),
            second_target_text: String::new(),
            notes: String::new(),
            trigger_min: 8.0,
            trigger_max: 11.0,
            stop_loss: 9.0,
            first_min: 12.0,
            first_max: 12.5,
            second_min: 15.0,
            second_max: 16.0,
            manual_thresholds: None,
        }
    }

    fn sample_plan(today: NaiveDate) -> PlanInput {
        PlanInput {
            id: None,
            revision: None,
            instrument_key: "US:stock:AAPL".into(),
            start_date: today,
            end_date: Some(today.succ_opt().unwrap()),
            status: Status::Pending,
            enable_alert: true,
            details: Details {
                assessment: String::new(),
                channels: vec![PlanChannel::App],
                scenarios: vec![sample_scenario()],
                disciplines: vec![Discipline {
                    principle: "测试".into(),
                    description: String::new(),
                }],
                summary: String::new(),
                risk: String::new(),
                notes: String::new(),
            },
        }
    }

    #[test]
    fn stale_plan_edit_cannot_restore_a_disabled_alert() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = crate::watchlist::open(&dir.path().join("plans.sqlite3")).unwrap();
        let today = "2026-12-02".parse().unwrap();
        let id = save(&mut conn, sample_plan(today)).unwrap();
        conn.execute(
            "UPDATE operation_plans SET enable_alert=0, revision=revision+1 WHERE id=?",
            [id],
        )
        .unwrap();

        let mut stale = sample_plan(today);
        stale.id = Some(id);
        stale.revision = Some(1);
        stale.details.notes = "编辑备注".into();
        assert!(save(&mut conn, stale).is_err());

        let mut fresh = sample_plan(today);
        fresh.id = Some(id);
        fresh.revision = Some(2);
        fresh.enable_alert = false;
        fresh.details.notes = "编辑备注".into();
        assert_eq!(save(&mut conn, fresh).unwrap(), id);
        let plans = read_plans(&conn, false).unwrap();
        assert!(!plans[0].enable_alert);
        assert_eq!(plans[0].details.notes, "编辑备注");
    }

    #[test]
    fn us_plan_uses_only_matching_extended_session_prices() {
        let instrument = Instrument::lookup("AAPL.US").unwrap();
        let captured = include_bytes!("../../tests/fixtures/sina-us-batch.gb18030");
        let mut quote = crate::sina_quote::parse_single(captured, &instrument).unwrap();
        let pre_time = "2026-11-27T10:03:00Z".parse().unwrap();
        let post_time = "2026-11-27T22:03:00Z".parse().unwrap();
        let pre_phase = monitored_session(&instrument, pre_time).unwrap().1;
        let post_phase = monitored_session(&instrument, post_time).unwrap().1;
        assert_eq!(pre_phase, TradingPhase::PreMarket);
        assert_eq!(post_phase, TradingPhase::PostMarket);
        assert!(monitored_session(&instrument, "2026-11-28T04:00:00Z".parse().unwrap()).is_none());
        assert_eq!(
            alerts::market_observation_price(&quote, pre_phase, "2026-11-27"),
            Some(359.20)
        );
        assert_eq!(
            alerts::market_observation_price(&quote, pre_phase, "2026-11-30"),
            None
        );
        assert_eq!(
            alerts::market_observation_price(&quote, post_phase, "2026-11-27"),
            None
        );
        let extended = quote.extended_quote.as_mut().unwrap();
        extended.session = "post";
        extended.exchange_time = Some("17:02:00".into());
        assert_eq!(
            alerts::market_observation_price(&quote, post_phase, "2026-11-27"),
            Some(359.20)
        );

        let dir = tempfile::tempdir().unwrap();
        let mut conn = crate::watchlist::open(&dir.path().join("plans.sqlite3")).unwrap();
        let exchange_day: NaiveDate = "2026-11-27".parse().unwrap();
        let today = exchange_day.succ_opt().unwrap(); // Beijing date during the US after-hours session.
        let mut plan = sample_plan(exchange_day);
        let scenario = &mut plan.details.scenarios[0];
        scenario.first_min = 358.0;
        scenario.first_max = 360.0;
        scenario.second_min = 370.0;
        scenario.second_max = 375.0;
        let id = save(&mut conn, plan).unwrap();
        let price = alerts::market_observation_price(&quote, post_phase, "2026-11-27").unwrap();
        let (deliveries, status, _) = record(
            &mut conn,
            HashMap::from([(id, 1)]),
            HashMap::from([(
                instrument.storage_key(),
                PlanQuote {
                    price,
                    exchange_day,
                },
            )]),
            exchange_day,
            pre_time.timestamp(),
        )
        .unwrap();
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].event.rule, "first");
        assert_eq!(status.unread[0].price, 359.20);
        let (at_night, _, _) = record(
            &mut conn,
            HashMap::from([(id, 1)]),
            HashMap::from([(
                instrument.storage_key(),
                PlanQuote {
                    price,
                    exchange_day,
                },
            )]),
            today,
            post_time.timestamp(),
        )
        .unwrap();
        assert!(at_night.is_empty());
    }

    #[test]
    fn stop_loss_short_circuits_and_targets_reset_only_on_the_next_day() {
        let scenario = sample_scenario();
        let day = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let mut state = RuleState::default();
        assert_eq!(
            evaluate(&scenario, &mut state, 10.0, 100, day),
            vec![Rule::Trigger]
        );
        assert!(evaluate(&scenario, &mut state, 11.0, 101, day).is_empty());
        assert_eq!(
            evaluate(&scenario, &mut state, 9.0, 102, day),
            vec![Rule::StopLoss]
        );
        assert!(evaluate(&scenario, &mut state, 8.5, 103, day).is_empty());
        assert!(state.inside_trigger);
        assert!(evaluate(&scenario, &mut state, 10.0, 104, day).is_empty());
        assert_eq!(
            evaluate(&scenario, &mut state, 15.0, 105, day),
            vec![Rule::First, Rule::Second]
        );
        assert_eq!(
            evaluate(&scenario, &mut state, 10.0, 106, day),
            vec![Rule::Trigger]
        );
        assert!(evaluate(&scenario, &mut state, 15.0, 107, day).is_empty());
        assert!(evaluate(&scenario, &mut state, 8.0, 1901, day).is_empty());
        assert_eq!(
            evaluate(&scenario, &mut state, 8.0, 1902, day),
            vec![Rule::StopLoss]
        );
        assert_eq!(
            evaluate(&scenario, &mut state, 15.0, 1910, day.succ_opt().unwrap()),
            vec![Rule::First, Rule::Second]
        );
    }
}
