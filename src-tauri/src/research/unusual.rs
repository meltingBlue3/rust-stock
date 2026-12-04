use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use chrono::{Days, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use futures_util::{StreamExt, stream};
use rusqlite::{Connection, params, params_from_iter};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{Mutex, Notify, watch};

use crate::{
    alerts::{self, HolidayCache, MarketSessionKind},
    commands::AppState,
    instrument::Instrument,
    tdx_mac::Market,
    tdx_std::{self, TdxStdConfig, TdxStdError},
    watchlist::{self, with_database},
};

use super::{Feed, body, json, number, save_setting, setting, string, today};

const MARKETS: [Market; 3] = [Market::Sh, Market::Sz, Market::Bj];
const METHOD: u16 = 0x0563;
const PAGE_SIZE: u32 = 600;
const MAX_PAGES: usize = 20;

const TYPES: [(u32, &str, i8); 22] = [
    (8201, "火箭发射", 1),
    (8202, "快速反弹", 1),
    (8193, "大笔买入", 1),
    (4, "封涨停板", 1),
    (32, "打开跌停板", 0),
    (64, "有大买盘", 1),
    (8207, "竞价上涨", 1),
    (8209, "高开5日线", 1),
    (8211, "向上缺口", 1),
    (8213, "60日新高", 1),
    (8215, "60日大幅上涨", 1),
    (16, "打开涨停板", 0),
    (8204, "加速下跌", -1),
    (8203, "高台跳水", -1),
    (8194, "大笔卖出", -1),
    (8, "封跌停板", -1),
    (128, "有大卖盘", -1),
    (8208, "竞价下跌", -1),
    (8210, "低开5日线", -1),
    (8212, "向下缺口", -1),
    (8214, "60日新低", -1),
    (8216, "60日大幅下跌", -1),
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Event {
    date: String,
    time: String,
    market: String,
    code: String,
    name: String,
    type_name: String,
    type_code: u32,
    value: String,
    direction: i8,
    volume: Option<f64>,
    price: Option<f64>,
    change_percent: Option<f64>,
    amount: Option<f64>,
    industry: String,
    concepts: Vec<String>,
}

fn market_for(code: &str) -> Option<&'static str> {
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match &code[..3] {
        "600" | "601" | "603" | "605" | "688" | "689" => Some("SH"),
        "000" | "001" | "002" | "003" | "300" | "301" => Some("SZ"),
        _ if crate::instrument::is_bj_stock_code(code) => Some("BJ"),
        _ => None,
    }
}

fn event(
    date: &str,
    time: String,
    market: &str,
    code: String,
    type_code: u32,
    type_name: &str,
    direction: i8,
) -> Event {
    let instrument = Instrument::from_key(market, "stock", &code);
    let name = instrument
        .as_ref()
        .filter(|item| item.name != item.symbol)
        .map(|item| item.name.to_string())
        .unwrap_or_default();
    let industry = instrument
        .map(|item| item.industry.into_owned())
        .unwrap_or_default();
    Event {
        date: date.into(),
        time,
        market: market.into(),
        code,
        name,
        type_name: type_name.into(),
        type_code,
        value: String::new(),
        direction,
        volume: None,
        price: None,
        change_percent: None,
        amount: None,
        industry,
        concepts: Vec::new(),
    }
}

fn tdx_kind(kind: u8, data: &[u8]) -> Option<(&'static str, i8, String)> {
    let value = |offset| f32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
    let flag = data[0];
    let (a, b, c) = (value(1), value(5), value(9));
    let percent = || format!("{:.2}%", a * 100.0);
    let pair = || format!("{a:.2}/{b:.2}");
    Some(match kind {
        0x03 if flag == 0 => ("主力买入", 1, pair()),
        0x03 => ("主力卖出", -1, pair()),
        0x04 => ("加速拉升", 1, percent()),
        0x05 => ("加速下跌", -1, String::new()),
        0x06 => ("低位反弹", 1, percent()),
        0x07 => ("高位回落", -1, percent()),
        0x08 => ("撑杆跳高", 0, percent()),
        0x09 => ("平台跳水", -1, percent()),
        0x0a if a < 0.0 => ("单笔冲跌", 0, percent()),
        0x0a => ("单笔冲涨", 0, percent()),
        0x0b if b == 0.0 => ("区间放量平", 0, format!("{a:.1}倍")),
        0x0b => (
            if b < 0.0 {
                "区间放量跌"
            } else {
                "区间放量涨"
            },
            0,
            format!("{a:.1}倍{:.2}%", b * 100.0),
        ),
        0x0c => ("区间缩量", 0, String::new()),
        0x10 => ("大单托盘", 1, format!("{c:.2}/{b:.2}")),
        0x11 => ("大单压盘", -1, pair()),
        0x12 => ("大单锁盘", 0, String::new()),
        0x13 => ("竞价试买", 0, pair()),
        0x14 => {
            let (label, direction) = match (flag == 0, data[1]) {
                (true, 1) => ("逼近涨停", 1),
                (false, 1) => ("逼近跌停", -1),
                (true, 2) => ("封涨停板", 1),
                (false, 2) => ("封跌停板", -1),
                (true, 4) => ("封涨大减", 0),
                (false, 4) => ("封跌大减", 0),
                (true, 5) => ("打开涨停", 1),
                (false, 5) => ("打开跌停", 1),
                _ => return None,
            };
            (label, direction, format!("{:.2}/{:.2}", value(2), value(6)))
        }
        0x15 => {
            let (label, direction) = match flag {
                0 => ("尾盘??", 0),
                1 => ("尾盘对倒", 0),
                2 => ("尾盘拉升", 1),
                _ => ("尾盘打压", 0),
            };
            (label, direction, format!("{}/{b:.2}", percent()))
        }
        0x16 => (
            if a < 0.0 {
                "盘中弱势"
            } else {
                "盘中强势"
            },
            0,
            percent(),
        ),
        0x1d => ("急速拉升", 1, percent()),
        0x1e => ("急速下跌", -1, percent()),
        _ => return None,
    })
}

struct Page {
    count: u32,
    events: Vec<Event>,
    records: Arc<[u8]>,
}

fn tdx_frame(market: Market, start: u32) -> [u8; 22] {
    let mut frame = [0; 22];
    frame[0] = 0x0c;
    frame[1..5].copy_from_slice(&tdx_std::next_seq_id().to_le_bytes());
    frame[6..10].copy_from_slice(&[12, 0, 12, 0]);
    frame[10..12].copy_from_slice(&METHOD.to_le_bytes());
    frame[12..14].copy_from_slice(&market.code_u16().to_le_bytes());
    frame[14..18].copy_from_slice(&start.to_le_bytes());
    frame[18..22].copy_from_slice(&PAGE_SIZE.to_le_bytes());
    frame
}

fn tdx_page(payload: &[u8], market: Market, date: &str) -> Result<Page, TdxStdError> {
    let truncated = || TdxStdError::Truncated("主力监控异动页".into());
    let count = u16::from_le_bytes(payload.first_chunk().copied().ok_or_else(truncated)?);
    if u32::from(count) > PAGE_SIZE {
        return Err(TdxStdError::FrameTooLarge);
    }
    let records = payload
        .get(2..2 + usize::from(count) * 32)
        .ok_or_else(truncated)?;
    let events = records
        .as_chunks::<32>()
        .0
        .iter()
        .filter_map(|row| {
            let code = std::str::from_utf8(&row[2..8]).ok()?;
            let legacy_bj = ["43", "82", "83", "87", "88", "92"]
                .iter()
                .any(|prefix| code.starts_with(prefix));
            if u16::from_le_bytes([row[0], row[1]]) != market.code_u16()
                || market_for(code) != Some(market.suffix())
                || matches!(market, Market::Bj) && !legacy_bj
            {
                return None;
            }
            let minutes_seconds = u32::from(u16::from_le_bytes([row[30], row[31]]));
            let time = NaiveTime::from_hms_opt(
                u32::from(row[29]),
                minutes_seconds / 100,
                minutes_seconds % 100,
            )?;
            let (label, direction, value) = tdx_kind(row[9], &row[15..28])?;
            let mut event = event(
                date,
                time.to_string(),
                market.suffix(),
                code.into(),
                u32::from(row[9]),
                label,
                direction,
            );
            event.value = value;
            Some(event)
        })
        .collect();
    Ok(Page {
        count: u32::from(count),
        events,
        records: records.into(),
    })
}

async fn fetch_tdx(
    config: &TdxStdConfig,
    market: Market,
    date: &str,
    start: u32,
    anchor: Option<Anchor>,
    require_empty: bool,
) -> Result<(Page, String), TdxStdError> {
    tdx_std::run_std_on_candidates(config, |mut stream, _| {
        let anchor = anchor.clone();
        async move {
            tdx_std::handshake_hello1(&mut stream).await?;
            if let Some(anchor) = anchor {
                let payload =
                    tdx_std::exchange_frame(&mut stream, &tdx_frame(market, anchor.start), METHOD)
                        .await?;
                let previous = tdx_page(&payload, market, date)?;
                if !previous.records.starts_with(&anchor.records) {
                    return Err(TdxStdError::UnusualCursorMismatch { start });
                }
            }
            let payload =
                tdx_std::exchange_frame(&mut stream, &tdx_frame(market, start), METHOD).await?;
            let page = tdx_page(&payload, market, date)?;
            if require_empty && page.count != 0 {
                return Err(TdxStdError::UnusualCursorMismatch { start });
            }
            Ok(page)
        }
    })
    .await
}

#[derive(Clone)]
struct Anchor {
    start: u32,
    records: Arc<[u8]>,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Cursor {
    next: u32,
    ready: bool,
    error: Option<String>,
    #[serde(skip)]
    host: Option<String>,
    #[serde(skip)]
    anchor: Option<Anchor>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    enabled: bool,
    trading: bool,
    date: String,
    markets: [Cursor; 3],
}

pub(crate) struct Collector {
    status: Mutex<Status>,
    generation: Mutex<u64>,
    wake: Notify,
    path: PathBuf,
    config: TdxStdConfig,
    calendar: HolidayCache,
    eastmoney_snapshot: Mutex<Option<EastmoneySnapshot>>,
    metadata: Mutex<Option<(Instant, Arc<Metadata>)>>,
}

impl Collector {
    pub(crate) async fn stock_metadata(
        &self,
        client: &reqwest::Client,
    ) -> (Option<Arc<Metadata>>, Option<anyhow::Error>) {
        let mut cache = self.metadata.lock().await;
        let mut error = None;
        if cache
            .as_ref()
            .is_none_or(|(loaded, _)| loaded.elapsed() >= Duration::from_hours(6))
        {
            match eastmoney_metadata(client).await {
                Ok(data) => *cache = Some((Instant::now(), Arc::new(data))),
                Err(reason) => error = Some(reason),
            }
        }
        (cache.as_ref().map(|(_, data)| Arc::clone(data)), error)
    }
}

impl Collector {
    pub(crate) fn new(path: PathBuf, config: TdxStdConfig) -> Self {
        let enabled = crate::watchlist::open(&path)
            .ok()
            .and_then(|conn| setting(&conn, "tdx_unusual").ok().flatten())
            .as_deref()
            == Some("on");
        Self {
            status: Mutex::new(Status {
                enabled,
                trading: false,
                date: String::new(),
                markets: Default::default(),
            }),
            generation: Mutex::new(0),
            wake: Notify::new(),
            path,
            config,
            calendar: HolidayCache::new(),
            eastmoney_snapshot: Mutex::new(None),
            metadata: Mutex::new(None),
        }
    }

    pub(crate) fn spawn(
        self: Arc<Self>,
        app: AppHandle,
        client: reqwest::Client,
        mut shutdown: watch::Receiver<bool>,
    ) {
        tauri::async_runtime::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(30));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {},
                    _ = self.wake.notified() => {},
                    _ = shutdown.changed() => break,
                }
                tokio::select! {
                    _ = self.poll(&app, &client) => {},
                    _ = shutdown.changed() => break,
                }
            }
        });
    }

    async fn poll(&self, app: &AppHandle, client: &reqwest::Client) {
        let generation = *self.generation.lock().await;
        if !self.status.lock().await.enabled {
            return;
        }
        let now = alerts::beijing_now();
        let date = now.date_naive().to_string();
        let trading = alerts::is_a_share_trading_time(now, false)
            && !self
                .calendar
                .is_market_holiday(
                    client,
                    Some(&self.path),
                    MarketSessionKind::Cn,
                    now.with_timezone(&Utc),
                )
                .await;
        let (initial, status) = {
            let token = self.generation.lock().await;
            if *token != generation {
                return;
            }
            let mut state = self.status.lock().await;
            if state.date != date {
                state.date.clone_from(&date);
                state.markets = Default::default();
            }
            let changed = state.trading != trading
                || state
                    .markets
                    .iter()
                    .all(|cursor| cursor.next == 0 && !cursor.ready && cursor.error.is_none());
            state.trading = trading;
            (state.markets.clone(), changed.then(|| state.clone()))
        };
        if let Some(status) = status {
            let _ = app.emit("tdx-unusual-status", status);
        }
        if !trading {
            return;
        }
        let [sh, sz, bj] = initial.clone();
        let (sh, sz, bj) = tokio::join!(
            self.collect(MARKETS[0], &date, sh),
            self.collect(MARKETS[1], &date, sz),
            self.collect(MARKETS[2], &date, bj),
        );
        let token = self.generation.lock().await;
        if *token != generation {
            return;
        }
        let mut fresh = Vec::new();
        let mut updated = initial;
        for (slot, (mut cursor, rows)) in updated.iter_mut().zip([sh, sz, bj]) {
            if !rows.is_empty() {
                match with_database(self.path.clone(), move |conn| {
                    store(conn, Source::Tdx, rows)
                })
                .await
                {
                    Ok(rows) => fresh.extend(rows),
                    Err(error) => {
                        cursor = slot.clone();
                        cursor.error = Some(error);
                    }
                }
            }
            *slot = cursor;
        }
        let mut state = self.status.lock().await;
        state.markets = updated;
        let _ = app.emit("tdx-unusual-status", state.clone());
        if !fresh.is_empty() {
            fresh.sort_unstable_by(|a, b| b.time.cmp(&a.time));
            let _ = app.emit("tdx-unusual-events", fresh);
        }
    }

    async fn collect(&self, market: Market, date: &str, cursor: Cursor) -> (Cursor, Vec<Event>) {
        collect_pages(cursor, |cursor| async move {
            fetch_cursor(&self.config, market, date, cursor)
                .await
                .map_err(|error| error.to_string())
        })
        .await
    }
}

