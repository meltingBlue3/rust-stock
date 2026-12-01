use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Days, NaiveDate, Timelike, Utc};
use chrono_tz::Asia::Shanghai;
use reqwest::{Client, header::REFERER};
use rusqlite::{Connection, TransactionBehavior, params, types::Type};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::{Mutex, watch};

use crate::{
    alerts::{HolidayCache, MarketSessionKind},
    fund_flow::{self, BoardType, SectorRank},
    instrument::Instrument,
    watchlist::with_database,
};

const CLS_URL: &str = "https://x-quote.cls.cn/quote/index/home?app=CailianpressWeb&os=web&sv=8.4.6";
const SECTOR_RETENTION_DAYS: u64 = 3;

#[derive(Deserialize)]
struct ClsResponse {
    code: i32,
    msg: Option<String>,
    data: Option<ClsData>,
}

#[derive(Deserialize)]
struct ClsData {
    index_quote: Vec<ClsIndex>,
    up_down_dis: ClsBreadth,
}

#[derive(Deserialize)]
struct ClsIndex {
    secu_code: String,
    secu_name: String,
    last_px: f64,
    change: f64,
    change_px: f64,
    #[serde(flatten)]
    counts: Option<MarketCounts>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct MarketCounts {
    #[serde(alias = "up_num")]
    up_num: i64,
    #[serde(alias = "down_num")]
    down_num: i64,
    #[serde(alias = "flat_num")]
    flat_num: i64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct MarketIndex {
    code: String,
    name: String,
    price: f64,
    change_percent: f64,
    change: f64,
}

#[derive(Deserialize)]
struct ClsBreadth {
    rise_num: i64,
    fall_num: i64,
    flat_num: i64,
    suspend_num: i64,
    up_num: i64,
    down_num: i64,
    average_rise: f64,
    down_10: i64,
    down_8: i64,
    down_6: i64,
    down_4: i64,
    down_2: i64,
    up_2: i64,
    up_4: i64,
    up_6: i64,
    up_8: i64,
    up_10: i64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MarketSnapshot {
    trade_date: Option<String>,
    snap_minute: String,
    fetched_at: i64,
    source: String,
    rise_num: i64,
    fall_num: i64,
    flat_num: i64,
    suspend_num: i64,
    limit_up: i64,
    limit_down: i64,
    up_ratio: f64,
    up_down_ratio: f64,
    limit_ratio: f64,
    sentiment_desc: String,
    average_rise: f64,
    sh_counts: Option<MarketCounts>,
    sz_counts: Option<MarketCounts>,
    distribution: [i64; 11],
    indices: Vec<MarketIndex>,
}

fn ratio(up: i64, down: i64) -> f64 {
    if down > 0 {
        up as f64 / down as f64
    } else {
        up as f64
    }
}

fn sentiment(ratio: f64) -> &'static str {
    match ratio {
        r if r >= 2.0 => "普涨(极强)",
        r if r >= 1.5 => "偏强",
        r if r > 1.0 => "稍强",
        1.0 => "中性",
        r if r > 0.5 => "稍弱",
        r if r > 0.0 => "偏弱",
        _ => "普跌(冰点)",
    }
}

const CORE_INDICES: [&str; 4] = ["sh000001", "sz399001", "sz399006", "sh000688"];

fn parse_snapshot(bytes: &[u8], fetched_at: DateTime<Utc>) -> Result<MarketSnapshot> {
    let response: ClsResponse = serde_json::from_slice(bytes)?;
    ensure!(
        response.code == 200,
        "财联社返回 {} {}",
        response.code,
        response.msg.unwrap_or_default()
    );
    let data = response.data.context("财联社未返回市场截面")?;
    let b = data.up_down_dis;
    let total = b.rise_num + b.fall_num;
    let up_down_ratio = ratio(b.rise_num, b.fall_num);
    let sh_counts = data
        .index_quote
        .iter()
        .find(|i| i.secu_code == "sh000001" || i.secu_name == "上证指数")
        .and_then(|i| i.counts.clone());
    let sz_counts = data
        .index_quote
        .iter()
        .find(|i| i.secu_code == "sz399001" || i.secu_name == "深证成指")
        .and_then(|i| i.counts.clone());
    let indices = CORE_INDICES
        .into_iter()
        .filter_map(|code| {
            let raw = data.index_quote.iter().find(|i| i.secu_code == code)?;
            Some(MarketIndex {
                code: code.to_owned(),
                name: raw.secu_name.trim().to_owned(),
                price: raw.last_px,
                change_percent: raw.change * 100.0,
                change: raw.change_px,
            })
        })
        .collect();
    Ok(MarketSnapshot {
        trade_date: None,
        snap_minute: fetched_at
            .with_timezone(&Shanghai)
            .format("%H:%M")
            .to_string(),
        fetched_at: fetched_at.timestamp(),
        source: "财联社 x-quote".into(),
        rise_num: b.rise_num,
        fall_num: b.fall_num,
        flat_num: b.flat_num,
        suspend_num: b.suspend_num,
        limit_up: b.up_num,
        limit_down: b.down_num,
        up_ratio: if total > 0 {
            ratio(b.rise_num, total) * 100.0
        } else {
            0.0
        },
        up_down_ratio,
        limit_ratio: ratio(b.up_num, b.down_num),
        sentiment_desc: sentiment(up_down_ratio).into(),
        average_rise: b.average_rise * 100.0,
        sh_counts,
        sz_counts,
        distribution: [
            b.down_10, b.down_8, b.down_6, b.down_4, b.down_2, b.flat_num, b.up_2, b.up_4, b.up_6,
            b.up_8, b.up_10,
        ],
        indices,
    })
}

fn save_snapshot(conn: &Connection, s: &MarketSnapshot) -> Result<()> {
    conn.execute(
        "INSERT INTO market_snapshots (trade_date, snap_minute, fetched_at, source,
            rise_num, fall_num, flat_num, suspend_num, limit_up, limit_down, up_ratio,
            up_down_ratio, limit_ratio, sentiment_desc, average_rise, sh_counts_json,
            sz_counts_json, dist_json, indices_json)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)
         ON CONFLICT(trade_date, snap_minute) DO UPDATE SET
            fetched_at = excluded.fetched_at, source = excluded.source,
            rise_num = excluded.rise_num, fall_num = excluded.fall_num, flat_num = excluded.flat_num,
            suspend_num = excluded.suspend_num, limit_up = excluded.limit_up,
            limit_down = excluded.limit_down, up_ratio = excluded.up_ratio,
            up_down_ratio = excluded.up_down_ratio, limit_ratio = excluded.limit_ratio,
            sentiment_desc = excluded.sentiment_desc, average_rise = excluded.average_rise,
            sh_counts_json = excluded.sh_counts_json, sz_counts_json = excluded.sz_counts_json,
            dist_json = excluded.dist_json, indices_json = excluded.indices_json
         WHERE excluded.fetched_at >= market_snapshots.fetched_at",
        params![s.trade_date, s.snap_minute, s.fetched_at, s.source, s.rise_num, s.fall_num,
            s.flat_num, s.suspend_num, s.limit_up, s.limit_down, s.up_ratio, s.up_down_ratio,
            s.limit_ratio, s.sentiment_desc, s.average_rise, json_option(&s.sh_counts)?,
            json_option(&s.sz_counts)?, serde_json::to_string(&s.distribution)?,
            serde_json::to_string(&s.indices)?],
    )?;
    Ok(())
}

