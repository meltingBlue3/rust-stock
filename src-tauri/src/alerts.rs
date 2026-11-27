use std::{collections::HashMap, sync::Mutex, time::Duration};

use anyhow::{Result, bail};
use chrono::{DateTime, Datelike, FixedOffset, Timelike, Utc, Weekday};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{instrument::Instrument, tencent::Quote};

pub const DEFAULT_COOLDOWN_SECONDS: i64 = 300;
const SETTING_ALLOW_AFTER_HOURS: &str = "allow_after_hours_alerts";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertRuleType {
    PriceAbove,
    PriceBelow,
    ChangePctUp,
    ChangePctDown,
}

impl AlertRuleType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PriceAbove => "price_above",
            Self::PriceBelow => "price_below",
            Self::ChangePctUp => "change_pct_up",
            Self::ChangePctDown => "change_pct_down",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "price_above" => Some(Self::PriceAbove),
            "price_below" => Some(Self::PriceBelow),
            "change_pct_up" => Some(Self::ChangePctUp),
            "change_pct_down" => Some(Self::ChangePctDown),
            _ => None,
        }
    }

    pub fn operator_text(self) -> &'static str {
        match self {
            Self::PriceAbove => "≥",
            Self::PriceBelow => "≤",
            Self::ChangePctUp => "涨幅 ≥",
            Self::ChangePctDown => "跌幅 ≥",
        }
    }

    pub fn format_threshold(self, threshold: f64) -> String {
        match self {
            Self::PriceAbove | Self::PriceBelow => {
                format!("{} {:.2} 元", self.operator_text(), threshold)
            }
            Self::ChangePctUp | Self::ChangePctDown => {
                format!("{} {:.2}%", self.operator_text(), threshold)
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PriceAlert {
    pub id: i64,
    pub market: String,
    pub kind: String,
    pub symbol: String,
    pub ts_code: String,
    pub name: String,
    pub rule_type: AlertRuleType,
    pub threshold: f64,
    pub cooldown_seconds: i64,
    pub once_per_day: bool,
    pub enabled: bool,
    pub last_triggered_at: Option<i64>,
    pub last_triggered_date: Option<String>,
    pub created_at: String,
}

impl PriceAlert {
    pub fn storage_key(&self) -> String {
        format!("{}:{}:{}", self.market, self.kind, self.symbol)
    }

    pub fn instrument(&self) -> Option<Instrument> {
        Instrument::from_parts(&self.market, &self.symbol)
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AlertEvent {
    pub id: i64,
    pub alert_id: i64,
    pub market: String,
    pub kind: String,
    pub symbol: String,
    pub ts_code: String,
    pub name: String,
    pub rule_type: AlertRuleType,
    pub threshold: f64,
    pub trigger_price: f64,
    pub change_percent: Option<f64>,
    pub quote_time: String,
    pub source: String,
    pub triggered_at: i64,
    pub triggered_at_text: String,
    pub acknowledged_at: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CreateAlertInput {
    pub instrument: Instrument,
    pub name: String,
    pub rule_type: AlertRuleType,
    pub threshold: f64,
    pub cooldown_seconds: i64,
    pub once_per_day: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlertTriggerHit {
    pub alert: PriceAlert,
    pub trigger_price: f64,
    pub change_percent: Option<f64>,
    pub quote_time: String,
    pub source: String,
    pub triggered_at: i64,
    pub triggered_date: String,
    pub triggered_at_text: String,
}

pub fn beijing_offset() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("UTC+8 fixed offset is valid")
}

pub fn beijing_now() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&beijing_offset())
}

/// Checks whether a Beijing timestamp falls within A-share trading hours:
/// Monday–Friday, not a statutory holiday, `09:15–11:30` or `13:00–15:00` (inclusive of 15:00:xx).
pub fn is_a_share_trading_time(dt_beijing: DateTime<FixedOffset>, is_holiday: bool) -> bool {
    if is_holiday {
        return false;
    }
    if matches!(dt_beijing.weekday(), Weekday::Sat | Weekday::Sun) {
        return false;
    }
    let minutes_of_day = dt_beijing.hour() * 60 + dt_beijing.minute();
    let morning = (9 * 60 + 15..=11 * 60 + 30).contains(&minutes_of_day);
    let afternoon = (13 * 60..=15 * 60).contains(&minutes_of_day);
    morning || afternoon
}

/// Caches the daily CN holiday check (`timor.tech`), failing open to weekday-only if offline.
pub struct HolidayCache {
    cached: Mutex<Option<(String, bool)>>,
}

impl HolidayCache {
    pub fn new() -> Self {
        Self {
            cached: Mutex::new(None),
        }
    }

    pub async fn is_holiday(
        &self,
        client: &reqwest::Client,
        dt_beijing: DateTime<FixedOffset>,
    ) -> bool {
        if matches!(dt_beijing.weekday(), Weekday::Sat | Weekday::Sun) {
            return true;
        }
        let date_key = dt_beijing.format("%Y-%m-%d").to_string();
        if let Ok(guard) = self.cached.lock()
            && let Some((cached_date, cached_val)) = guard.as_ref()
            && cached_date == &date_key
        {
            return *cached_val;
        }

        let url = format!("https://timor.tech/api/holiday/info/{date_key}");
        let detected =
            match tokio::time::timeout(Duration::from_secs(2), client.get(&url).send()).await {
                Ok(Ok(resp)) if resp.status().is_success() => match resp.bytes().await {
                    Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                        Ok(json) => {
                            // timor.tech `type.type`: 0=workday, 1=weekend, 2=statutory holiday, 3=adjusted workday
                            let day_type = json
                                .get("type")
                                .and_then(|t| t.get("type"))
                                .and_then(serde_json::Value::as_i64);
                            matches!(day_type, Some(1 | 2))
                        }
                        Err(_) => false,
                    },
                    Err(_) => false,
                },
                _ => false,
            };

        if let Ok(mut guard) = self.cached.lock() {
            *guard = Some((date_key, detected));
        }
        detected
    }
}

impl Default for HolidayCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Evaluates enabled alerts against latest quotes under trading-session and dedup/cooldown rules.
pub fn evaluate_alerts(
    alerts: &[PriceAlert],
    quotes_by_key: &HashMap<String, Quote>,
    now_beijing: DateTime<FixedOffset>,
    is_trading_session: bool,
    allow_after_hours: bool,
) -> Vec<AlertTriggerHit> {
    if !is_trading_session && !allow_after_hours {
        return Vec::new();
    }

    let now_ts = now_beijing.timestamp();
    let today_str = now_beijing.format("%Y-%m-%d").to_string();
    let now_text = now_beijing.format("%H:%M:%S").to_string();

    let mut hits = Vec::new();
    for alert in alerts {
        if !alert.enabled {
            continue;
        }
        if alert.once_per_day {
            if alert.last_triggered_date.as_deref() == Some(today_str.as_str()) {
                continue;
            }
        } else if let Some(last_ts) = alert.last_triggered_at {
            let cooldown = alert.cooldown_seconds.max(0);
            if now_ts.saturating_sub(last_ts) < cooldown {
                continue;
            }
        }

        let Some(quote) = quotes_by_key.get(&alert.storage_key()) else {
            continue;
        };
        // During an active trading session, ignore stale previous-day closing quotes
        // (e.g. before today's first tick arrives at 09:15) so they neither fire false alerts
        // nor consume today's `once_per_day` / cooldown budget.
        if is_trading_session && quote.trading_date != today_str {
            continue;
        }
        // Even in after-hours verification mode, never trigger on a quote strictly older
        // than the alert's last triggered date.
        if alert
            .last_triggered_date
            .as_deref()
            .is_some_and(|last_date| quote.trading_date.as_str() < last_date)
        {
            continue;
        }
        let Some(effective_price) = quote.effective_price() else {
            continue;
        };

        let change_pct = quote.change_percent.or_else(|| {
            quote
                .previous_close
                .filter(|prev| prev.is_finite() && *prev > 0.0)
                .map(|prev| (((effective_price - prev) / prev) * 100_000.0).round() / 1_000.0)
        });

        let matched = match alert.rule_type {
            AlertRuleType::PriceAbove => effective_price >= alert.threshold,
            AlertRuleType::PriceBelow => effective_price <= alert.threshold,
            AlertRuleType::ChangePctUp => change_pct.is_some_and(|pct| pct >= alert.threshold),
            AlertRuleType::ChangePctDown => change_pct.is_some_and(|pct| pct <= -alert.threshold),
        };

        if matched {
            hits.push(AlertTriggerHit {
                alert: alert.clone(),
                trigger_price: effective_price,
                change_percent: change_pct,
                quote_time: format!("{} {}", quote.trading_date, quote.time),
                source: quote.source.to_string(),
                triggered_at: now_ts,
                triggered_date: today_str.clone(),
                triggered_at_text: now_text.clone(),
            });
        }
    }

    hits
}

fn map_alert_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PriceAlert> {
    let market: String = row.get(1)?;
    let kind: String = row.get(2)?;
    let symbol: String = row.get(3)?;
    let rule_raw: String = row.get(5)?;
    let rule_type = AlertRuleType::parse(&rule_raw).unwrap_or(AlertRuleType::PriceAbove);
    Ok(PriceAlert {
        id: row.get(0)?,
        ts_code: format!("{symbol}.{market}"),
        market,
        kind,
        symbol,
        name: row.get(4)?,
        rule_type,
        threshold: row.get(6)?,
        cooldown_seconds: row.get(7)?,
        once_per_day: row.get::<_, i64>(8)? != 0,
        enabled: row.get::<_, i64>(9)? != 0,
        last_triggered_at: row.get(10)?,
        last_triggered_date: row.get(11)?,
        created_at: row.get(12)?,
    })
}

fn map_event_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AlertEvent> {
    let market: String = row.get(2)?;
    let kind: String = row.get(3)?;
    let symbol: String = row.get(4)?;
    let rule_raw: String = row.get(6)?;
    let rule_type = AlertRuleType::parse(&rule_raw).unwrap_or(AlertRuleType::PriceAbove);
    Ok(AlertEvent {
        id: row.get(0)?,
        alert_id: row.get(1)?,
        ts_code: format!("{symbol}.{market}"),
        market,
        kind,
        symbol,
        name: row.get(5)?,
        rule_type,
        threshold: row.get(7)?,
        trigger_price: row.get(8)?,
        change_percent: row.get(9)?,
        quote_time: row.get(10)?,
        source: row.get(11)?,
        triggered_at: row.get(12)?,
        triggered_at_text: row.get(13)?,
        acknowledged_at: row.get(14)?,
    })
}

pub fn list_alerts(connection: &Connection) -> Result<Vec<PriceAlert>> {
    let mut stmt = connection.prepare(
        "SELECT id, market, kind, symbol, name, rule_type, threshold,
                cooldown_seconds, once_per_day, enabled,
                last_triggered_at, last_triggered_date, created_at
         FROM price_alerts
         WHERE removed_at IS NULL
         ORDER BY enabled DESC, id DESC",
    )?;
    let rows = stmt.query_map([], map_alert_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn list_enabled_alerts(connection: &Connection) -> Result<Vec<PriceAlert>> {
    let mut stmt = connection.prepare(
        "SELECT id, market, kind, symbol, name, rule_type, threshold,
                cooldown_seconds, once_per_day, enabled,
                last_triggered_at, last_triggered_date, created_at
         FROM price_alerts
         WHERE removed_at IS NULL AND enabled = 1
         ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([], map_alert_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn create_alert(
    connection: &mut Connection,
    input: CreateAlertInput,
) -> Result<Vec<PriceAlert>> {
    if !input.threshold.is_finite() || input.threshold <= 0.0 {
        bail!("预警阈值必须大于 0。");
    }
    let cooldown = if input.cooldown_seconds <= 0 {
        DEFAULT_COOLDOWN_SECONDS
    } else {
        input.cooldown_seconds
    };
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO price_alerts
         (market, kind, symbol, name, rule_type, threshold, cooldown_seconds, once_per_day, enabled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)",
        params![
            input.instrument.market,
            input.instrument.kind,
            input.instrument.symbol,
            input.name,
            input.rule_type.as_str(),
            input.threshold,
            cooldown,
            i64::from(input.once_per_day),
        ],
    )?;
    let alerts = list_alerts(&tx)?;
    tx.commit()?;
    Ok(alerts)
}

pub fn toggle_alert(
    connection: &mut Connection,
    id: i64,
    enabled: bool,
) -> Result<Vec<PriceAlert>> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE price_alerts SET enabled = ?1 WHERE id = ?2 AND removed_at IS NULL",
        params![i64::from(enabled), id],
    )?;
    let alerts = list_alerts(&tx)?;
    tx.commit()?;
    Ok(alerts)
}

pub fn delete_alert(connection: &mut Connection, id: i64) -> Result<Vec<PriceAlert>> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE price_alerts SET removed_at = CURRENT_TIMESTAMP, enabled = 0
         WHERE id = ?1 AND removed_at IS NULL",
        params![id],
    )?;
    let alerts = list_alerts(&tx)?;
    tx.commit()?;
    Ok(alerts)
}

/// Atomically verifies the alert is still active, enabled, and not yet triggered inside
/// the cooldown / `once_per_day` window before persisting the trigger and event.
///
/// Returns `Ok(None)` if the user disabled or deleted the alert (or another tick already
/// triggered it) while the network quote fetch was in flight.
pub fn record_trigger(
    connection: &mut Connection,
    hit: &AlertTriggerHit,
) -> Result<Option<(AlertEvent, usize)>> {
    struct LiveAlertState {
        enabled: i64,
        removed_at: Option<String>,
        cooldown_seconds: i64,
        once_per_day: i64,
        last_triggered_at: Option<i64>,
        last_triggered_date: Option<String>,
    }

    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let live_row = tx
        .query_row(
            "SELECT enabled, removed_at, cooldown_seconds, once_per_day,
                    last_triggered_at, last_triggered_date
             FROM price_alerts WHERE id = ?1",
            params![hit.alert.id],
            |row| {
                Ok(LiveAlertState {
                    enabled: row.get(0)?,
                    removed_at: row.get(1)?,
                    cooldown_seconds: row.get(2)?,
                    once_per_day: row.get(3)?,
                    last_triggered_at: row.get(4)?,
                    last_triggered_date: row.get(5)?,
                })
            },
        )
        .optional()?;

    let Some(live) = live_row else {
        return Ok(None);
    };
    if live.removed_at.is_some() || live.enabled == 0 {
        return Ok(None);
    }
    if live.once_per_day != 0 {
        if live.last_triggered_date.as_deref() == Some(hit.triggered_date.as_str()) {
            return Ok(None);
        }
    } else if let Some(prev_ts) = live.last_triggered_at
        && hit.triggered_at.saturating_sub(prev_ts) < live.cooldown_seconds.max(0)
    {
        return Ok(None);
    }

    let updated = tx.execute(
        "UPDATE price_alerts
         SET last_triggered_at = ?1, last_triggered_date = ?2
         WHERE id = ?3 AND removed_at IS NULL AND enabled = 1",
        params![hit.triggered_at, hit.triggered_date, hit.alert.id],
    )?;
    if updated == 0 {
        return Ok(None);
    }

    tx.execute(
        "INSERT INTO alert_events
         (alert_id, market, kind, symbol, name, rule_type, threshold,
          trigger_price, change_percent, quote_time, source, triggered_at, triggered_at_text)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            hit.alert.id,
            hit.alert.market,
            hit.alert.kind,
            hit.alert.symbol,
            hit.alert.name,
            hit.alert.rule_type.as_str(),
            hit.alert.threshold,
            hit.trigger_price,
            hit.change_percent,
            hit.quote_time,
            hit.source,
            hit.triggered_at,
            hit.triggered_at_text,
        ],
    )?;
    let event_id = tx.last_insert_rowid();
    let event = tx.query_row(
        "SELECT id, alert_id, market, kind, symbol, name, rule_type, threshold,
                trigger_price, change_percent, quote_time, source,
                triggered_at, triggered_at_text, acknowledged_at
         FROM alert_events WHERE id = ?1",
        params![event_id],
        map_event_row,
    )?;
    let enabled_count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM price_alerts WHERE removed_at IS NULL AND enabled = 1",
        [],
        |row| row.get(0),
    )?;
    tx.commit()?;
    Ok(Some((event, enabled_count.max(0) as usize)))
}

pub fn record_test_event(
    connection: &mut Connection,
    instrument: Instrument,
    quote: Option<&Quote>,
    now_beijing: DateTime<FixedOffset>,
) -> Result<AlertEvent> {
    let price = quote.and_then(Quote::effective_price).unwrap_or(0.0);
    let change_percent = quote.and_then(|q| q.change_percent);
    let quote_time = quote
        .map(|q| format!("{} {}", q.trading_date, q.time))
        .unwrap_or_else(|| now_beijing.format("%Y-%m-%d %H:%M:%S").to_string());
    let name = quote.map(|q| q.name.as_str()).unwrap_or(instrument.name);
    let triggered_at = now_beijing.timestamp();
    let triggered_at_text = now_beijing.format("%H:%M:%S").to_string();

    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO alert_events
         (alert_id, market, kind, symbol, name, rule_type, threshold,
          trigger_price, change_percent, quote_time, source, triggered_at, triggered_at_text)
         VALUES (0, ?1, ?2, ?3, ?4, 'price_above', ?5, ?6, ?7, ?8, '测试通知', ?9, ?10)",
        params![
            instrument.market,
            instrument.kind,
            instrument.symbol,
            name,
            price,
            price,
            change_percent,
            quote_time,
            triggered_at,
            triggered_at_text,
        ],
    )?;
    let event_id = tx.last_insert_rowid();
    let event = tx.query_row(
        "SELECT id, alert_id, market, kind, symbol, name, rule_type, threshold,
                trigger_price, change_percent, quote_time, source,
                triggered_at, triggered_at_text, acknowledged_at
         FROM alert_events WHERE id = ?1",
        params![event_id],
        map_event_row,
    )?;
    tx.commit()?;
    Ok(event)
}