async fn fetch_cursor(
    config: &TdxStdConfig,
    market: Market,
    date: &str,
    cursor: Cursor,
) -> Result<(Page, String), TdxStdError> {
    let Some(host) = cursor.host else {
        return fetch_tdx(config, market, date, cursor.next, None, false).await;
    };
    let mut primary = config.clone();
    primary.hosts = vec![host.clone()];
    let check_on_reconnect = cursor.error.as_ref().and(cursor.anchor.clone());
    match fetch_tdx(
        &primary,
        market,
        date,
        cursor.next,
        check_on_reconnect,
        false,
    )
    .await
    {
        Ok(result) => Ok(result),
        Err(error) => {
            let mut alternatives = config.clone();
            alternatives.hosts.retain(|candidate| candidate != &host);
            if alternatives.hosts.is_empty() {
                return Err(error);
            }
            // An already-ready cursor at zero has no record to compare. A replacement
            // host must also be empty before it can take over without replaying old rows.
            let require_empty = cursor.ready && cursor.anchor.is_none();
            fetch_tdx(
                &alternatives,
                market,
                date,
                cursor.next,
                cursor.anchor,
                require_empty,
            )
            .await
        }
    }
}

async fn collect_pages<F, Fut>(mut cursor: Cursor, mut fetch: F) -> (Cursor, Vec<Event>)
where
    F: FnMut(Cursor) -> Fut,
    Fut: Future<Output = Result<(Page, String), String>>,
{
    let mut rows = Vec::new();
    for _ in 0..MAX_PAGES {
        match fetch(cursor.clone()).await {
            Ok((page, host)) => {
                cursor.host = Some(host);
                cursor.error = None;
                if page.count != 0 {
                    cursor.anchor = Some(Anchor {
                        start: cursor.next,
                        records: page.records,
                    });
                }
                cursor.next += page.count;
                if cursor.ready {
                    rows.extend(page.events);
                }
                if page.count < PAGE_SIZE {
                    cursor.ready = true;
                    return (cursor, rows);
                }
            }
            Err(error) => {
                cursor.error = Some(error);
                return (cursor, rows);
            }
        }
    }
    cursor.error = Some("达到本轮分页上限，下轮继续读取".into());
    (cursor, rows)
}

