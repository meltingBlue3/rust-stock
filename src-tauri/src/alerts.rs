use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Mutex,
    time::Duration,
};

use anyhow::{Result, bail};
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, Timelike, Utc, Weekday};
use chrono_tz::{America, Asia, Tz};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    instrument::{Instrument, currency_for, default_price_decimals, timezone_for},
    tencent::Quote,
    watchlist,
};

pub const DEFAULT_COOLDOWN_SECONDS: i64 = 300;
const SETTING_ALLOW_AFTER_HOURS: &str = "allow_after_hours_alerts";
const CALENDAR_CONFIRMED_TTL_SECS: i64 = 86_400;
const CALENDAR_FALLBACK_TTL_SECS: i64 = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarketSessionKind {
    Cn,
    Hk,
    Us,
}

impl MarketSessionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cn => "CN",
            Self::Hk => "HK",
            Self::Us => "US",
        }
    }

    pub fn timezone(self) -> Tz {
        match self {
            Self::Cn => Asia::Shanghai,
            Self::Hk => Asia::Hong_Kong,
            Self::Us => America::New_York,
        }
    }

    pub fn from_instrument_parts(market: &str, symbol: &str) -> Option<Self> {
        match timezone_for(market, symbol) {
            "Asia/Shanghai" if matches!(market, "SH" | "SZ" | "BJ" | "CSI") => Some(Self::Cn),
            "Asia/Hong_Kong" => Some(Self::Hk),
            "America/New_York" => Some(Self::Us),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TradingPhase {
    PreMarket,
    Open,
    LunchBreak,
    PostMarket,
    Closed,
}

impl TradingPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreMarket => "pre",
            Self::Open => "open",
            Self::LunchBreak => "lunch",
            Self::PostMarket => "post",
            Self::Closed => "closed",
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MarketSessionInfo {
    pub market: &'static str,
    pub phase: &'static str,
    pub label: String,
    pub timezone_abbr: String,
    pub is_trading: bool,
    pub exchange_date: String,
    pub local_time: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AllMarketSessions {
    pub cn: MarketSessionInfo,
    pub hk: MarketSessionInfo,
    pub us: MarketSessionInfo,
}

impl AllMarketSessions {
    pub fn any_trading(&self) -> bool {
        self.cn.is_trading || self.hk.is_trading || self.us.is_trading
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MarketHolidayFlags {
    pub cn_holiday: bool,
    pub hk_holiday: bool,
    pub us_holiday: bool,
}

impl MarketHolidayFlags {
    pub fn is_holiday(self, kind: MarketSessionKind) -> bool {
        match kind {
            MarketSessionKind::Cn => self.cn_holiday,
            MarketSessionKind::Hk => self.hk_holiday,
            MarketSessionKind::Us => self.us_holiday,
        }
    }
}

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
        self.format_threshold_for_market(threshold, "CNY", 2)
    }

    pub fn format_threshold_for_market(
        self,
        threshold: f64,
        currency: &str,
        decimals: u8,
    ) -> String {
        let prec = usize::from(decimals);
        match self {
            Self::PriceAbove | Self::PriceBelow => match currency {
                "HKD" => format!("{} HK${threshold:.prec$}", self.operator_text()),
                "USD" => format!("{} ${threshold:.prec$}", self.operator_text()),
                "" => format!("{} {threshold:.prec$} 点", self.operator_text()),
                _ => format!("{} {threshold:.prec$} 元", self.operator_text()),
            },
            Self::ChangePctUp | Self::ChangePctDown => {
                format!("{} {threshold:.2}%", self.operator_text())
            }
        }
    }
}

fn alert_price_decimals(price: f64, market: &str, kind: &str) -> u8 {
    if market == "HK" && (price * 100.0 - (price * 100.0).round()).abs() > 1e-8 {
        3
    } else {
        default_price_decimals(market, kind)
    }
}

pub fn format_price_for_market(price: f64, market: &str, kind: &str) -> String {
    let currency = currency_for(market, kind);
    let decimals = usize::from(alert_price_decimals(price, market, kind));
    match currency {
        "HKD" => format!("HK${price:.decimals$}"),
        "USD" => format!("${price:.decimals$}"),
        "" => format!("{price:.decimals$} 点"),
        _ => format!("{price:.decimals$} 元"),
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
        Instrument::from_key(&self.market, &self.kind, &self.symbol)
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

impl AlertEvent {
    pub fn storage_key(&self) -> String {
        format!("{}:{}:{}", self.market, self.kind, self.symbol)
    }

    pub fn formatted_threshold(&self) -> String {
        let currency = currency_for(&self.market, &self.kind);
        let decimals = alert_price_decimals(self.threshold, &self.market, &self.kind);
        self.rule_type
            .format_threshold_for_market(self.threshold, currency, decimals)
    }

    pub fn formatted_trigger_price(&self) -> String {
        format_price_for_market(self.trigger_price, &self.market, &self.kind)
    }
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

/// Checks whether a Beijing timestamp falls within A-share / BJ trading hours:
/// Monday–Friday, not a statutory holiday, `09:15–11:30` or `13:00–15:00` (inclusive of 15:00:xx).
pub fn is_a_share_trading_time(dt_beijing: DateTime<FixedOffset>, is_holiday: bool) -> bool {
    if is_holiday || matches!(dt_beijing.weekday(), Weekday::Sat | Weekday::Sun) {
        return false;
    }
    let minutes_of_day = dt_beijing.hour() * 60 + dt_beijing.minute();
    let morning = (9 * 60 + 15..=11 * 60 + 30).contains(&minutes_of_day);
    let afternoon = (13 * 60..=15 * 60).contains(&minutes_of_day);
    morning || afternoon
}

pub fn cn_trading_phase(dt_shanghai: DateTime<Tz>, is_holiday: bool) -> TradingPhase {
    if is_holiday || matches!(dt_shanghai.weekday(), Weekday::Sat | Weekday::Sun) {
        return TradingPhase::Closed;
    }
    let mins = dt_shanghai.hour() * 60 + dt_shanghai.minute();
    if (9 * 60 + 15..=11 * 60 + 30).contains(&mins) || (13 * 60..=15 * 60).contains(&mins) {
        TradingPhase::Open
    } else if (11 * 60 + 31..13 * 60).contains(&mins) {
        TradingPhase::LunchBreak
    } else {
        TradingPhase::Closed
    }
}

/// HKEX trading hours in `Asia/Hong_Kong` (matching legacy `IsHKTradingTime`):
/// - `09:00–12:00` (pre-open auction + morning session, inclusive of 12:00:xx)
/// - `12:01–12:59` lunch break (60m, suppressed)
/// - `13:00–16:10` (afternoon session + closing auction, inclusive of 16:10:xx)
pub fn hk_trading_phase(dt_hk: DateTime<Tz>, is_holiday: bool) -> TradingPhase {
    if is_holiday || matches!(dt_hk.weekday(), Weekday::Sat | Weekday::Sun) {
        return TradingPhase::Closed;
    }
    let mins = dt_hk.hour() * 60 + dt_hk.minute();
    if (9 * 60..=12 * 60).contains(&mins) || (13 * 60..=16 * 60 + 10).contains(&mins) {
        TradingPhase::Open
    } else if (12 * 60 + 1..13 * 60).contains(&mins) {
        TradingPhase::LunchBreak
    } else {
        TradingPhase::Closed
    }
}

/// US equity trading hours in `America/New_York` (auto EST UTC-5 / EDT UTC-4 DST, matching legacy `IsUSTradingTime`):
/// - `04:00–09:29` Pre-market (`PreMarket`)
/// - `09:30–16:00` Regular trading (`Open`)
/// - `16:00–20:00` After-hours (`PostMarket`)
pub fn us_trading_phase(dt_ny: DateTime<Tz>, is_holiday: bool) -> TradingPhase {
    if is_holiday || matches!(dt_ny.weekday(), Weekday::Sat | Weekday::Sun) {
        return TradingPhase::Closed;
    }
    let mins = dt_ny.hour() * 60 + dt_ny.minute();
    if (4 * 60..9 * 60 + 30).contains(&mins) {
        TradingPhase::PreMarket
    } else if (9 * 60 + 30..16 * 60).contains(&mins) {
        TradingPhase::Open
    } else if (16 * 60..=20 * 60).contains(&mins) {
        TradingPhase::PostMarket
    } else {
        TradingPhase::Closed
    }
}

pub fn market_trading_phase(
    kind: MarketSessionKind,
    now_utc: DateTime<Utc>,
    is_holiday: bool,
) -> TradingPhase {
    let local = now_utc.with_timezone(&kind.timezone());
    match kind {
        MarketSessionKind::Cn => cn_trading_phase(local, is_holiday),
        MarketSessionKind::Hk => hk_trading_phase(local, is_holiday),
        MarketSessionKind::Us => us_trading_phase(local, is_holiday),
    }
}

pub fn is_phase_active(kind: MarketSessionKind, phase: TradingPhase) -> bool {
    match kind {
        MarketSessionKind::Cn | MarketSessionKind::Hk => phase == TradingPhase::Open,
        MarketSessionKind::Us => matches!(
            phase,
            TradingPhase::PreMarket | TradingPhase::Open | TradingPhase::PostMarket
        ),
    }
}

pub fn is_hk_trading_time(now_utc: DateTime<Utc>, is_holiday: bool) -> bool {
    is_phase_active(
        MarketSessionKind::Hk,
        market_trading_phase(MarketSessionKind::Hk, now_utc, is_holiday),
    )
}

pub fn is_us_trading_time(now_utc: DateTime<Utc>, is_holiday: bool) -> bool {
    is_phase_active(
        MarketSessionKind::Us,
        market_trading_phase(MarketSessionKind::Us, now_utc, is_holiday),
    )
}

pub fn build_market_session_info(
    kind: MarketSessionKind,
    now_utc: DateTime<Utc>,
    is_holiday: bool,
) -> MarketSessionInfo {
    let local = now_utc.with_timezone(&kind.timezone());
    let phase = market_trading_phase(kind, now_utc, is_holiday);
    let is_trading = is_phase_active(kind, phase);
    let tz_abbr = match kind {
        MarketSessionKind::Cn => "CST".to_string(),
        MarketSessionKind::Hk => "HKT".to_string(),
        MarketSessionKind::Us => local.format("%Z").to_string(),
    };
    let label = match (kind, phase) {
        (MarketSessionKind::Cn, TradingPhase::Open) => format!("A股 盘中 · {tz_abbr}"),
        (MarketSessionKind::Cn, TradingPhase::LunchBreak) => "A股 午休 11:30-13:00".to_string(),
        (MarketSessionKind::Cn, _) => format!("A股 休市 · {tz_abbr}"),
        (MarketSessionKind::Hk, TradingPhase::Open) => format!("港股 盘中 · {tz_abbr}"),
        (MarketSessionKind::Hk, TradingPhase::LunchBreak) => "港股 午休 12:00-13:00".to_string(),
        (MarketSessionKind::Hk, _) => format!("港股 休市 · {tz_abbr}"),
        (MarketSessionKind::Us, TradingPhase::PreMarket) => format!("美股 盘前 · {tz_abbr}"),
        (MarketSessionKind::Us, TradingPhase::Open) => format!("美股 盘中 · {tz_abbr}"),
        (MarketSessionKind::Us, TradingPhase::PostMarket) => format!("美股 盘后 · {tz_abbr}"),
        (MarketSessionKind::Us, _) => format!("美股 休市 · {tz_abbr}"),
    };

    MarketSessionInfo {
        market: kind.as_str(),
        phase: phase.as_str(),
        label,
        timezone_abbr: tz_abbr,
        is_trading,
        exchange_date: local.format("%Y-%m-%d").to_string(),
        local_time: local.format("%H:%M:%S").to_string(),
    }
}

pub fn build_all_market_sessions(
    now_utc: DateTime<Utc>,
    holidays: MarketHolidayFlags,
) -> AllMarketSessions {
    AllMarketSessions {
        cn: build_market_session_info(MarketSessionKind::Cn, now_utc, holidays.cn_holiday),
        hk: build_market_session_info(MarketSessionKind::Hk, now_utc, holidays.hk_holiday),
        us: build_market_session_info(MarketSessionKind::Us, now_utc, holidays.us_holiday),
    }
}

/// Caches CN (`timor.tech`), HK (`100.HSI`), and US (`fincalapi.com` NYSE) holiday status
/// in memory and in SQLite `market_calendar_cache`, failing open to weekday-only when offline.
pub struct HolidayCache {
    cached: Mutex<HashMap<(MarketSessionKind, String), CalendarEntry>>,
}

#[derive(Clone, Copy)]
struct CalendarEntry {
    is_holiday: bool,
    confirmed: bool,
    expires_at: i64,
}

impl HolidayCache {
    pub fn new() -> Self {
        Self {
            cached: Mutex::new(HashMap::new()),
        }
    }

    pub async fn is_market_holiday(
        &self,
        client: &reqwest::Client,
        db_path: Option<&Path>,
        kind: MarketSessionKind,
        now_utc: DateTime<Utc>,
    ) -> bool {
        self.market_holiday(
            client,
            db_path,
            kind,
            now_utc.with_timezone(&kind.timezone()).date_naive(),
            true,
        )
        .await
        .unwrap_or(false)
    }

    pub(crate) async fn market_holiday(
        &self,
        client: &reqwest::Client,
        db_path: Option<&Path>,
        kind: MarketSessionKind,
        local: NaiveDate,
        persist: bool,
    ) -> Option<bool> {
        self.resolve_market_holiday(client, db_path, kind, local, persist, false)
            .await
    }

    pub(crate) async fn confirm_cn_holiday(
        &self,
        client: &reqwest::Client,
        db_path: &Path,
        local: NaiveDate,
    ) -> Option<bool> {
        self.resolve_market_holiday(
            client,
            Some(db_path),
            MarketSessionKind::Cn,
            local,
            true,
            true,
        )
        .await
    }

    async fn resolve_market_holiday(
        &self,
        client: &reqwest::Client,
        db_path: Option<&Path>,
        kind: MarketSessionKind,
        local: NaiveDate,
        persist: bool,
        retry_unconfirmed: bool,
    ) -> Option<bool> {
        if matches!(local.weekday(), Weekday::Sat | Weekday::Sun) {
            return Some(true);
        }
        let date_key = local.format("%Y-%m-%d").to_string();
        let now = Utc::now();
        let now_ts = now.timestamp();
        let historical = !persist && local < now.with_timezone(&kind.timezone()).date_naive();
        let key = (kind, date_key.clone());

        if let Ok(guard) = self.cached.lock()
            && let Some(entry) = guard.get(&key)
            && (entry.expires_at > now_ts || (historical && entry.confirmed))
            && (entry.confirmed || !retry_unconfirmed)
        {
            return entry.confirmed.then_some(entry.is_holiday);
        }

        if let Some(path) = db_path {
            let cached_date = date_key.clone();
            if let Ok(Some(entry)) = watchlist::with_database(path.to_owned(), move |conn| {
                Ok(read_calendar_entry(
                    conn,
                    kind.as_str(),
                    &cached_date,
                    now_ts,
                    historical,
                ))
            })
            .await
                && (entry.confirmed || !retry_unconfirmed)
            {
                if let Ok(mut guard) = self.cached.lock() {
                    guard.insert(key, entry);
                }
                return entry.confirmed.then_some(entry.is_holiday);
            }
        }

        let (is_holiday, confirmed) = match kind {
            MarketSessionKind::Cn => {
                let seconds = if retry_unconfirmed { 5 } else { 2 };
                probe_cn_holiday(client, &date_key, Duration::from_secs(seconds)).await
            }
            MarketSessionKind::Hk => probe_hk_holiday(client, &date_key).await,
            MarketSessionKind::Us => probe_us_holiday(client, &date_key).await,
        };

        let ttl = if confirmed {
            CALENDAR_CONFIRMED_TTL_SECS
        } else {
            CALENDAR_FALLBACK_TTL_SECS
        };
        let entry = CalendarEntry {
            is_holiday,
            confirmed,
            expires_at: now_ts + ttl,
        };

        if let Ok(mut guard) = self.cached.lock() {
            guard.insert(key, entry);
        }
        if let Some(path) = db_path
            && persist
        {
            let _ = watchlist::with_database(path.to_owned(), move |conn| {
                write_calendar_entry(conn, kind.as_str(), &date_key, entry)
            })
            .await;
        }
        confirmed.then_some(is_holiday)
    }

    pub async fn resolve_all_holidays(
        &self,
        client: &reqwest::Client,
        db_path: Option<&Path>,
        now_utc: DateTime<Utc>,
    ) -> MarketHolidayFlags {
        let (cn_holiday, hk_holiday, us_holiday) = tokio::join!(
            self.is_market_holiday(client, db_path, MarketSessionKind::Cn, now_utc),
            self.is_market_holiday(client, db_path, MarketSessionKind::Hk, now_utc),
            self.is_market_holiday(client, db_path, MarketSessionKind::Us, now_utc),
        );
        MarketHolidayFlags {
            cn_holiday,
            hk_holiday,
            us_holiday,
        }
    }
}

impl Default for HolidayCache {
    fn default() -> Self {
        Self::new()
    }
}

fn read_calendar_entry(
    conn: &Connection,
    market: &str,
    trade_date: &str,
    now_ts: i64,
    historical: bool,
) -> Option<CalendarEntry> {
    conn.query_row(
        "SELECT is_trading, expires_at, confirmed FROM market_calendar_cache
         WHERE market = ?1 AND trade_date = ?2 AND (expires_at > ?3 OR (?4 AND confirmed))",
        params![market, trade_date, now_ts, historical],
        |r| {
            Ok(CalendarEntry {
                is_holiday: !r.get::<_, bool>(0)?,
                expires_at: r.get(1)?,
                confirmed: r.get(2)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

#[cfg(test)]
fn read_calendar_cache(
    db_path: &Path,
    market: &str,
    trade_date: &str,
    now_ts: i64,
) -> Option<bool> {
    read_calendar_entry(
        &watchlist::open(db_path).ok()?,
        market,
        trade_date,
        now_ts,
        false,
    )
    .map(|entry| !entry.is_holiday)
}

pub(crate) fn cached_market_holidays(
    conn: &Connection,
    kind: MarketSessionKind,
    now_ts: i64,
) -> Result<HashSet<NaiveDate>> {
    let mut statement = conn.prepare(
        "SELECT trade_date FROM market_calendar_cache
         WHERE market = ?1 AND is_trading = 0 AND expires_at > ?2",
    )?;
    let dates = statement.query_map(params![kind.as_str(), now_ts], |row| {
        row.get::<_, String>(0)
    })?;
    let mut holidays = HashSet::new();
    for date in dates {
        if let Ok(date) = NaiveDate::parse_from_str(&date?, "%Y-%m-%d") {
            holidays.insert(date);
        }
    }
    Ok(holidays)
}

pub fn write_calendar_cache(
    db_path: &Path,
    market: &str,
    trade_date: &str,
    is_trading: bool,
    expires_at: i64,
) -> Result<()> {
    write_calendar_entry(
        &watchlist::open(db_path)?,
        market,
        trade_date,
        CalendarEntry {
            is_holiday: !is_trading,
            confirmed: true,
            expires_at,
        },
    )
}

fn write_calendar_entry(
    conn: &Connection,
    market: &str,
    trade_date: &str,
    entry: CalendarEntry,
) -> Result<()> {
    conn.execute(
        "INSERT INTO market_calendar_cache (market, trade_date, is_trading, expires_at, confirmed)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(market, trade_date) DO UPDATE
         SET is_trading = excluded.is_trading, expires_at = excluded.expires_at,
             confirmed = excluded.confirmed
         WHERE excluded.confirmed OR NOT market_calendar_cache.confirmed
            OR market_calendar_cache.expires_at <= ?6",
        params![
            market,
            trade_date,
            !entry.is_holiday,
            entry.expires_at,
            entry.confirmed,
            Utc::now().timestamp()
        ],
    )?;
    Ok(())
}

async fn probe_cn_holiday(
    client: &reqwest::Client,
    date_key: &str,
    deadline: Duration,
) -> (bool, bool) {
    let url = format!("https://timor.tech/api/holiday/info/{date_key}");
    match tokio::time::timeout(deadline, async {
        client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await
    })
    .await
    {
        Ok(Ok(bytes)) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(json) => {
                let day_type = json
                    .get("type")
                    .and_then(|t| t.get("type"))
                    .and_then(serde_json::Value::as_i64);
                match day_type {
                    Some(1 | 2) => (true, true),
                    Some(0 | 3) => (false, true),
                    _ => (false, false),
                }
            }
            Err(_) => (false, false),
        },
        _ => (false, false),
    }
}

async fn probe_hk_holiday(client: &reqwest::Client, date_key: &str) -> (bool, bool) {
    let date_clean = date_key.replace('-', "");
    let url = format!(
        "https://push2his.eastmoney.com/api/qt/stock/kline/get?secid=100.HSI&fields1=f1&fields2=f51&klt=101&fqt=0&beg={date_clean}&end={date_clean}"
    );
    match tokio::time::timeout(Duration::from_secs(2), client.get(&url).send()).await {
        Ok(Ok(resp)) if resp.status().is_success() => match resp.bytes().await {
            Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(json) => {
                    if let Some(klines) = json
                        .get("data")
                        .and_then(|d| d.get("klines"))
                        .and_then(serde_json::Value::as_array)
                    {
                        return (klines.is_empty(), true);
                    }
                    (false, false)
                }
                Err(_) => (false, false),
            },
            Err(_) => (false, false),
        },
        _ => (false, false),
    }
}

async fn probe_us_holiday(client: &reqwest::Client, date_key: &str) -> (bool, bool) {
    let url = format!("https://fincalapi.com/v1/day_status?calendar=NYSE&date={date_key}");
    match tokio::time::timeout(Duration::from_secs(2), client.get(&url).send()).await {
        Ok(Ok(resp)) if resp.status().is_success() => match resp.bytes().await {
            Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(json) => {
                    if let Some(is_holiday) =
                        json.get("is_holiday").and_then(serde_json::Value::as_bool)
                    {
                        return (is_holiday, true);
                    }
                    (false, false)
                }
                Err(_) => (false, false),
            },
            Err(_) => (false, false),
        },
        _ => (false, false),
    }
}

struct AlertObservation<'a> {
    price: f64,
    change_percent: Option<f64>,
    trading_date: &'a str,
    time: &'a str,
    source: &'a str,
}

fn regular_observation(quote: &Quote) -> Option<AlertObservation<'_>> {
    let price = quote.effective_price()?;
    let change_percent = quote.change_percent.or_else(|| {
        quote
            .previous_close
            .filter(|prev| prev.is_finite() && *prev > 0.0)
            .map(|prev| (((price - prev) / prev) * 100_000.0).round() / 1_000.0)
    });
    Some(AlertObservation {
        price,
        change_percent,
        trading_date: quote.trading_date.as_deref()?,
        time: quote.time.as_deref()?,
        source: quote.source,
    })
}

fn observation_for_phase(quote: &Quote, phase: TradingPhase) -> Option<AlertObservation<'_>> {
    let session = match (quote.market.as_str(), phase) {
        ("US", TradingPhase::PreMarket | TradingPhase::PostMarket) => phase.as_str(),
        _ => return regular_observation(quote),
    };
    let extended = quote
        .extended_quote
        .as_ref()
        .filter(|q| q.session == session)?;
    Some(AlertObservation {
        price: extended.price,
        change_percent: extended.change_percent,
        trading_date: extended.trading_date.as_deref()?,
        time: extended.exchange_time.as_deref()?,
        source: if session == "pre" {
            "新浪美股盘前"
        } else {
            "新浪美股盘后"
        },
    })
}

pub(crate) fn market_observation_price(
    quote: &Quote,
    phase: TradingPhase,
    exchange_day: &str,
) -> Option<f64> {
    let observation = observation_for_phase(quote, phase)?;
    (observation.trading_date == exchange_day
        && observation.price.is_finite()
        && observation.price > 0.0)
        .then_some(observation.price)
}

fn evaluate_observation(
    alert: &PriceAlert,
    observed: AlertObservation<'_>,
    exchange_today: &str,
    is_trading_session: bool,
    now_ts: i64,
    now_text: &str,
) -> Option<AlertTriggerHit> {
    if !alert.enabled
        || observed.trading_date > exchange_today
        || (is_trading_session && observed.trading_date != exchange_today)
        || alert
            .last_triggered_date
            .as_deref()
            .is_some_and(|last| observed.trading_date < last)
    {
        return None;
    }
    if alert.once_per_day {
        if alert.last_triggered_date.as_deref() == Some(exchange_today) {
            return None;
        }
    } else if alert
        .last_triggered_at
        .is_some_and(|last| now_ts.saturating_sub(last) < alert.cooldown_seconds.max(0))
    {
        return None;
    }
    let matched = match alert.rule_type {
        AlertRuleType::PriceAbove => observed.price >= alert.threshold,
        AlertRuleType::PriceBelow => observed.price <= alert.threshold,
        AlertRuleType::ChangePctUp => observed
            .change_percent
            .is_some_and(|pct| pct >= alert.threshold),
        AlertRuleType::ChangePctDown => observed
            .change_percent
            .is_some_and(|pct| pct <= -alert.threshold),
    };
    matched.then(|| AlertTriggerHit {
        alert: alert.clone(),
        trigger_price: observed.price,
        change_percent: observed.change_percent,
        quote_time: format!("{} {}", observed.trading_date, observed.time),
        source: observed.source.to_string(),
        triggered_at: now_ts,
        triggered_date: exchange_today.to_string(),
        triggered_at_text: now_text.to_string(),
    })
}

pub fn evaluate_alerts_multi_market(
    alerts: &[PriceAlert],
    quotes_by_key: &HashMap<String, Quote>,
    now_utc: DateTime<Utc>,
    holidays: MarketHolidayFlags,
    allow_after_hours: bool,
) -> Vec<AlertTriggerHit> {
    let now_text = now_utc
        .with_timezone(&beijing_offset())
        .format("%H:%M:%S")
        .to_string();
    alerts
        .iter()
        .filter_map(|alert| {
            let kind = MarketSessionKind::from_instrument_parts(&alert.market, &alert.symbol)?;
            let phase = market_trading_phase(kind, now_utc, holidays.is_holiday(kind));
            let is_trading = is_phase_active(kind, phase);
            if !is_trading && !allow_after_hours {
                return None;
            }
            let quote = quotes_by_key.get(&alert.storage_key())?;
            let observed = observation_for_phase(quote, phase)?;
            let exchange_today = now_utc
                .with_timezone(&kind.timezone())
                .format("%Y-%m-%d")
                .to_string();
            evaluate_observation(
                alert,
                observed,
                &exchange_today,
                is_trading,
                now_utc.timestamp(),
                &now_text,
            )
        })
        .collect()
}

/// Phase 2 A-share evaluator with an explicit session override.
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
    let today = now_beijing.format("%Y-%m-%d").to_string();
    let now_text = now_beijing.format("%H:%M:%S").to_string();
    alerts
        .iter()
        .filter_map(|alert| {
            let quote = quotes_by_key.get(&alert.storage_key())?;
            let observed = regular_observation(quote)?;
            evaluate_observation(
                alert,
                observed,
                &today,
                is_trading_session,
                now_beijing.timestamp(),
                &now_text,
            )
        })
        .collect()
}

fn format_ts_code(market: &str, symbol: &str) -> String {
    if market == "GLOBAL" {
        symbol.to_string()
    } else {
        format!("{symbol}.{market}")
    }
}

fn map_alert_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PriceAlert> {
    let market: String = row.get(1)?;
    let kind: String = row.get(2)?;
    let symbol: String = row.get(3)?;
    let rule_raw: String = row.get(5)?;
    let rule_type = AlertRuleType::parse(&rule_raw).unwrap_or(AlertRuleType::PriceAbove);
    Ok(PriceAlert {
        id: row.get(0)?,
        ts_code: format_ts_code(&market, &symbol),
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
        ts_code: format_ts_code(&market, &symbol),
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
            input.instrument.market.as_ref(),
            input.instrument.kind.as_ref(),
            input.instrument.symbol.as_ref(),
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
    instrument: &Instrument,
    quote: Option<&Quote>,
    now_beijing: DateTime<FixedOffset>,
) -> Result<AlertEvent> {
    let price = quote.and_then(Quote::effective_price).unwrap_or(0.0);
    let change_percent = quote.and_then(|q| q.change_percent);
    let quote_time = quote
        .and_then(|q| q.trading_date.as_deref().zip(q.time.as_deref()))
        .map(|(date, time)| format!("{date} {time}"))
        .unwrap_or_else(|| "未知".to_string());
    let name = quote
        .map(|q| q.name.as_str())
        .unwrap_or(instrument.name.as_ref());
    let triggered_at = now_beijing.timestamp();
    let triggered_at_text = now_beijing.format("%H:%M:%S").to_string();

    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO alert_events
         (alert_id, market, kind, symbol, name, rule_type, threshold,
          trigger_price, change_percent, quote_time, source, triggered_at, triggered_at_text)
         VALUES (0, ?1, ?2, ?3, ?4, 'price_above', ?5, ?6, ?7, ?8, '测试通知', ?9, ?10)",
        params![
            instrument.market.as_ref(),
            instrument.kind.as_ref(),
            instrument.symbol.as_ref(),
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

    fn dt_utc(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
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
            trading_date: Some("2026-11-27".into()),
            time: Some("10:15:02".into()),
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
            currency: "CNY".into(),
            price_decimals: 2,
            volume_unit: "手".into(),
            timezone: "Asia/Shanghai".into(),
            has_orderbook: true,
            extended_quote: None,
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
        assert!(!is_a_share_trading_time(
            dt_bj(2026, 11, 27, 10, 0, 0),
            true
        ));
        assert!(!is_a_share_trading_time(
            dt_bj(2026, 11, 28, 10, 0, 0),
            false
        ));
    }

    #[test]
    fn validates_hk_lunch_break_and_us_est_vs_edt_dst_sessions() {
        // HKEX (UTC+8, Friday 2026-11-27):
        // 08:59 HKT = 00:59 UTC -> Closed
        assert_eq!(
            market_trading_phase(MarketSessionKind::Hk, dt_utc(2026, 11, 27, 0, 59, 0), false),
            TradingPhase::Closed
        );
        // 09:00 HKT = 01:00 UTC -> Open
        assert_eq!(
            market_trading_phase(MarketSessionKind::Hk, dt_utc(2026, 11, 27, 1, 0, 0), false),
            TradingPhase::Open
        );
        // 12:00 HKT = 04:00 UTC -> Open; 12:01 HKT = 04:01 UTC -> LunchBreak (suppressed!)
        assert!(is_hk_trading_time(dt_utc(2026, 11, 27, 4, 0, 30), false));
        assert_eq!(
            market_trading_phase(MarketSessionKind::Hk, dt_utc(2026, 11, 27, 4, 1, 0), false),
            TradingPhase::LunchBreak
        );
        assert!(!is_hk_trading_time(dt_utc(2026, 11, 27, 4, 30, 0), false));
        // 13:00 HKT = 05:00 UTC -> Open; 16:10 HKT = 08:10 UTC -> Open; 16:11 HKT = 08:11 UTC -> Closed
        assert!(is_hk_trading_time(dt_utc(2026, 11, 27, 5, 0, 0), false));
        assert!(is_hk_trading_time(dt_utc(2026, 11, 27, 8, 10, 0), false));
        assert!(!is_hk_trading_time(dt_utc(2026, 11, 27, 8, 11, 0), false));
        // Holiday blocks HK
        assert!(!is_hk_trading_time(dt_utc(2026, 11, 27, 2, 0, 0), true));

        // US Winter EST (UTC-5, Thursday 2026-01-15):
        // 04:00 EST = 09:00 UTC -> PreMarket
        // 09:30 EST = 14:30 UTC (22:30 CST) -> Open
        // 16:00 EST = 21:00 UTC -> Open
        // 16:01 EST = 21:01 UTC -> PostMarket
        // 20:00 EST = 01:00 UTC next day -> PostMarket; 20:01 EST = 01:01 UTC -> Closed
        let est_pre = dt_utc(2026, 1, 15, 9, 0, 0);
        let est_open = dt_utc(2026, 1, 15, 14, 30, 0);
        let est_before_open = dt_utc(2026, 1, 15, 14, 29, 0);
        let est_post = dt_utc(2026, 1, 15, 21, 5, 0);
        let est_closed = dt_utc(2026, 1, 16, 1, 1, 0);
        assert_eq!(
            market_trading_phase(MarketSessionKind::Us, est_pre, false),
            TradingPhase::PreMarket
        );
        assert_eq!(
            market_trading_phase(MarketSessionKind::Us, est_before_open, false),
            TradingPhase::PreMarket
        );
        assert_eq!(
            market_trading_phase(MarketSessionKind::Us, est_open, false),
            TradingPhase::Open
        );
        assert_eq!(
            market_trading_phase(MarketSessionKind::Us, est_post, false),
            TradingPhase::PostMarket
        );
        assert_eq!(
            market_trading_phase(MarketSessionKind::Us, est_closed, false),
            TradingPhase::Closed
        );
        let est_info = build_market_session_info(MarketSessionKind::Us, est_open, false);
        assert_eq!(est_info.timezone_abbr, "EST");
        assert!(est_info.is_trading);

        // US Summer EDT (UTC-4, Wednesday 2026-07-15):
        // 09:30 EDT = 13:30 UTC (21:30 CST) -> Open (1 hour earlier in UTC/CST than EST!)
        let edt_open = dt_utc(2026, 7, 15, 13, 30, 0);
        let edt_before_open = dt_utc(2026, 7, 15, 13, 29, 0);
        let edt_post = dt_utc(2026, 7, 15, 20, 5, 0); // 16:05 EDT
        let edt_closed = dt_utc(2026, 7, 16, 0, 1, 0); // 20:01 EDT
        assert_eq!(
            market_trading_phase(MarketSessionKind::Us, edt_before_open, false),
            TradingPhase::PreMarket
        );
        assert_eq!(
            market_trading_phase(MarketSessionKind::Us, edt_open, false),
            TradingPhase::Open
        );
        assert_eq!(
            market_trading_phase(MarketSessionKind::Us, edt_post, false),
            TradingPhase::PostMarket
        );
        assert_eq!(
            market_trading_phase(MarketSessionKind::Us, edt_closed, false),
            TradingPhase::Closed
        );
        let edt_info = build_market_session_info(MarketSessionKind::Us, edt_open, false);
        assert_eq!(edt_info.timezone_abbr, "EDT");
        assert!(edt_info.is_trading);
    }

    #[test]
    fn evaluates_multi_market_alerts_with_exchange_dates_and_cross_midnight_us_session() {
        // 2026-11-28 02:00 CST (Saturday morning in Beijing!) = 2026-11-27 18:00 UTC = 2026-11-27 13:00 EST (Friday afternoon in NY!).
        // CN & HK are closed (Saturday), while US is OPEN on Friday 2026-11-27.
        let now_utc = dt_utc(2026, 11, 27, 18, 0, 0);

        let cn_alert = sample_alert(AlertRuleType::PriceAbove, 22.00, true);
        let us_alert = PriceAlert {
            id: 2,
            market: "US".into(),
            kind: "stock".into(),
            symbol: "AAPL".into(),
            ts_code: "AAPL.US".into(),
            name: "苹果".into(),
            rule_type: AlertRuleType::PriceAbove,
            threshold: 350.0,
            cooldown_seconds: 300,
            once_per_day: true,
            enabled: true,
            last_triggered_at: None,
            last_triggered_date: None,
            created_at: "2026-11-27 09:00:00".into(),
        };

        let mut quotes = HashMap::new();
        quotes.insert(
            "SZ:stock:002241".into(),
            sample_quote(23.0, Some(23.01), Some(22.99), 22.0),
        );
        quotes.insert(
            "US:stock:AAPL".into(),
            Quote {
                code: "gb_aapl".into(),
                ts_code: "AAPL.US".into(),
                market: "US".into(),
                kind: "stock".into(),
                symbol: "AAPL".into(),
                name: "苹果".into(),
                source: "新浪美股",
                trading_date: Some("2026-11-27".into()),
                time: Some("13:00:00".into()),
                price: 355.58,
                previous_close: Some(354.07),
                open: Some(353.48),
                high: Some(356.75),
                low: Some(345.13),
                change: Some(1.51),
                change_percent: Some(0.43),
                volume_ratio: None,
                bids: Vec::new(),
                asks: Vec::new(),
                currency: "USD".into(),
                price_decimals: 2,
                volume_unit: "股".into(),
                timezone: "America/New_York".into(),
                has_orderbook: false,
                extended_quote: None,
            },
        );

        let hits = evaluate_alerts_multi_market(
            &[cn_alert, us_alert],
            &quotes,
            now_utc,
            MarketHolidayFlags::default(),
            false,
        );
        // Only US triggers (CN is closed on Saturday CST); triggered_date uses NY Friday 2026-11-27!
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].alert.ts_code, "AAPL.US");
        assert_eq!(hits[0].triggered_date, "2026-11-27");
    }

    #[test]
    fn evaluates_us_premarket_only_against_the_current_extended_quote() {
        let aapl = Instrument::lookup("AAPL.US").unwrap();
        let captured = include_bytes!("../tests/fixtures/sina-us-batch.gb18030");
        let quote = crate::sina_quote::parse_single(captured, &aapl).unwrap();
        let alert = |rule_type, threshold| PriceAlert {
            market: "US".into(),
            symbol: "AAPL".into(),
            ts_code: "AAPL.US".into(),
            ..sample_alert(rule_type, threshold, true)
        };
        let rules = [
            alert(AlertRuleType::PriceAbove, 358.0),
            alert(AlertRuleType::PriceBelow, 357.0),
            alert(AlertRuleType::ChangePctUp, 1.0),
        ];
        let now = dt_utc(2026, 11, 27, 10, 3, 0);
        let mut quotes = HashMap::from([(quote.storage_key(), quote)]);
        let evaluate = |quotes: &HashMap<String, Quote>| {
            evaluate_alerts_multi_market(&rules, quotes, now, MarketHolidayFlags::default(), false)
        };
        let hits = evaluate(&quotes);
        assert_eq!(hits.len(), 2);
        assert!(
            hits.iter()
                .all(|hit| hit.trigger_price == 359.20 && hit.quote_time == "2026-11-27 05:02:00")
        );
        let ext = quotes
            .get_mut("US:stock:AAPL")
            .unwrap()
            .extended_quote
            .as_mut()
            .unwrap();
        ext.trading_date = Some("2026-11-25".into());
        assert!(evaluate(&quotes).is_empty());
        let ext = quotes
            .get_mut("US:stock:AAPL")
            .unwrap()
            .extended_quote
            .as_mut()
            .unwrap();
        ext.trading_date = Some("2026-11-27".into());
        ext.session = "post";
        assert!(evaluate(&quotes).is_empty());
        let after_close = dt_utc(2026, 11, 27, 21, 15, 0);
        let ext = quotes
            .get_mut("US:stock:AAPL")
            .unwrap()
            .extended_quote
            .as_mut()
            .unwrap();
        ext.exchange_time = Some("16:14:00".into());
        let hits = evaluate_alerts_multi_market(
            &rules,
            &quotes,
            after_close,
            MarketHolidayFlags::default(),
            false,
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].source, "新浪美股盘后");
        assert_eq!(hits[0].quote_time, "2026-11-27 16:14:00");
    }

    #[test]
    fn rejects_undated_index_snapshots_and_does_not_assume_china_hours() {
        let hsi = Instrument::lookup("100.HSI").unwrap();
        let rank = include_bytes!("../tests/fixtures/tencent-global-indices.json");
        let quote = crate::tencent::parse_global_indices_rank(rank, &[hsi])
            .unwrap()
            .remove(0);
        assert!(quote.trading_date.is_none() && quote.time.is_none());
        let alert = PriceAlert {
            market: "GLOBAL".into(),
            kind: "index".into(),
            symbol: "100.HSI".into(),
            ..sample_alert(AlertRuleType::PriceAbove, 10000.0, true)
        };
        let now = dt_utc(2026, 11, 30, 3, 0, 0);
        let quotes = HashMap::from([(quote.storage_key(), quote)]);
        assert!(
            evaluate_alerts_multi_market(
                &[alert],
                &quotes,
                now,
                MarketHolidayFlags::default(),
                false
            )
            .is_empty()
        );
        assert_eq!(
            MarketSessionKind::from_instrument_parts("GLOBAL", "100.N225"),
            None
        );
        assert_eq!(
            MarketSessionKind::from_instrument_parts("GLOBAL", "100.FTSE"),
            None
        );
        assert_eq!(
            MarketSessionKind::from_instrument_parts("GLOBAL", "100.HSI"),
            Some(MarketSessionKind::Hk)
        );
        assert_eq!(format_price_for_market(1.813, "HK", "stock"), "HK$1.813");
        let decimals = alert_price_decimals(1.813, "HK", "stock");
        assert_eq!(
            AlertRuleType::PriceAbove.format_threshold_for_market(1.813, "HKD", decimals),
            "≥ HK$1.813"
        );
    }

    #[test]
    fn evaluates_first_hit_lunch_suppression_cooldown_once_per_day_and_zero_price_rules() {
        let mut quotes = HashMap::new();
        let hit_quote = sample_quote(22.08, Some(22.09), Some(22.07), 21.82);
        quotes.insert(hit_quote.storage_key(), hit_quote);

        let mut alert = sample_alert(AlertRuleType::PriceAbove, 22.00, false);
        let morning = dt_bj(2026, 11, 27, 10, 15, 0);

        let hits = evaluate_alerts(&[alert.clone()], &quotes, morning, true, false);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].trigger_price, 22.08);

        let lunch = dt_bj(2026, 11, 27, 12, 0, 0);
        assert!(evaluate_alerts(&[alert.clone()], &quotes, lunch, false, false).is_empty());
        assert_eq!(
            evaluate_alerts(&[alert.clone()], &quotes, lunch, false, true).len(),
            1
        );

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

        let mut once_alert = sample_alert(AlertRuleType::PriceAbove, 22.00, true);
        once_alert.last_triggered_at = Some(morning.timestamp());
        once_alert.last_triggered_date = Some("2026-11-27".into());
        let later_same_day = dt_bj(2026, 11, 27, 14, 0, 0);
        assert!(
            evaluate_alerts(&[once_alert.clone()], &quotes, later_same_day, true, false).is_empty()
        );

        let next_trading_day = dt_bj(2026, 11, 30, 9, 30, 0);
        assert!(
            evaluate_alerts(
                &[once_alert.clone()],
                &quotes,
                next_trading_day,
                true,
                false
            )
            .is_empty()
        );

        let mut fresh_monday = sample_quote(22.15, Some(22.16), Some(22.14), 22.08);
        fresh_monday.trading_date = Some("2026-11-30".into());
        let mut monday_quotes = HashMap::new();
        monday_quotes.insert(fresh_monday.storage_key(), fresh_monday);
        assert_eq!(
            evaluate_alerts(
                &[once_alert.clone()],
                &monday_quotes,
                next_trading_day,
                true,
                false
            )
            .len(),
            1
        );

        let mut ask_quotes = HashMap::new();
        let q_ask = sample_quote(0.0, Some(22.10), Some(22.05), 21.82);
        ask_quotes.insert(q_ask.storage_key(), q_ask);
        let ask_hits = evaluate_alerts(
            &[sample_alert(AlertRuleType::PriceAbove, 22.00, false)],
            &ask_quotes,
            morning,
            true,
            false,
        );
        assert_eq!(ask_hits.len(), 1);
        assert_eq!(ask_hits[0].trigger_price, 22.10);

        let mut zero_quotes = HashMap::new();
        let q_zero = sample_quote(0.0, Some(0.0), Some(0.0), 25.00);
        zero_quotes.insert(q_zero.storage_key(), q_zero);
        assert!(
            evaluate_alerts(
                &[sample_alert(AlertRuleType::PriceAbove, 22.00, false)],
                &zero_quotes,
                morning,
                true,
                false,
            )
            .is_empty()
        );

        let mut pct_quotes = HashMap::new();
        let q_down = sample_quote(20.50, Some(20.51), Some(20.49), 21.82);
        pct_quotes.insert(q_down.storage_key(), q_down);
        assert_eq!(
            evaluate_alerts(
                &[sample_alert(AlertRuleType::ChangePctDown, 5.0, false)],
                &pct_quotes,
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
                &pct_quotes,
                morning,
                true,
                false,
            )
            .is_empty()
        );
    }

    #[test]
    fn persists_alerts_soft_deletes_events_and_calendar_cache_across_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stock.sqlite3");

        {
            let mut conn = watchlist::open(&path).unwrap();
            let list = create_alert(
                &mut conn,
                CreateAlertInput {
                    instrument: SAMPLE.clone(),
                    name: SAMPLE.name.to_string(),
                    rule_type: AlertRuleType::PriceAbove,
                    threshold: 22.0,
                    cooldown_seconds: 300,
                    once_per_day: false,
                },
            )
            .unwrap();
            assert_eq!(list.len(), 1);
            assert!(list[0].enabled);

            let alert_id = list[0].id;
            let hit = AlertTriggerHit {
                alert: list[0].clone(),
                trigger_price: 22.15,
                change_percent: Some(1.5),
                quote_time: "2026-11-27 10:15:02".into(),
                source: "腾讯行情".into(),
                triggered_at: 1_764_209_702,
                triggered_date: "2026-11-27".into(),
                triggered_at_text: "10:15:02".into(),
            };
            let (ev, enabled_cnt) = record_trigger(&mut conn, &hit).unwrap().unwrap();
            assert_eq!(ev.alert_id, alert_id);
            assert_eq!(enabled_cnt, 1);

            let dup = record_trigger(&mut conn, &hit).unwrap();
            assert!(dup.is_none());

            let paused = toggle_alert(&mut conn, alert_id, false).unwrap();
            assert!(!paused[0].enabled);

            let later_hit = AlertTriggerHit {
                triggered_at: hit.triggered_at + 600,
                ..hit.clone()
            };
            assert!(record_trigger(&mut conn, &later_hit).unwrap().is_none());

            let after_ack = acknowledge_event(&mut conn, ev.id).unwrap();
            assert!(after_ack[0].acknowledged_at.is_some());

            set_allow_after_hours(&mut conn, true).unwrap();
            assert!(get_allow_after_hours(&conn).unwrap());

            let after_del = delete_alert(&mut conn, alert_id).unwrap();
            assert!(after_del.is_empty());
        }

        // Verify SQLite calendar cache persistence
        write_calendar_cache(&path, "US", "2026-11-26", false, 2_000_000_000).unwrap();
        write_calendar_cache(&path, "US", "2026-11-25", true, 2_000_000_000).unwrap();
        write_calendar_cache(&path, "HK", "2026-11-26", false, 2_000_000_000).unwrap();
        let conn = watchlist::open(&path).unwrap();
        assert_eq!(
            cached_market_holidays(&conn, MarketSessionKind::Us, 1_764_200_000).unwrap(),
            HashSet::from([NaiveDate::from_ymd_opt(2026, 11, 26).unwrap()]),
        );
        assert!(
            cached_market_holidays(&conn, MarketSessionKind::Us, 2_000_000_001)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            read_calendar_cache(&path, "US", "2026-11-26", 1_764_200_000),
            Some(false)
        );
        assert_eq!(
            read_calendar_cache(&path, "US", "2026-11-26", 2_000_000_001),
            None
        );

        let conn = watchlist::open(&path).unwrap();
        assert!(list_alerts(&conn).unwrap().is_empty());
        assert_eq!(list_recent_events(&conn, 10).unwrap().len(), 1);
        assert!(get_allow_after_hours(&conn).unwrap());
    }
}