pub fn list_recent_events(connection: &Connection, limit: usize) -> Result<Vec<AlertEvent>> {
    let mut stmt = connection.prepare(
        "SELECT id, alert_id, market, kind, symbol, name, rule_type, threshold,
                trigger_price, change_percent, quote_time, source,
                triggered_at, triggered_at_text, acknowledged_at
         FROM alert_events
         ORDER BY triggered_at DESC, id DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit as i64], map_event_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn acknowledge_event(connection: &mut Connection, event_id: i64) -> Result<Vec<AlertEvent>> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE alert_events SET acknowledged_at = CURRENT_TIMESTAMP
         WHERE id = ?1 AND acknowledged_at IS NULL",
        params![event_id],
    )?;
    let events = list_recent_events(&tx, 20)?;
    tx.commit()?;
    Ok(events)
}

pub fn get_allow_after_hours(connection: &Connection) -> Result<bool> {
    let value: Option<String> = connection
        .query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            params![SETTING_ALLOW_AFTER_HOURS],
            |row| row.get(0),
        )
        .optional()?;
    Ok(matches!(value.as_deref(), Some("1" | "true")))
}

pub fn set_allow_after_hours(connection: &mut Connection, allow: bool) -> Result<bool> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SETTING_ALLOW_AFTER_HOURS, if allow { "1" } else { "0" }],
    )?;
    tx.commit()?;
    Ok(allow)
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::{
        instrument::SAMPLE,
        tencent::{BookLevel, Quote},
        watchlist,
    };

    fn dt_bj(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        min: u32,
        sec: u32,
    ) -> DateTime<FixedOffset> {
        beijing_offset()
            .with_ymd_and_hms(year, month, day, hour, min, sec)
            .single()
            .unwrap()
    }

    fn sample_quote(price: f64, ask1: Option<f64>, bid1: Option<f64>, prev_close: f64) -> Quote {
        let cmp = [Some(price), ask1, bid1, Some(prev_close)]
            .into_iter()
            .flatten()
            .find(|p| *p > 0.0);
        let change = cmp.map(|p| ((p - prev_close) * 100.0).round() / 100.0);
        let change_pct =
            cmp.map(|p| (((p - prev_close) / prev_close) * 100_000.0).round() / 1_000.0);
        Quote {
            code: "sz002241".into(),
            ts_code: "002241.SZ".into(),
            market: "SZ".into(),
            kind: "stock".into(),
            symbol: "002241".into(),
            name: "歌尔股份".into(),
            source: "腾讯行情",
            trading_date: "2026-11-27".into(),
            time: "10:15:02".into(),
            price,
            previous_close: Some(prev_close),
            open: Some(21.80),
            high: Some(22.20),
            low: Some(21.50),
            change,
            change_percent: change_pct,
            volume_ratio: Some(1.2),
            bids: vec![BookLevel {
                price: bid1,
                lots: Some(100.0),
            }],
            asks: vec![BookLevel {
                price: ask1,
                lots: Some(100.0),
            }],
        }
    }

    fn sample_alert(rule_type: AlertRuleType, threshold: f64, once_per_day: bool) -> PriceAlert {
        PriceAlert {
            id: 1,
            market: "SZ".into(),
            kind: "stock".into(),
            symbol: "002241".into(),
            ts_code: "002241.SZ".into(),
            name: "歌尔股份".into(),
            rule_type,
            threshold,
            cooldown_seconds: DEFAULT_COOLDOWN_SECONDS,
            once_per_day,
            enabled: true,
            last_triggered_at: None,
            last_triggered_date: None,
            created_at: "2026-11-27 09:00:00".into(),
        }
    }

    #[test]
    fn validates_a_share_trading_hours_including_lunch_break_and_holidays() {
        // 2026-11-27 is Friday
        assert!(!is_a_share_trading_time(
            dt_bj(2026, 11, 27, 9, 14, 59),
            false
        ));
        assert!(is_a_share_trading_time(
            dt_bj(2026, 11, 27, 9, 15, 0),
            false
        ));
        assert!(is_a_share_trading_time(
            dt_bj(2026, 11, 27, 11, 30, 59),
            false
        ));
        assert!(!is_a_share_trading_time(
            dt_bj(2026, 11, 27, 11, 31, 0),
            false
        ));
        assert!(!is_a_share_trading_time(
            dt_bj(2026, 11, 27, 12, 0, 0),
            false
        ));
        assert!(is_a_share_trading_time(
            dt_bj(2026, 11, 27, 13, 0, 0),
            false
        ));
        assert!(is_a_share_trading_time(
            dt_bj(2026, 11, 27, 15, 0, 30),
            false
        ));
        assert!(!is_a_share_trading_time(
            dt_bj(2026, 11, 27, 15, 1, 0),
            false
        ));

        // Statutory holiday blocks weekday trading
        assert!(!is_a_share_trading_time(
            dt_bj(2026, 11, 27, 10, 0, 0),
            true
        ));
        // Weekend 2026-11-28 (Saturday)
        assert!(!is_a_share_trading_time(
            dt_bj(2026, 11, 28, 10, 0, 0),
            false
        ));
    }

    #[test]
    fn evaluates_first_hit_lunch_suppression_cooldown_once_per_day_and_zero_price_rules() {
        let mut quotes = HashMap::new();
        let hit_quote = sample_quote(22.08, Some(22.09), Some(22.07), 21.82);
        quotes.insert(hit_quote.storage_key(), hit_quote);

        let mut alert = sample_alert(AlertRuleType::PriceAbove, 22.00, false);
        let morning = dt_bj(2026, 11, 27, 10, 15, 0);

        // 1. First trigger inside trading session
        let hits = evaluate_alerts(&[alert.clone()], &quotes, morning, true, false);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].trigger_price, 22.08);

        // 2. Lunch break (is_trading = false) suppresses normal alerts, unless allow_after_hours = true
        let lunch = dt_bj(2026, 11, 27, 12, 0, 0);
        assert!(evaluate_alerts(&[alert.clone()], &quotes, lunch, false, false).is_empty());
        assert_eq!(
            evaluate_alerts(&[alert.clone()], &quotes, lunch, false, true).len(),
            1
        );

        // 3. Cooldown deduplication within 300s, and re-trigger after 300s
        alert.last_triggered_at = Some(morning.timestamp());
        alert.last_triggered_date = Some("2026-11-27".into());
        let within_cooldown = dt_bj(2026, 11, 27, 10, 19, 59);
        assert!(
            evaluate_alerts(&[alert.clone()], &quotes, within_cooldown, true, false).is_empty()
        );
        let after_cooldown = dt_bj(2026, 11, 27, 10, 20, 0);
        assert_eq!(
            evaluate_alerts(&[alert.clone()], &quotes, after_cooldown, true, false).len(),
            1
        );

        // 4. once_per_day deduplicates same day, ignores stale previous-day quote on new day,
        //    and triggers once a fresh trading_date quote arrives on the next trading day.
        let mut once_alert = sample_alert(AlertRuleType::PriceAbove, 22.00, true);
        once_alert.last_triggered_at = Some(morning.timestamp());
        once_alert.last_triggered_date = Some("2026-11-27".into());
        let later_same_day = dt_bj(2026, 11, 27, 14, 30, 0);
        assert!(
            evaluate_alerts(&[once_alert.clone()], &quotes, later_same_day, true, false).is_empty()
        );
        // Monday 09:15 with Friday's stale quote (`trading_date = "2026-11-27"`) must NOT fire
        // or consume Monday's once_per_day quota!
        let next_day_open = dt_bj(2026, 11, 30, 9, 15, 0);
        assert!(
            evaluate_alerts(&[once_alert.clone()], &quotes, next_day_open, true, false).is_empty()
        );
        // Once Monday's fresh quote (`trading_date = "2026-11-30"`) arrives, it fires cleanly.
        let mut next_day_quotes = HashMap::new();
        let mut fresh_monday = sample_quote(22.15, Some(22.16), Some(22.14), 22.08);
        fresh_monday.trading_date = "2026-11-30".into();
        fresh_monday.time = "09:30:05".into();
        next_day_quotes.insert(fresh_monday.storage_key(), fresh_monday);
        let next_trading_day = dt_bj(2026, 11, 30, 9, 30, 5);
        assert_eq!(
            evaluate_alerts(
                &[once_alert],
                &next_day_quotes,
                next_trading_day,
                true,
                false
            )
            .len(),
            1
        );

        // 5. Effective price fallback: price=0.00 -> ask1 -> bid1; all-zero skipped (never prevClose)
        let mut zero_with_ask = HashMap::new();
        let q_ask = sample_quote(0.0, Some(22.10), Some(22.05), 21.82);
        zero_with_ask.insert(q_ask.storage_key(), q_ask);
        let ask_hits = evaluate_alerts(
            &[sample_alert(AlertRuleType::PriceAbove, 22.00, false)],
            &zero_with_ask,
            morning,
            true,
            false,
        );
        assert_eq!(ask_hits.len(), 1);
        assert_eq!(ask_hits[0].trigger_price, 22.10);

        let mut zero_all = HashMap::new();
        let q_zero = sample_quote(0.0, Some(0.0), Some(0.0), 25.00);
        zero_all.insert(q_zero.storage_key(), q_zero);
        assert!(
            evaluate_alerts(
                &[sample_alert(AlertRuleType::PriceAbove, 22.00, false)],
                &zero_all,
                morning,
                true,
                false,
            )
            .is_empty()
        );

        // 6. Change percent up & down rules
        let mut down_quotes = HashMap::new();
        let q_down = sample_quote(20.50, Some(20.51), Some(20.49), 21.82); // -6.049%
        down_quotes.insert(q_down.storage_key(), q_down);
        assert_eq!(
            evaluate_alerts(
                &[sample_alert(AlertRuleType::ChangePctDown, 5.0, false)],
                &down_quotes,
                morning,
                true,
                false,
            )
            .len(),
            1
        );
        assert!(
            evaluate_alerts(
                &[sample_alert(AlertRuleType::ChangePctUp, 1.0, false)],
                &down_quotes,
                morning,
                true,
                false,
            )
            .is_empty()
        );
    }

    #[test]
    fn persists_alerts_soft_deletes_events_and_settings_across_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stock.sqlite3");

        let alert_id = {
            let mut conn = watchlist::open(&path).unwrap();
            assert!(!get_allow_after_hours(&conn).unwrap());
            set_allow_after_hours(&mut conn, true).unwrap();
            assert!(get_allow_after_hours(&conn).unwrap());

            let alerts = create_alert(
                &mut conn,
                CreateAlertInput {
                    instrument: SAMPLE,
                    name: SAMPLE.name.into(),
                    rule_type: AlertRuleType::PriceAbove,
                    threshold: 22.00,
                    cooldown_seconds: 300,
                    once_per_day: false,
                },
            )
            .unwrap();
            assert_eq!(alerts.len(), 1);
            assert_eq!(alerts[0].ts_code, "002241.SZ");
            assert!(alerts[0].enabled);

            let hit = AlertTriggerHit {
                alert: alerts[0].clone(),
                trigger_price: 22.08,
                change_percent: Some(1.19),
                quote_time: "2026-11-27 10:18:04".into(),
                source: "腾讯行情".into(),
                triggered_at: 1_795_659_484,
                triggered_date: "2026-11-27".into(),
                triggered_at_text: "10:18:04".into(),
            };
            let (event, enabled_count) = record_trigger(&mut conn, &hit).unwrap().unwrap();
            assert_eq!(event.trigger_price, 22.08);
            assert_eq!(enabled_count, 1);
            assert!(event.acknowledged_at.is_none());

            // Concurrent duplicate hit inside cooldown must be rejected atomically without inserting an event
            let dup_hit = AlertTriggerHit {
                triggered_at: hit.triggered_at + 10,
                ..hit.clone()
            };
            assert!(record_trigger(&mut conn, &dup_hit).unwrap().is_none());
            assert_eq!(list_recent_events(&conn, 10).unwrap().len(), 1);

            let events = acknowledge_event(&mut conn, event.id).unwrap();
            assert!(events[0].acknowledged_at.is_some());

            alerts[0].id
        };

        {
            let mut conn = watchlist::open(&path).unwrap();
            assert!(get_allow_after_hours(&conn).unwrap());
            let alerts = list_alerts(&conn).unwrap();
            assert_eq!(alerts.len(), 1);
            assert_eq!(alerts[0].last_triggered_date.as_deref(), Some("2026-11-27"));

            let toggled = toggle_alert(&mut conn, alert_id, false).unwrap();
            assert!(!toggled[0].enabled);
            assert!(list_enabled_alerts(&conn).unwrap().is_empty());

            // In-flight trigger evaluated before user disabled the alert MUST NOT fire or persist an event
            let stale_disabled_hit = AlertTriggerHit {
                alert: alerts[0].clone(),
                trigger_price: 22.30,
                change_percent: Some(2.2),
                quote_time: "2026-11-27 10:30:00".into(),
                source: "腾讯行情".into(),
                triggered_at: 1_795_660_200,
                triggered_date: "2026-11-27".into(),
                triggered_at_text: "10:30:00".into(),
            };
            assert!(
                record_trigger(&mut conn, &stale_disabled_hit)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(list_recent_events(&conn, 10).unwrap().len(), 1);

            let after_delete = delete_alert(&mut conn, alert_id).unwrap();
            assert!(after_delete.is_empty());
            // In-flight trigger after deletion also returns None
            assert!(
                record_trigger(&mut conn, &stale_disabled_hit)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(list_recent_events(&conn, 10).unwrap().len(), 1);
            let total_rows: i64 = conn
                .query_row("SELECT COUNT(*) FROM price_alerts", [], |r| r.get(0))
                .unwrap();
            assert_eq!(total_rows, 1);
        }
    }
}