#[tauri::command]
pub(crate) async fn research_tdx_status(
    collector: State<'_, Arc<Collector>>,
) -> Result<Status, String> {
    Ok(collector.status.lock().await.clone())
}

#[tauri::command]
pub(crate) async fn research_tdx_enable(
    enabled: bool,
    collector: State<'_, Arc<Collector>>,
) -> Result<Status, String> {
    let mut generation = collector.generation.lock().await;
    let mut status = collector.status.lock().await;
    if status.enabled != enabled {
        with_database(collector.path.clone(), move |conn| {
            save_setting(conn, "tdx_unusual", if enabled { "on" } else { "off" })
        })
        .await?;
        *generation += 1;
        status.enabled = enabled;
        status.trading = false;
        status.markets = Default::default();
        collector.wake.notify_one();
    }
    Ok(status.clone())
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    Eastmoney,
    Tdx,
}

impl Source {
    fn key(self) -> &'static str {
        match self {
            Self::Eastmoney => "eastmoney",
            Self::Tdx => "tdx",
        }
    }

    fn event_key(self, row: &Event) -> String {
        if matches!(self, Self::Tdx) {
            return String::new();
        }
        let format = |value: Option<f64>| value.filter(|value| *value != 0.0).unwrap_or(0.0);
        format!(
            "{}:{}:{}:{}",
            format(row.price),
            format(row.change_percent),
            format(row.amount),
            format(row.volume)
        )
    }
}