fn json_option<T: Serialize>(value: &Option<T>) -> serde_json::Result<Option<String>> {
    value.as_ref().map(serde_json::to_string).transpose()
}

fn from_json<T: DeserializeOwned>(column: usize, text: String) -> rusqlite::Result<T> {
    serde_json::from_str(&text)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(e)))
}

fn snapshots(conn: &Connection, date: &str) -> Result<Vec<MarketSnapshot>> {
    let mut query = conn.prepare(
        "SELECT trade_date, snap_minute, fetched_at, source, rise_num, fall_num, flat_num,
            suspend_num, limit_up, limit_down, up_ratio, up_down_ratio, limit_ratio,
            sentiment_desc, average_rise, sh_counts_json, sz_counts_json, dist_json, indices_json
         FROM market_snapshots WHERE trade_date = ?1 ORDER BY snap_minute",
    )?;
    Ok(query
        .query_map([date], |r| {
            Ok(MarketSnapshot {
                trade_date: r.get(0)?,
                snap_minute: r.get(1)?,
                fetched_at: r.get(2)?,
                source: r.get(3)?,
                rise_num: r.get(4)?,
                fall_num: r.get(5)?,
                flat_num: r.get(6)?,
                suspend_num: r.get(7)?,
                limit_up: r.get(8)?,
                limit_down: r.get(9)?,
                up_ratio: r.get(10)?,
                up_down_ratio: r.get(11)?,
                limit_ratio: r.get(12)?,
                sentiment_desc: r.get(13)?,
                average_rise: r.get(14)?,
                sh_counts: r
                    .get::<_, Option<String>>(15)?
                    .map(|s| from_json(15, s))
                    .transpose()?,
                sz_counts: r
                    .get::<_, Option<String>>(16)?
                    .map(|s| from_json(16, s))
                    .transpose()?,
                distribution: from_json(17, r.get(17)?)?,
                indices: from_json(18, r.get(18)?)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn dates(conn: &Connection) -> Result<Vec<String>> {
    let mut query =
        conn.prepare("SELECT DISTINCT trade_date FROM market_snapshots ORDER BY trade_date DESC")?;
    Ok(query
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn parse_date(date: &str) -> Result<NaiveDate, String> {
    let invalid = || "请选择有效日期（YYYY-MM-DD）。".to_string();
    let parsed = NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| invalid())?;
    if date.len() != 10 || parsed.format("%Y-%m-%d").to_string() != date {
        return Err(invalid());
    }
    Ok(parsed)
}

pub(crate) fn index_instrument(code: &str) -> Option<Instrument> {
    if !CORE_INDICES.contains(&code) {
        return None;
    }
    let (market, symbol) = code.split_at(2);
    Instrument::from_key(market, "index", symbol)
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RefreshMode {
    Read,
    Initial,
    Manual,
}

impl RefreshMode {
    fn should_fetch(self, has_data: bool) -> bool {
        self == Self::Manual || (self == Self::Initial && !has_data)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum ViewStatus {
    Live,
    History,
    Closed,
    Preopen,
    AfterClose,
    Unknown,
}

impl ViewStatus {
    fn uses_today(self) -> bool {
        matches!(self, Self::Live | Self::AfterClose)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BoardView<T> {
    status: ViewStatus,
    data: T,
    dates: Vec<String>,
    is_trading_day: Option<bool>,
    error: Option<String>,
}

#[derive(Clone, Copy)]
struct Session {
    date: NaiveDate,
    minute_of_day: u32,
    is_trading_day: Option<bool>,
}

impl Session {
    fn new(now: DateTime<Utc>, is_trading_day: Option<bool>) -> Self {
        let now = now.with_timezone(&Shanghai);
        Self {
            date: now.date_naive(),
            minute_of_day: now.hour() * 60 + now.minute(),
            is_trading_day,
        }
    }

    fn status(&self, start: u32) -> ViewStatus {
        match self.is_trading_day {
            Some(true) if self.after_close() => ViewStatus::AfterClose,
            Some(true) if self.minute_of_day >= start => ViewStatus::Live,
            Some(true) => ViewStatus::Preopen,
            Some(false) => ViewStatus::Closed,
            None => ViewStatus::Unknown,
        }
    }

    fn is_collecting(&self, start: u32) -> bool {
        self.is_trading_day == Some(true)
            && ((start..=11 * 60 + 31).contains(&self.minute_of_day)
                || (13 * 60..=15 * 60 + 1).contains(&self.minute_of_day))
    }

    fn after_close(&self) -> bool {
        self.minute_of_day > 15 * 60 + 1
    }

    fn minute(&self, latest: Option<&str>) -> String {
        if self.after_close() {
            return latest.unwrap_or("15:00").max("15:00").to_owned();
        }
        format!(
            "{:02}:{:02}",
            self.minute_of_day / 60,
            self.minute_of_day % 60
        )
    }
}

const MARKET_OPEN: u32 = 9 * 60 + 15;
const MARKET_COLLECTION_START: u32 = 9 * 60 + 25;
const SECTOR_OPEN: u32 = 9 * 60 + 29;

#[derive(Default)]
struct FeedState {
    last_attempt: Option<(NaiveDate, u32)>,
    last_error: Option<(NaiveDate, String)>,
}

impl FeedState {
    fn should_collect(&mut self, session: &Session, mode: RefreshMode) -> bool {
        let key = (session.date, session.minute_of_day);
        let collect = match mode {
            RefreshMode::Read => false,
            RefreshMode::Initial => self.last_attempt != Some(key),
            RefreshMode::Manual => true,
        };
        if collect {
            self.last_attempt = Some(key);
        }
        collect
    }

    fn error(&self, date: NaiveDate) -> Option<String> {
        self.last_error
            .as_ref()
            .filter(|(day, _)| *day == date)
            .map(|(_, error)| error.clone())
    }
}

#[derive(Default)]
struct MarketState {
    feed: FeedState,
    readonly: Option<(NaiveDate, MarketSnapshot)>,
}

#[derive(Default)]
struct Feed<T> {
    // Only collectors need to serialize upstream I/O and writes.
    collection: Mutex<()>,
    state: Mutex<T>,
}

pub(crate) struct MarketBoard {
    path: PathBuf,
    pub(crate) client: Client,
    calendar: HolidayCache,
    market: Feed<MarketState>,
    industry: Feed<FeedState>,
    concept: Feed<FeedState>,
}

impl MarketBoard {
    pub(crate) fn new(path: PathBuf, client: Client) -> Self {
        Self {
            path,
            client,
            calendar: HolidayCache::new(),
            market: Feed::default(),
            industry: Feed::default(),
            concept: Feed::default(),
        }
    }

    async fn is_trading_day(&self, date: NaiveDate, persist_calendar: bool) -> Option<bool> {
        self.calendar
            .market_holiday(
                &self.client,
                Some(&self.path),
                MarketSessionKind::Cn,
                date,
                persist_calendar,
            )
            .await
            .map(|holiday| !holiday)
    }

    async fn session(&self, now: DateTime<Utc>) -> Session {
        let date = now.with_timezone(&Shanghai).date_naive();
        Session::new(now, self.is_trading_day(date, true).await)
    }

    pub(crate) fn spawn(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        tauri::async_runtime::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(5));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = shutdown.changed() => break,
                    _ = interval.tick() => {
                        let now = Utc::now();
                        let local = Session::new(now, Some(true));
                        if !local.is_collecting(MARKET_COLLECTION_START) { continue; }
                        let session = self.session(now).await;
                        if !session.is_collecting(MARKET_COLLECTION_START) { continue; }
                        let sector = |board_type| {
                            let session = &session;
                            let board = &self;
                            async move {
                                if session.is_collecting(SECTOR_OPEN) {
                                    board.collect_sector(session, board_type, RefreshMode::Initial).await;
                                }
                            }
                        };
                        tokio::join!(
                            self.collect_market(&session, RefreshMode::Initial, true),
                            sector(BoardType::Industry),
                            sector(BoardType::Concept),
                        );
                    }
                }
            }
        });
    }

    pub(crate) async fn market_dates(&self) -> Result<Vec<String>, String> {
        with_database(self.path.clone(), |conn| dates(conn)).await
    }

    pub(crate) async fn market_by_date(
        &self,
        date: String,
    ) -> Result<BoardView<Vec<MarketSnapshot>>, String> {
        let day = parse_date(&date)?;
        let (dates, data) = with_database(self.path.clone(), move |conn| {
            Ok((dates(conn)?, snapshots(conn, &date)?))
        })
        .await?;
        let is_trading_day = if data.is_empty() {
            self.is_trading_day(day, false).await
        } else {
            Some(true)
        };
        Ok(BoardView {
            status: ViewStatus::History,
            data,
            dates,
            is_trading_day,
            error: None,
        })
    }

    async fn fetch_market(&self) -> Result<MarketSnapshot, String> {
        let bytes = fund_flow::response_bytes(
            self.client
                .get(CLS_URL)
                .header(REFERER, "https://www.cls.cn/"),
        )
        .await
        .map_err(|e| format!("{e:#}"))?;
        parse_snapshot(&bytes, Utc::now()).map_err(|e| format!("{e:#}"))
    }

    async fn collect_market(&self, session: &Session, mode: RefreshMode, persist: bool) {
        let _collection = self.market.collection.lock().await;
        if !self
            .market
            .state
            .lock()
            .await
            .feed
            .should_collect(session, mode)
        {
            return;
        }
        let result = match self.fetch_market().await {
            Ok(mut snapshot) if persist => {
                let session = *session;
                let day = session.date.to_string();
                snapshot.trade_date = Some(day.clone());
                snapshot.snap_minute = session.minute(None);
                with_database(self.path.clone(), move |conn| {
                    if !session.after_close() {
                        return save_snapshot(conn, &snapshot);
                    }
                    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                    let latest: Option<String> = tx.query_row(
                        "SELECT MAX(snap_minute) FROM market_snapshots WHERE trade_date = ?1",
                        [day],
                        |row| row.get(0),
                    )?;
                    snapshot.snap_minute = session.minute(latest.as_deref());
                    save_snapshot(&tx, &snapshot)?;
                    tx.commit()?;
                    Ok(())
                })
                .await
                .map(|()| None)
            }
            Ok(snapshot) => Ok(Some((session.date, snapshot))),
            Err(error) => Err(error),
        };
        let mut state = self.market.state.lock().await;
        match result {
            Ok(readonly) => {
                state.readonly = readonly;
                state.feed.last_error = None;
            }
            Err(error) => state.feed.last_error = Some((session.date, error)),
        }
    }

    pub(crate) async fn market_refresh(
        &self,
        mode: RefreshMode,
    ) -> Result<BoardView<Vec<MarketSnapshot>>, String> {
        self.market_refresh_at(mode, Utc::now()).await
    }

    async fn market_refresh_at(
        &self,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<BoardView<Vec<MarketSnapshot>>, String> {
        let session = self.session(now).await;
        let status = session.status(MARKET_OPEN);
        let day = session.date.to_string();
        let dates = self.market_dates().await?;
        let read =
            |date: String| with_database(self.path.clone(), move |conn| snapshots(conn, &date));
        let fallback = dates.iter().find(|date| *date <= &day);
        let uses_today = status.uses_today();
        let data_day = if uses_today { Some(&day) } else { fallback };
        let mut data = match data_day {
            Some(date) => read(date.clone()).await?,
            None => Vec::new(),
        };
        let should_fetch = mode.should_fetch(!data.is_empty())
            && (uses_today || (mode == RefreshMode::Manual && dates.is_empty()));
        if should_fetch {
            self.collect_market(&session, mode, uses_today).await;
            if uses_today {
                data = read(day.clone()).await?;
            }
        }
        let state = self.market.state.lock().await;
        let error = state.feed.error(session.date);
        if data.is_empty()
            && !uses_today
            && let Some((date, snapshot)) = &state.readonly
            && *date == session.date
        {
            data.push(snapshot.clone());
        }
        drop(state);
        if data.is_empty()
            && error.is_some()
            && let Some(other) = fallback
        {
            data = read(other.clone()).await?;
        }
        let dates = if uses_today && should_fetch {
            self.market_dates().await?
        } else {
            dates
        };
        Ok(BoardView {
            status,
            data,
            dates,
            is_trading_day: session.is_trading_day,
            error,
        })
    }

    fn sector_feed(&self, board_type: BoardType) -> &Feed<FeedState> {
        match board_type {
            BoardType::Industry => &self.industry,
            BoardType::Concept => &self.concept,
        }
    }

    async fn collect_sector(&self, session: &Session, board_type: BoardType, mode: RefreshMode) {
        let feed = self.sector_feed(board_type);
        let _collection = feed.collection.lock().await;
        if !feed.state.lock().await.should_collect(session, mode) {
            return;
        }
        let result = match fund_flow::fetch_sectors(&self.client, board_type).await {
            Ok(rows) => {
                let rank = SectorRank::new(
                    session.date.to_string(),
                    session.minute(None),
                    Utc::now().timestamp(),
                    rows,
                );
                let cutoff = session
                    .date
                    .checked_sub_days(Days::new(SECTOR_RETENTION_DAYS))
                    .unwrap_or(session.date)
                    .to_string();
                let closing_sample = session.after_close();
                with_database(self.path.clone(), move |conn| {
                    fund_flow::save_sector_rank(conn, board_type, &rank, &cutoff, closing_sample)
                })
                .await
            }
            Err(error) => Err(format!("{error:#}")),
        };
        feed.state.lock().await.last_error = result.err().map(|error| (session.date, error));
    }

    pub(crate) async fn sector_refresh(
        &self,
        board_type: BoardType,
        mode: RefreshMode,
    ) -> Result<BoardView<Option<SectorRank>>, String> {
        let session = self.session(Utc::now()).await;
        let day = session.date.to_string();
        let status = session.status(SECTOR_OPEN);
        let read = |date: String| {
            with_database(self.path.clone(), move |conn| {
                Ok((
                    fund_flow::sector_dates(conn, board_type)?,
                    fund_flow::sector_rank(conn, board_type, &date)?,
                ))
            })
        };
        let (mut dates, mut data) = read(day.clone()).await?;
        if status.uses_today() && mode.should_fetch(data.is_some()) {
            self.collect_sector(&session, board_type, mode).await;
            (dates, data) = read(day.clone()).await?;
        }
        let error = self
            .sector_feed(board_type)
            .state
            .lock()
            .await
            .error(session.date);
        if data.is_none()
            && (!status.uses_today() || error.is_some())
            && let Some(other) = dates.iter().find(|date| *date < &day)
        {
            (_, data) = read(other.clone()).await?;
        }
        Ok(BoardView {
            status,
            data,
            dates,
            is_trading_day: session.is_trading_day,
            error,
        })
    }

    pub(crate) async fn sector_rank(
        &self,
        board_type: BoardType,
        date: String,
    ) -> Result<BoardView<Option<SectorRank>>, String> {
        let day = parse_date(&date)?;
        let (dates, data) = with_database(self.path.clone(), move |conn| {
            Ok((
                fund_flow::sector_dates(conn, board_type)?,
                fund_flow::sector_rank(conn, board_type, &date)?,
            ))
        })
        .await?;
        let is_trading_day = if data.is_none() {
            self.is_trading_day(day, false).await
        } else {
            Some(true)
        };
        Ok(BoardView {
            status: ViewStatus::History,
            data,
            dates,
            is_trading_day,
            error: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{alerts, watchlist};
    use chrono::TimeZone;

    const CLS: &[u8] = include_bytes!("../tests/fixtures/phase4a-cls-home.json");

    fn shanghai(day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
        Shanghai
            .with_ymd_and_hms(2026, 11, day, hour, minute, second)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn replay(day: u32, hour: u32, minute: u32, second: u32) -> MarketSnapshot {
        let now = shanghai(day, hour, minute, second);
        let mut snapshot = parse_snapshot(CLS, now).unwrap();
        snapshot.trade_date = Some(now.with_timezone(&Shanghai).format("%Y-%m-%d").to_string());
        snapshot
    }

    #[test]
    fn cls_fixture_matches_legacy_formulas_and_index_identity() {
        let snap = replay(27, 14, 36, 18);
        assert_eq!(snap.trade_date.as_deref(), Some("2026-11-27"));
        assert_eq!(snap.snap_minute, "14:36");
        assert_eq!(
            (
                snap.rise_num,
                snap.fall_num,
                snap.flat_num,
                snap.suspend_num
            ),
            (5025, 181, 18, 5)
        );
        assert_eq!((snap.limit_up, snap.limit_down), (422, 0));
        assert_eq!(snap.up_ratio, 5025. / 5206. * 100.);
        assert_eq!(snap.up_down_ratio, 5025. / 181.);
        assert_eq!(snap.limit_ratio, 422.0);
        assert_eq!(snap.sentiment_desc, "普涨(极强)");
        assert!((snap.average_rise - 7.98).abs() < 0.000001);
        assert_eq!(
            snap.distribution,
            [4, 3, 14, 48, 112, 18, 313, 716, 984, 1000, 2012]
        );
        assert_eq!(snap.sh_counts.unwrap().up_num, 2077);
        assert_eq!(snap.sz_counts.unwrap().down_num, 22);
        assert_eq!(
            snap.indices
                .iter()
                .map(|i| i.code.as_str())
                .collect::<Vec<_>>(),
            CORE_INDICES
        );
        assert!((snap.indices[0].change_percent - 3.73).abs() < 0.000001);
        assert_eq!(
            index_instrument("sh000001").unwrap().storage_key(),
            "SH:index:000001"
        );
        assert_eq!(
            index_instrument("sz399001").unwrap().storage_key(),
            "SZ:index:399001"
        );
        assert!(
            CORE_INDICES
                .into_iter()
                .all(|code| index_instrument(code).is_some())
        );
        assert!(parse_snapshot(br#"{"code":200,"data":{"index_quote":[]}}"#, Utc::now()).is_err());
        assert!(parse_snapshot(br#"{"code":503,"msg":"busy"}"#, Utc::now()).is_err());
        for (value, name) in [
            (2., "普涨(极强)"),
            (1.5, "偏强"),
            (1.001, "稍强"),
            (1., "中性"),
            (0.501, "稍弱"),
            (0.5, "偏弱"),
            (0., "普跌(冰点)"),
        ] {
            assert_eq!(sentiment(value), name);
        }
    }

    #[test]
    fn collection_clocks_follow_shanghai_and_require_confirmed_trading_days() {
        for (hour, minute, market, sector) in [
            (9, 24, false, false),
            (9, 25, true, false),
            (9, 29, true, true),
            (11, 31, true, true),
            (11, 32, false, false),
            (12, 59, false, false),
            (13, 0, true, true),
            (15, 1, true, true),
            (15, 2, false, false),
        ] {
            let now = shanghai(27, hour, minute, 30);
            let session = Session::new(now, Some(true));
            assert_eq!(session.is_collecting(MARKET_COLLECTION_START), market);
            assert_eq!(session.is_collecting(SECTOR_OPEN), sector);
            assert!(!Session::new(now, None).is_collecting(MARKET_COLLECTION_START));
            assert!(!Session::new(now, Some(false)).is_collecting(MARKET_COLLECTION_START));
        }
        let after_close = Session::new(shanghai(27, 16, 12, 0), Some(true));
        assert!(matches!(
            after_close.status(MARKET_OPEN),
            ViewStatus::AfterClose
        ));
        assert_eq!(after_close.minute(Some("15:01")), "15:01");
        assert_eq!(after_close.minute(Some("11:30")), "15:00");
        assert!(!RefreshMode::Read.should_fetch(false));
        assert!(!RefreshMode::Initial.should_fetch(true));
        assert!(RefreshMode::Manual.should_fetch(true));
        let mut feed = FeedState::default();
        assert!(feed.should_collect(&after_close, RefreshMode::Initial));
        assert!(!feed.should_collect(&after_close, RefreshMode::Initial));
        assert!(feed.should_collect(&after_close, RefreshMode::Manual));
    }

    #[tokio::test]
    async fn v3_upgrade_snapshot_upsert_restart_closed_fallback_and_exact_history() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("stock.sqlite3");
        {
            let v3 = Connection::open(&path).unwrap();
            for sql in [
                include_str!("../migrations/001_watchlist.sql"),
                include_str!("../migrations/002_alerts.sql"),
                include_str!("../migrations/003_phase3_market_expansion.sql"),
            ] {
                v3.execute_batch(sql).unwrap();
            }
            v3.execute(
                "INSERT INTO market_calendar_cache (market, trade_date, is_trading, expires_at)
                VALUES ('CN','2026-11-25',0,9999999999)",
                [],
            )
            .unwrap();
        }
        {
            let conn = watchlist::open(&path).unwrap();
            let version: i64 = conn
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .unwrap();
            assert_eq!(version, 8);
            save_snapshot(&conn, &replay(27, 14, 36, 1)).unwrap();
            save_snapshot(&conn, &replay(27, 9, 27, 1)).unwrap();
            let mut replacement = replay(27, 14, 36, 59);
            replacement.limit_up = 0;
            save_snapshot(&conn, &replacement).unwrap();
            save_snapshot(&conn, &replay(27, 14, 36, 30)).unwrap();
        }
        alerts::write_calendar_cache(&path, "CN", "2026-11-26", true, 9_999_999_999).unwrap();
        alerts::write_calendar_cache(&path, "CN", "2026-11-27", true, 9_999_999_999).unwrap();
        let board = MarketBoard::new(path.clone(), fund_flow::client().unwrap());
        assert_eq!(board.market_dates().await.unwrap(), ["2026-11-27"]);
        let history = board.market_by_date("2026-11-27".into()).await.unwrap();
        assert!(matches!(history.status, ViewStatus::History));
        assert_eq!(history.data.len(), 2);
        assert_eq!(history.data[0].snap_minute, "09:27");
        assert_eq!(history.data[1].snap_minute, "14:36");
        assert_eq!(history.data[1].limit_up, 0);
        assert_eq!(
            history.data[1].fetched_at,
            shanghai(27, 14, 36, 59).timestamp()
        );
        assert_eq!(history.data[1].sh_counts.as_ref().unwrap().up_num, 2077);
        for (day, trading) in [
            ("2026-11-28", false),
            ("2026-11-26", true),
            ("2026-11-25", false),
        ] {
            let view = board.market_by_date(day.into()).await.unwrap();
            assert!(view.data.is_empty());
            assert_eq!(view.is_trading_day, Some(trading));
        }
        assert!(board.market_by_date("2026-1-2".into()).await.is_err());
        let closed = board
            .market_refresh_at(RefreshMode::Manual, shanghai(28, 11, 0, 0))
            .await
            .unwrap();
        assert!(matches!(closed.status, ViewStatus::Closed));
        assert_eq!(closed.data.len(), 2);
        assert!(closed.error.is_none());
        let preopen = board
            .market_refresh_at(RefreshMode::Manual, shanghai(27, 9, 14, 59))
            .await
            .unwrap();
        assert!(matches!(preopen.status, ViewStatus::Preopen));
        assert_eq!(board.market_dates().await.unwrap(), ["2026-11-27"]);
    }

    #[tokio::test]
    async fn cached_reads_skip_collection_locks_and_label_after_close() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("stock.sqlite3");
        let conn = watchlist::open(&path).unwrap();
        save_snapshot(&conn, &replay(27, 10, 0, 0)).unwrap();
        alerts::write_calendar_cache(&path, "CN", "2026-11-27", true, 9_999_999_999).unwrap();
        let today = Utc::now().with_timezone(&Shanghai).date_naive().to_string();
        alerts::write_calendar_cache(&path, "CN", &today, true, 9_999_999_999).unwrap();
        let board = MarketBoard::new(path, fund_flow::client().unwrap());

        let _market_collection = board.market.collection.lock().await;
        let _sector_collection = board.industry.collection.lock().await;
        for mode in [RefreshMode::Initial, RefreshMode::Read] {
            let view = tokio::time::timeout(
                Duration::from_secs(2),
                board.market_refresh_at(mode, shanghai(27, 16, 0, 0)),
            )
            .await
            .expect("reading a stored snapshot must not wait for collection")
            .unwrap();
            assert!(matches!(view.status, ViewStatus::AfterClose));
            assert_eq!(view.data[0].snap_minute, "10:00");
        }
        tokio::time::timeout(
            Duration::from_secs(2),
            board.sector_refresh(BoardType::Industry, RefreshMode::Read),
        )
        .await
        .expect("reading the sector cache must not wait for collection")
        .unwrap();
    }

    #[tokio::test]
    async fn readonly_sample_preserves_unconfirmed_calendar_status() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("stock.sqlite3");
        watchlist::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO market_calendar_cache (market, trade_date, is_trading, expires_at, confirmed)
                 VALUES ('CN','2026-11-27',1,9999999999,0)",
                [],
            )
            .unwrap();
        let now = shanghai(27, 10, 0, 0);
        let board = MarketBoard::new(path, fund_flow::client().unwrap());
        let point = parse_snapshot(CLS, now).unwrap();
        board.market.state.lock().await.readonly =
            Some((now.with_timezone(&Shanghai).date_naive(), point));

        let view = board
            .market_refresh_at(RefreshMode::Read, now)
            .await
            .unwrap();
        assert!(matches!(view.status, ViewStatus::Unknown));
        assert_eq!(view.is_trading_day, None);
        assert!(view.data[0].trade_date.is_none());
        assert!(view.dates.is_empty());
    }

    #[tokio::test]
    #[ignore = "read-only check against CLS"]
    async fn live_phase4a_market_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let board = MarketBoard::new(
            temp.path().join("stock.sqlite3"),
            fund_flow::client().unwrap(),
        );
        let weekend = shanghai(28, 11, 0, 0);
        let initial = board
            .market_refresh_at(RefreshMode::Initial, weekend)
            .await
            .unwrap();
        assert!(matches!(initial.status, ViewStatus::Closed));
        assert!(initial.data.is_empty());
        let manual = board
            .market_refresh_at(RefreshMode::Manual, weekend)
            .await
            .unwrap();
        assert!(matches!(manual.status, ViewStatus::Closed));
        assert!(manual.error.is_none(), "{:?}", manual.error);
        let point = &manual.data[0];
        assert_eq!(point.indices.len(), 4);
        assert!(point.trade_date.is_none());
        assert!(board.market_dates().await.unwrap().is_empty());
        println!(
            "CLS snapshot: {} rising, {} falling, {} indices",
            point.rise_num,
            point.fall_num,
            point.indices.len()
        );
    }
}