fn store(conn: &mut Connection, source: Source, rows: Vec<Event>) -> Result<Vec<Event>> {
    let tx = conn.transaction()?;
    let mut inserted = Vec::new();
    {
        let mut insert = tx.prepare("INSERT INTO research_unusual VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17) ON CONFLICT DO NOTHING")?;
        let mut update = tx.prepare("UPDATE research_unusual SET industry=?1, concepts=?2 WHERE source='eastmoney' AND trade_date=?3 AND trade_time=?4 AND market=?5 AND code=?6 AND type_name=?7 AND event_key=?8 AND concepts='[]'")?;
        for row in rows {
            let key = source.event_key(&row);
            let concepts = serde_json::to_string(&row.concepts)?;
            if insert.execute(params![
                source.key(),
                row.date,
                row.time,
                row.market,
                row.code,
                row.type_name,
                row.type_code,
                row.name,
                row.value,
                row.direction,
                row.volume,
                row.price,
                row.change_percent,
                row.amount,
                row.industry,
                concepts,
                key,
            ])? > 0
            {
                inserted.push(row);
            } else if matches!(source, Source::Eastmoney) && !row.concepts.is_empty() {
                update.execute(params![
                    row.industry,
                    concepts,
                    row.date,
                    row.time,
                    row.market,
                    row.code,
                    row.type_name,
                    key
                ])?;
            }
        }
    }
    tx.commit()?;
    Ok(inserted)
}

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Event> {
    let concepts: String = row.get(14)?;
    Ok(Event {
        date: row.get(0)?,
        time: row.get(1)?,
        market: row.get(2)?,
        code: row.get(3)?,
        type_name: row.get(4)?,
        type_code: row.get(5)?,
        name: row.get(6)?,
        value: row.get(7)?,
        direction: row.get(8)?,
        volume: row.get(9)?,
        price: row.get(10)?,
        change_percent: row.get(11)?,
        amount: row.get(12)?,
        industry: row.get(13)?,
        concepts: serde_json::from_str(&concepts).unwrap_or_default(),
    })
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Filter {
    date: String,
    start: String,
    end: String,
    from: String,
    through: String,
    market: String,
    query: String,
    industry: String,
    concept: String,
    types: Option<Vec<u32>>,
    labels: Vec<String>,
    watch_only: bool,
    min_volume: Option<f64>,
    min_amount: Option<f64>,
    min_change: Option<f64>,
    max_change: Option<f64>,
}

#[derive(Serialize)]
pub(crate) struct EventPage {
    rows: Vec<Event>,
    total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

fn history_bound(input: &str, last_second: bool) -> Result<Option<NaiveDateTime>> {
    if input.is_empty() {
        return Ok(None);
    }
    let normalized = if input.len() == 16 {
        format!("{input}:{}", if last_second { "59" } else { "00" })
    } else {
        input.to_owned()
    };
    Ok(Some(
        NaiveDateTime::parse_from_str(&normalized, "%Y-%m-%dT%H:%M:%S")
            .context("异动时间范围应为有效的北京时间")?,
    ))
}

fn history(conn: &Connection, source: Source, filter: Filter, page: u32) -> Result<EventPage> {
    let mut conditions = vec!["source = ?".to_owned()];
    let mut args = vec![source.key().to_owned()];
    let (from, through) = (
        history_bound(&filter.from, false)?,
        history_bound(&filter.through, true)?,
    );
    if from
        .zip(through)
        .is_some_and(|(from, through)| from > through)
    {
        bail!("异动开始时间不能晚于结束时间");
    }
    for (sql, bound) in [
        ("(trade_date, trade_time) >= (?, ?)", from),
        ("(trade_date, trade_time) <= (?, ?)", through),
    ] {
        if let Some(bound) = bound {
            conditions.push(sql.into());
            args.push(bound.date().to_string());
            args.push(bound.time().format("%H:%M:%S").to_string());
        }
    }
    for (sql, value) in [
        ("trade_date = ?", filter.date),
        ("trade_time >= ?", filter.start),
        ("trade_time <= ?", filter.end),
        ("market = ?", filter.market),
        ("(instr(code, ?) > 0 OR instr(name, ?) > 0)", filter.query),
        ("instr(industry, ?) > 0", filter.industry),
        (
            "EXISTS (SELECT 1 FROM json_each(concepts) WHERE instr(value, ?) > 0)",
            filter.concept,
        ),
    ] {
        if !value.is_empty() {
            conditions.push(sql.into());
            if sql.contains(" OR ") {
                args.push(value.clone());
            }
            args.push(value);
        }
    }
    if filter
        .min_change
        .zip(filter.max_change)
        .is_some_and(|(min, max)| min > max)
    {
        bail!("最小涨跌幅不能大于最大涨跌幅");
    }
    for (sql, value) in [
        ("volume >= CAST(? AS REAL)", filter.min_volume),
        ("amount >= CAST(? AS REAL)", filter.min_amount),
        ("change_percent >= CAST(? AS REAL)", filter.min_change),
        ("change_percent <= CAST(? AS REAL)", filter.max_change),
    ] {
        if let Some(value) = value {
            conditions.push(sql.into());
            args.push(value.to_string());
        }
    }
    if let Some(types) = filter.types {
        if types.is_empty() {
            return Ok(EventPage {
                rows: vec![],
                total: 0,
                warning: None,
            });
        }
        conditions.push("type_code IN (SELECT value FROM json_each(?))".into());
        args.push(serde_json::to_string(&types)?);
    }
    if !filter.labels.is_empty() {
        conditions.push("type_name IN (SELECT value FROM json_each(?))".into());
        args.push(serde_json::to_string(&filter.labels)?);
    }
    if filter.watch_only {
        conditions.push("EXISTS (SELECT 1 FROM watchlist w WHERE w.kind='stock' AND w.removed_at IS NULL AND w.market=research_unusual.market AND w.symbol=research_unusual.code)".into());
    }
    let where_clause = conditions.join(" AND ");
    let total = conn.query_row(
        &format!("SELECT count(*) FROM research_unusual WHERE {where_clause}"),
        params_from_iter(&args),
        |row| row.get::<_, u32>(0),
    )?;
    let mut statement = conn.prepare(&format!("SELECT trade_date,trade_time,market,code,type_name,type_code,name,value,direction,volume,price,change_percent,amount,industry,concepts FROM research_unusual WHERE {where_clause} ORDER BY trade_date DESC,trade_time DESC,market,code,type_name LIMIT 50 OFFSET {}", u64::from(page) * 50))?;
    Ok(EventPage {
        rows: statement
            .query_map(params_from_iter(&args), read_row)?
            .collect::<rusqlite::Result<_>>()?,
        total: total as usize,
        warning: None,
    })
}

#[tauri::command]
pub(crate) async fn research_unusual_history(
    source: Source,
    filter: Filter,
    page: u32,
    state: State<'_, AppState>,
) -> Result<EventPage, String> {
    with_database(state.database_path.clone(), move |conn| {
        history(conn, source, filter, page)
    })
    .await
}

fn eastmoney_page(value: &serde_json::Value, date: &str) -> Result<(usize, Vec<Event>)> {
    let data = &value["data"];
    if data.is_null() && number(&value["rc"]) == Some(0.0) {
        return Ok((0, vec![]));
    }
    let total = data["tc"].as_u64().context("东方财富异动缺少总数")? as usize;
    if total == 0 {
        return Ok((0, vec![]));
    }
    let rows = data["allstock"]
        .as_array()
        .context("东方财富异动缺少明细")?;
    let events = rows
        .iter()
        .filter_map(|row| {
            let code = string(&row["c"]);
            let market = market_for(&code)?;
            let kind = row["t"].as_u64()? as u32;
            let (_, label, direction) = TYPES.iter().find(|(id, _, _)| *id == kind)?;
            let time = row["tm"].as_u64()? as u32;
            let time = NaiveTime::from_hms_opt(time / 10_000, time / 100 % 100, time % 100)?;
            let mut item = event(
                date,
                time.to_string(),
                market,
                code,
                kind,
                label,
                *direction,
            );
            let name = string(&row["n"]);
            if !name.is_empty() {
                item.name = name;
            }
            let raw = string(&row["i"]);
            let fields: Vec<_> = raw.split(',').collect();
            let field = |i: usize| fields.get(i)?.parse::<f64>().ok().filter(|v| v.is_finite());
            let percent = |i| field(i).map(|v| v * 100.0);
            match kind {
                8201..=8204 | 8207..=8212 | 8215 | 8216 => {
                    item.change_percent = percent(0);
                    item.price = field(1);
                }
                4 | 8 => {
                    item.price = field(0);
                    item.volume = field(1).map(|shares| shares / 100.0);
                    item.change_percent = percent(3);
                }
                16 | 32 => {
                    item.price = field(0);
                    item.change_percent = percent(1);
                }
                8213 | 8214 => {
                    item.price = field(0);
                    item.change_percent = percent(2);
                }
                _ => {
                    item.volume = field(0).map(|shares| shares / 100.0);
                    item.price = field(1);
                    item.change_percent = percent(2);
                    item.amount = field(3);
                }
            }
            item.value = raw;
            Some(item)
        })
        .collect();
    Ok((total, events))
}

#[tauri::command]
pub(crate) async fn research_eastmoney_unusual(
    types: Vec<u32>,
    page: u32,
    save: bool,
    market: String,
    watch_only: bool,
    state: State<'_, Arc<Collector>>,
    client: State<'_, reqwest::Client>,
) -> Result<Feed<EventPage>, String> {
    eastmoney(
        &client,
        &state,
        EastmoneyRequest {
            types,
            page,
            save,
            market,
            watch_only,
        },
    )
    .await
    .map_err(|error| format!("{error:#}"))
}

struct EastmoneyRequest {
    types: Vec<u32>,
    page: u32,
    save: bool,
    market: String,
    watch_only: bool,
}

struct EastmoneySnapshot {
    types: String,
    date: String,
    fetched: Instant,
    rows: Vec<Event>,
}

pub(crate) type Metadata = HashMap<String, (String, Vec<String>)>;

async fn eastmoney_metadata(client: &reqwest::Client) -> Result<Metadata> {
    const SIZE: usize = 500;
    let fetch = |page: usize| async move {
        let value = json(
            &body(
                client
                    .get("https://data.eastmoney.com/dataapi/xuangu/list")
                    .header("Referer", "https://data.eastmoney.com/xuangu/")
                    .query(&[
                        ("st", "SECURITY_CODE"),
                        ("sr", "1"),
                        ("ps", "500"),
                        ("p", &page.to_string()),
                        ("sty", "SECURITY_CODE,CONCEPT,INDUSTRY"),
                        ("source", "SELECT_SECURITIES"),
                        ("client", "WEB"),
                        ("hyversion", "v2"),
                    ]),
            )
            .await?,
        )?;
        let data = &value["result"];
        let count = data["count"].as_u64().context("东方财富选股数据缺少总数")? as usize;
        let rows = data["data"]
            .as_array()
            .context("东方财富选股数据缺少明细")?;
        let items = rows
            .iter()
            .filter_map(|row| {
                let code = row["SECURITY_CODE"].as_str()?;
                market_for(code)?;
                let industry = string(&row["INDUSTRY"]);
                let concepts = row["CONCEPT"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(string)
                    .filter(|item| !item.is_empty())
                    .collect();
                Some((code.to_owned(), (industry, concepts)))
            })
            .collect::<Metadata>();
        Ok::<_, anyhow::Error>((count, items))
    };
    let (count, mut data) = fetch(1).await?;
    let pages = count.div_ceil(SIZE);
    if pages > 40 {
        bail!("东方财富选股页数超过上限");
    }
    let mut jobs = stream::iter((2..=pages).map(fetch)).buffer_unordered(5);
    while let Some(result) = jobs.next().await {
        data.extend(result?.1);
    }
    Ok(data)
}

fn enrich(row: &mut Event, data: &Metadata) {
    if let Some((industry, concepts)) = data.get(&row.code) {
        if !industry.is_empty() {
            row.industry.clone_from(industry);
        }
        row.concepts.clone_from(concepts);
    }
}

async fn confirmed_eastmoney_date<F, Fut>(
    mut candidate: NaiveDate,
    mut holiday: F,
) -> Option<NaiveDate>
where
    F: FnMut(NaiveDate) -> Fut,
    Fut: Future<Output = Option<bool>>,
{
    for _ in 0..10 {
        match holiday(candidate).await {
            Some(false) => return Some(candidate),
            Some(true) => candidate = candidate.pred_opt()?,
            None => return None,
        }
    }
    None
}

async fn eastmoney(
    client: &reqwest::Client,
    state: &Collector,
    request: EastmoneyRequest,
) -> Result<Feed<EventPage>> {
    let EastmoneyRequest {
        types,
        page,
        save,
        market,
        watch_only,
    } = request;
    let path = &state.path;
    let types = TYPES
        .iter()
        .filter(|(kind, _, _)| types.contains(kind))
        .map(|(kind, _, _)| kind.to_string())
        .collect::<Vec<_>>()
        .join(",");
    if types.is_empty() {
        return Ok(Feed::new(EventPage {
            rows: vec![],
            total: 0,
            warning: None,
        }));
    }
    let now = alerts::beijing_now();
    let date = now.date_naive();
    let mut trade_date = date;
    if now.time() < NaiveTime::from_hms_opt(9, 15, 0).unwrap() {
        trade_date = trade_date - Days::new(1);
    }
    // The endpoint has no date argument. Only attribute rows to a confirmed exchange session.
    let confirmed_date = confirmed_eastmoney_date(trade_date, |day| async move {
        if save {
            state.calendar.confirm_cn_holiday(client, path, day).await
        } else {
            state
                .calendar
                .market_holiday(client, Some(path), MarketSessionKind::Cn, day, true)
                .await
        }
    })
    .await;
    if save && confirmed_date.is_none() {
        bail!("东方财富异动交易日未确认，未存入历史。");
    }
    let date_warning = confirmed_date
        .is_none()
        .then(|| "交易日未确认，当前异动仅供查看。".to_owned());
    let date = confirmed_date
        .map(|day| day.to_string())
        .unwrap_or_default();
    let fetch = |index: u32, size: u32| {
        let request = client
            .get("https://push2ex.eastmoney.com/getAllStockChanges")
            .header("Referer", "https://quote.eastmoney.com/")
            .query(&[
                ("type", types.clone()),
                ("ut", "7eea3edcaed734bea9cbfc24409ed989".into()),
                ("pageindex", index.to_string()),
                ("pagesize", size.to_string()),
                ("dpt", "wzchanges".into()),
                ("_", Utc::now().timestamp_millis().to_string()),
            ]);
        let date = date.clone();
        async move { eastmoney_page(&json(&body(request).await?)?, &date) }
    };
    if !save && !watch_only && market.is_empty() {
        let (total, mut rows) = fetch(page, 100).await?;
        if let Some((_, metadata)) = state.metadata.lock().await.as_ref() {
            for row in &mut rows {
                enrich(row, metadata);
            }
        }
        return Ok(Feed::new(EventPage {
            rows,
            total,
            warning: date_warning,
        }));
    }
    let watched = if watch_only {
        let items = with_database(path.clone(), |conn| watchlist::list(conn))
            .await
            .map_err(anyhow::Error::msg)?;
        let keys: HashSet<_> = items
            .into_iter()
            .filter(|item| item.kind == "stock")
            .map(|item| (item.market, item.symbol))
            .collect();
        if keys.is_empty() {
            return Ok(Feed::new(EventPage {
                rows: vec![],
                total: 0,
                warning: date_warning,
            }));
        }
        Some(keys)
    } else {
        None
    };
    let mut snapshot = state.eastmoney_snapshot.lock().await;
    if save
        || !snapshot.as_ref().is_some_and(|snap| {
            snap.types == types
                && snap.date == date
                && snap.fetched.elapsed() < Duration::from_secs(9)
        })
    {
        const SIZE: u32 = 1000;
        let (total, mut rows) = fetch(0, SIZE).await?;
        let pages = total.div_ceil(SIZE as usize);
        if pages > 128 {
            bail!("东方财富异动页数超过上限");
        }
        {
            let mut jobs =
                stream::iter((1..pages).map(|index| fetch(index as u32, SIZE))).buffered(6);
            while let Some(result) = jobs.next().await {
                rows.extend(result?.1);
            }
        }
        let mut seen = HashSet::new();
        rows.retain(|row| {
            seen.insert((
                row.time.clone(),
                row.market.clone(),
                row.code.clone(),
                row.type_code,
                Source::Eastmoney.event_key(row),
            ))
        });
        *snapshot = Some(EastmoneySnapshot {
            types,
            date,
            fetched: Instant::now(),
            rows,
        });
    }
    let rows = &snapshot.as_ref().expect("snapshot loaded").rows;
    if !save {
        let filtered = || {
            rows.iter().filter(|row| {
                (market.is_empty() || row.market == market)
                    && watched
                        .as_ref()
                        .is_none_or(|items| items.contains(&(row.market.clone(), row.code.clone())))
            })
        };
        let total = filtered().count();
        let mut rows: Vec<_> = filtered()
            .skip(page as usize * 100)
            .take(100)
            .cloned()
            .collect();
        drop(snapshot);
        if let Some((_, metadata)) = state.metadata.lock().await.as_ref() {
            for row in &mut rows {
                enrich(row, metadata);
            }
        }
        return Ok(Feed::new(EventPage {
            rows,
            total,
            warning: date_warning,
        }));
    }
    let mut rows = rows.clone();
    drop(snapshot);
    let mut warning = None;
    if !rows.is_empty() {
        let (metadata, error) = state.stock_metadata(client).await;
        if let Some(error) = error {
            warning = Some(format!(
                "行业与概念数据更新失败，仍已保存异动明细。{error:#}"
            ));
        }
        if let Some(data) = metadata.as_ref() {
            for row in &mut rows {
                enrich(row, data);
            }
        }
    }
    let inserted = with_database(path.to_owned(), move |conn| {
        store(conn, Source::Eastmoney, rows)
    })
    .await
    .map_err(anyhow::Error::msg)?;
    Ok(Feed::new(EventPage {
        total: inserted.len(),
        rows: vec![],
        warning,
    }))
}

#[derive(Serialize)]
pub(crate) struct StatsRow {
    key: String,
    label: String,
    date: String,
    direction: i8,
    count: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Stats {
    date: String,
    rows: Vec<StatsRow>,
    types: Vec<String>,
    first_stocks: Vec<String>,
    type_leaders: HashMap<String, (String, String)>,
}

#[tauri::command]
pub(crate) async fn research_unusual_stats(
    source: Source,
    days: u32,
    state: State<'_, AppState>,
) -> Result<Stats, String> {
    let date = today();
    let start = date - Days::new(u64::from(days.clamp(1, 30) - 1));
    with_database(state.database_path.clone(), move |conn| {
        stats_for(conn, source, start, date)
    })
    .await
}

fn stats_for(
    conn: &Connection,
    source: Source,
    start: chrono::NaiveDate,
    date: chrono::NaiveDate,
) -> Result<Stats> {
    let mut groups = Vec::new();
    for (key, label, group_date, join, min_date) in [
        ("'日'", "trade_date", "trade_date", "", start),
        ("'类型'", "type_name", "trade_date", "", start),
        (
            "market || ':' || code",
            "MAX(name)",
            "trade_date",
            "",
            start,
        ),
        ("'行业'", "industry", "trade_date", "", start),
        (
            "'概念'",
            "json_each.value",
            "trade_date",
            ", json_each(concepts)",
            start,
        ),
        (
            "'分时'",
            "substr(trade_time, 1, 2) || CASE WHEN substr(trade_time, 4, 2) < '30' THEN ':00' ELSE ':30' END",
            "trade_date",
            "",
            date,
        ),
    ] {
        let sql = format!(
            "SELECT {key}, {label}, {group_date}, direction, count(*) FROM research_unusual{join} WHERE source = ?1 AND trade_date BETWEEN ?2 AND ?3 GROUP BY 1, {}, 3, 4 ORDER BY 3, 1",
            if label == "MAX(name)" { "1" } else { "2" }
        );
        let mut statement = conn.prepare(&sql)?;
        let rows = statement.query_map(
            params![source.key(), min_date.to_string(), date.to_string()],
            |row| {
                Ok(StatsRow {
                    key: row.get(0)?,
                    label: row.get(1)?,
                    date: row.get(2)?,
                    direction: row.get(3)?,
                    count: row.get(4)?,
                })
            },
        )?;
        for row in rows {
            let row = row?;
            if !row.label.is_empty() || row.key.contains(':') {
                groups.push(row);
            }
        }
    }
    let mut statement = conn.prepare(
        "SELECT DISTINCT type_name FROM research_unusual WHERE source=?1 ORDER BY type_name",
    )?;
    let types = statement
        .query_map([source.key()], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let (first_stocks, type_leaders) = if matches!(source, Source::Tdx) {
        let mut first = conn.prepare(
            "SELECT DISTINCT n.market || ':' || n.code FROM research_unusual n
             WHERE n.source='tdx' AND n.trade_date=?1 AND NOT EXISTS (
               SELECT 1 FROM research_unusual p WHERE p.source=n.source AND p.market=n.market
                 AND p.code=n.code AND p.trade_date<n.trade_date)",
        )?;
        let first_stocks = first
            .query_map([date.to_string()], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut leaders = conn.prepare(
            "SELECT type_name, stock, name FROM (
               SELECT type_name, market || ':' || code AS stock, max(name) AS name,
                 row_number() OVER (PARTITION BY type_name ORDER BY count(*) DESC, market, code) AS rank
               FROM research_unusual WHERE source='tdx' AND trade_date BETWEEN ?1 AND ?2
               GROUP BY type_name, market, code
             ) WHERE rank=1"
        )?;
        let type_leaders = leaders
            .query_map(params![start.to_string(), date.to_string()], |row| {
                Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
            })?
            .collect::<rusqlite::Result<_>>()?;
        (first_stocks, type_leaders)
    } else {
        (Vec::new(), HashMap::new())
    };
    Ok(Stats {
        date: date.to_string(),
        rows: groups,
        types,
        first_stocks,
        type_leaders,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_tdx_wire_fields_and_counts_unrecognized_or_wrong_market_rows() {
        let frame = tdx_frame(Market::Bj, 600);
        assert_eq!(
            &frame[5..],
            &[
                0, 12, 0, 12, 0, 0x63, 0x05, 2, 0, 0x58, 2, 0, 0, 0x58, 2, 0, 0
            ]
        );
        let mut payload = [0u8; 66];
        payload[0] = 2;
        let item = &mut payload[2..34];
        item[0] = 2;
        item[2..8].copy_from_slice(b"920098");
        item[9] = 0x04;
        item[16..20].copy_from_slice(&0.0225_f32.to_le_bytes());
        item[29] = 9;
        item[30..32].copy_from_slice(&3001u16.to_le_bytes());
        let page = tdx_page(&payload, Market::Bj, "2026-11-27").unwrap();
        assert_eq!(page.count, 2);
        assert_eq!(page.events.len(), 1);
        assert_eq!(
            (
                page.events[0].time.as_str(),
                page.events[0].type_name.as_str(),
                page.events[0].value.as_str()
            ),
            ("09:30:01", "加速拉升", "2.25%")
        );
        assert!(tdx_page(&payload[..65], Market::Bj, "2026-11-27").is_err());
    }

    #[tokio::test]
    async fn independent_baselines_and_incremental_pages_resume_without_backfill() {
        use std::future::ready;
        let row = event(
            "2026-11-27",
            "09:31:00".into(),
            "SH",
            "600519".into(),
            4,
            "加速拉升",
            1,
        );
        let (sh, initial) = collect_pages(Cursor::default(), |cursor| {
            if cursor.next == 0 {
                ready(Ok((
                    Page {
                        count: 600,
                        events: vec![row.clone()],
                        records: Arc::new([]),
                    },
                    "sh-host".into(),
                )))
            } else {
                assert_eq!(cursor.next, 600);
                assert_eq!(cursor.host.as_deref(), Some("sh-host"));
                ready(Err("offline".into()))
            }
        })
        .await;
        let (sz, _) = collect_pages(Cursor::default(), |cursor| {
            assert_eq!(cursor.next, 0);
            ready(Ok((
                Page {
                    count: 0,
                    events: vec![],
                    records: Arc::new([]),
                },
                "sz-host".into(),
            )))
        })
        .await;
        assert!(initial.is_empty() && sh.error.is_some() && !sh.ready && sz.ready);

        let (sh, baseline) = collect_pages(sh, |cursor| {
            assert_eq!(cursor.next, 600);
            ready(Ok((
                Page {
                    count: 2,
                    events: vec![row.clone()],
                    records: Arc::new([]),
                },
                "sh-host".into(),
            )))
        })
        .await;
        assert!(baseline.is_empty() && sh.ready && sh.error.is_none());
        let (sh, fresh) = collect_pages(sh, |cursor| match cursor.next {
            602 => ready(Ok((
                Page {
                    count: 600,
                    events: vec![row.clone()],
                    records: Arc::new([]),
                },
                "sh-host".into(),
            ))),
            1202 => ready(Err("offline".into())),
            offset => panic!("unexpected offset {offset}"),
        })
        .await;
        assert_eq!(fresh.len(), 1);
        assert!(sh.ready && sh.error.is_some());
        let (sh, clean) = collect_pages(sh, |cursor| {
            assert_eq!(cursor.next, 1202);
            ready(Ok((
                Page {
                    count: 0,
                    events: vec![],
                    records: Arc::new([]),
                },
                "sh-host".into(),
            )))
        })
        .await;
        assert_eq!(sh.next, 1202);
        assert!(sh.ready && sh.error.is_none() && clean.is_empty());
    }

    #[tokio::test]
    async fn resumes_on_a_standby_only_when_the_previous_page_matches() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::{TcpListener, TcpStream},
        };

        async fn reply(stream: &mut TcpStream, method: u16, body: &[u8]) {
            let mut header = [0; 16];
            header[10..12].copy_from_slice(&method.to_le_bytes());
            header[12..14].copy_from_slice(&(body.len() as u16).to_le_bytes());
            header[14..16].copy_from_slice(&(body.len() as u16).to_le_bytes());
            stream.write_all(&header).await.unwrap();
            stream.write_all(body).await.unwrap();
        }

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let primary = closed.local_addr().unwrap().to_string();
        drop(closed);
        for matches in [true, false] {
            let standby = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let host = standby.local_addr().unwrap().to_string();
            let mut record = [0; 32];
            record[0..2].copy_from_slice(&Market::Sh.code_u16().to_le_bytes());
            record[2..8].copy_from_slice(b"600519");
            record[9] = 4;
            record[29] = 9;
            record[30..32].copy_from_slice(&3100u16.to_le_bytes());
            let server = tokio::spawn(async move {
                let (mut stream, _) = standby.accept().await.unwrap();
                stream.read_exact(&mut [0; 13]).await.unwrap();
                reply(&mut stream, 0x000d, &[0; 200]).await;
                let mut request = [0; 22];
                stream.read_exact(&mut request).await.unwrap();
                assert_eq!(u32::from_le_bytes(request[14..18].try_into().unwrap()), 5);
                let mut earlier = vec![1, 0];
                earlier.extend(record);
                if !matches {
                    earlier[10] ^= 1;
                }
                reply(&mut stream, METHOD, &earlier).await;
                if matches {
                    stream.read_exact(&mut request).await.unwrap();
                    assert_eq!(u32::from_le_bytes(request[14..18].try_into().unwrap()), 6);
                    let mut next = vec![1, 0];
                    next.extend(record);
                    next[32..34].copy_from_slice(&3101u16.to_le_bytes());
                    reply(&mut stream, METHOD, &next).await;
                }
            });
            let config = TdxStdConfig {
                hosts: vec![primary.clone(), host.clone()],
                request_timeout: Duration::from_secs(2),
                ..TdxStdConfig::default()
            };
            let before = Cursor {
                next: 6,
                ready: true,
                host: Some(primary.clone()),
                anchor: Some(Anchor {
                    start: 5,
                    records: Arc::from(record),
                }),
                ..Cursor::default()
            };
            let (after, events) = collect_pages(before, |cursor| async {
                fetch_cursor(&config, Market::Sh, "2026-11-27", cursor)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await;
            server.await.unwrap();
            if matches {
                assert_eq!(after.host.as_deref(), Some(host.as_str()));
                assert_eq!(after.next, 7);
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].time, "09:31:01");
                assert!(after.error.is_none());
            } else {
                assert_eq!(after.host.as_deref(), Some(primary.as_str()));
                assert_eq!(after.next, 6);
                assert!(events.is_empty());
                assert!(after.error.unwrap().contains("游标锚点不匹配"));
            }
        }
    }

    #[tokio::test]
    async fn eastmoney_skips_confirmed_holidays_but_does_not_assume_unknown_days_are_open() {
        let friday = NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();
        let sunday = NaiveDate::from_ymd_opt(2026, 11, 29).unwrap();
        assert_eq!(
            confirmed_eastmoney_date(sunday, |day| async move { Some(day != friday) }).await,
            Some(friday)
        );
        assert_eq!(
            confirmed_eastmoney_date(sunday, |day| async move { (day != friday).then_some(true) })
                .await,
            None
        );
        assert_eq!(
            confirmed_eastmoney_date(sunday, |_| async { Some(true) }).await,
            None
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stock.sqlite3");
        let conn = watchlist::open(&path).unwrap();
        for offset in 0..7 {
            conn.execute(
                "INSERT INTO market_calendar_cache (market, trade_date, is_trading, expires_at, confirmed)
                 VALUES ('CN', ?1, 1, ?2, 0)",
                params![(today() - Days::new(offset)).to_string(), Utc::now().timestamp() + 60],
            )
            .unwrap();
        }
        let collector = Collector::new(path, TdxStdConfig::default());
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(100))
            .resolve("timor.tech", "127.0.0.1:1".parse().unwrap())
            .build()
            .unwrap();
        let result = eastmoney(
            &client,
            &collector,
            EastmoneyRequest {
                types: vec![8201],
                page: 0,
                save: true,
                market: String::new(),
                watch_only: false,
            },
        )
        .await;
        assert!(matches!(result, Err(error) if error.to_string().contains("未存入历史")));
        assert_eq!(
            conn.query_row("SELECT count(*) FROM research_unusual", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn history_supports_cross_day_ranges_and_inclusive_change_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = watchlist::open(&dir.path().join("stock.sqlite3")).unwrap();
        let rows: Vec<_> = [
            ("2026-11-26", "13:59:59", 1.0),
            ("2026-11-26", "14:00:00", -1.0),
            ("2026-11-26", "15:00:00", 2.0),
            ("2026-11-27", "09:30:00", 3.0),
            ("2026-11-27", "10:00:59", 1.0),
            ("2026-11-27", "10:01:00", 1.0),
        ]
        .into_iter()
        .map(|(date, time, change)| {
            let mut row = event(date, time.into(), "SH", "600519".into(), 4, "封涨停板", 1);
            row.change_percent = Some(change);
            row
        })
        .collect();
        for source in [Source::Eastmoney, Source::Tdx] {
            store(&mut conn, source, rows.clone()).unwrap();
            let matched = history(
                &conn,
                source,
                Filter {
                    from: "2026-11-26T14:00".into(),
                    through: "2026-11-27T10:00".into(),
                    min_change: Some(-1.0),
                    max_change: Some(2.0),
                    ..Default::default()
                },
                0,
            )
            .unwrap();
            assert_eq!(matched.total, 3);
            assert_eq!(matched.rows[0].time, "10:00:59");
            assert_eq!(matched.rows[2].time, "14:00:00");
        }
    }

    #[test]
    fn phase4b_eastmoney_replay_filters_and_counts_persisted_events() {
        let date = "2026-11-27";
        let captured = json(include_str!(
            "../../tests/fixtures/phase4b-eastmoney-unusual.json"
        ))
        .unwrap();
        let (total, mut rows) = eastmoney_page(&captured, date).unwrap();
        assert_eq!(total, 23989);
        assert_eq!(
            (
                rows[0].code.as_str(),
                rows[0].time.as_str(),
                rows[0].type_code
            ),
            ("002976", "15:00:00", 16)
        );
        assert_eq!(rows[0].price, Some(14.22));
        rows[0].concepts.push("汽车电子".into());
        let mut another = rows[0].clone();
        another.price = Some(14.23);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stock.sqlite3");
        let mut conn = watchlist::open(&path).unwrap();
        assert_eq!(
            store(
                &mut conn,
                Source::Eastmoney,
                vec![rows[0].clone(), rows[0].clone(), another]
            )
            .unwrap()
            .len(),
            2
        );
        assert_eq!(
            store(
                &mut conn,
                Source::Tdx,
                vec![rows[0].clone(), rows[0].clone()]
            )
            .unwrap()
            .len(),
            1
        );
        drop(conn);
        let conn = watchlist::open(&path).unwrap();
        let found = history(
            &conn,
            Source::Eastmoney,
            Filter {
                date: date.into(),
                market: "SZ".into(),
                concept: "汽车电子".into(),
                ..Default::default()
            },
            0,
        )
        .unwrap();
        assert_eq!(found.total, 2);
        let date = date.parse().unwrap();
        let stats = stats_for(&conn, Source::Eastmoney, date, date).unwrap();
        assert!(
            stats
                .rows
                .iter()
                .any(|row| row.key == "概念" && row.label == "汽车电子" && row.count == 2)
        );
        assert!(
            stats
                .rows
                .iter()
                .any(|row| row.key == "SZ:002976" && row.count == 2)
        );
        let tdx = stats_for(&conn, Source::Tdx, date, date).unwrap();
        assert_eq!(tdx.first_stocks, ["SZ:002976"]);
        assert_eq!(tdx.type_leaders["打开涨停板"].0, "SZ:002976");
    }

    #[tokio::test]
    #[ignore = "read-only live providers"]
    async fn live_phase4b_unusual_pages() {
        let client = super::super::client().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let config = TdxStdConfig::default();
        let collector = Collector::new(dir.path().join("stock.sqlite3"), config.clone());
        let result = eastmoney(
            &client,
            &collector,
            EastmoneyRequest {
                types: TYPES.iter().map(|row| row.0).collect(),
                page: 0,
                save: false,
                market: String::new(),
                watch_only: false,
            },
        )
        .await
        .unwrap();
        assert!(!result.data.rows.is_empty());
        let save = eastmoney(
            &client,
            &collector,
            EastmoneyRequest {
                types: TYPES.iter().map(|row| row.0).collect(),
                page: 0,
                save: true,
                market: String::new(),
                watch_only: false,
            },
        )
        .await
        .unwrap();
        assert!(save.data.warning.is_none(), "{:?}", save.data.warning);
        let db = watchlist::open(&collector.path).unwrap();
        let history = history(&db, Source::Eastmoney, Filter::default(), 0).unwrap();
        assert_eq!(history.total, save.data.total);
        assert!(history.rows.iter().any(|row| !row.concepts.is_empty()));
        println!(
            "Eastmoney saved {} events with industry/concept enrichment",
            history.total
        );
        let date = today().to_string();
        for market in MARKETS {
            let (page, host) = fetch_tdx(&config, market, &date, 0, None, false)
                .await
                .unwrap_or_else(|error| panic!("{market:?}: {error}"));
            println!(
                "{market:?} via {host}: {} raw events, {} eligible rows",
                page.count,
                page.events.len()
            );
        }
    }
}
