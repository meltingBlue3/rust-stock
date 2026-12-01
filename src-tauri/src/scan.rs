pub(crate) mod export;
mod mass;
mod screener;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use chrono::{Timelike, Utc};
use serde::{Deserialize, Serialize};
use tauri::State;
use tokio::sync::watch;

use crate::{
    chart_analysis::{ChartSignal, SignalKind, market_resonance},
    kline::{KlineCutoff, KlinePeriod},
    tdx_mac::{DailyBar, Market},
    tdx_std::{
        TdxStdConfig, TdxStdError,
        scan::{Session, Stock},
    },
};
use screener::{Page, ScreenQuery, Snapshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Signal,
    Mass,
    Backtest,
    Sync,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Request {
    markets: Vec<Market>,
    boards: Vec<String>,
    period: String,
    sensitivity: u8,
    recent_days: usize,
    trend: Vec<String>,
    min_trend: usize,
    min_zone: usize,
    max_zone: usize,
    lookback: usize,
    sample: usize,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            markets: vec![],
            boards: vec![],
            period: "101".into(),
            sensitivity: 6,
            recent_days: 3,
            trend: vec![],
            min_trend: 3,
            min_zone: 0,
            max_zone: 0,
            lookback: 500,
            sample: 500,
        }
    }
}

impl Request {
    fn period(&self, kind: Kind) -> Result<KlinePeriod, String> {
        if kind == Kind::Backtest || kind == Kind::Sync {
            return Ok(KlinePeriod::Day);
        }
        KlinePeriod::parse(&self.period).and_then(|period| match period {
            KlinePeriod::Day
            | KlinePeriod::Week
            | KlinePeriod::Min1
            | KlinePeriod::Min5
            | KlinePeriod::Min15
            | KlinePeriod::Min30
            | KlinePeriod::Min60 => Ok(period),
            _ => Err("扫描周期无效。".into()),
        })
    }

    fn validate(&self, kind: Kind) -> Result<KlinePeriod, String> {
        if self
            .boards
            .iter()
            .any(|board| !matches!(board.as_str(), "main" | "gem" | "star" | "bj"))
            || (kind == Kind::Signal
                && (!matches!(self.sensitivity, 4 | 6 | 7)
                    || !(1..=20).contains(&self.recent_days)))
            || (kind == Kind::Mass
                && (!(1..=5).contains(&self.min_trend)
                    || self
                        .trend
                        .iter()
                        .any(|key| !mass::TREND_KEYS.contains(&key.as_str()))
                    || self.max_zone != 0 && self.max_zone < self.min_zone))
            || (kind == Kind::Backtest
                && (!matches!(self.lookback, 300 | 500 | 800)
                    || !matches!(self.sample, 0 | 500 | 1000 | 2000)))
        {
            return Err("扫描范围或算法参数无效。".into());
        }
        let period = self.period(kind)?;
        let bars_per_day = match period {
            KlinePeriod::Min1 => 240,
            KlinePeriod::Min5 => 48,
            KlinePeriod::Min15 => 16,
            KlinePeriod::Min30 => 8,
            KlinePeriod::Min60 => 4,
            _ => 1,
        };
        if kind == Kind::Signal && self.recent_days * bars_per_day > self.bar_counts(kind, period).0
        {
            return Err("所选分钟周期的 K 线根数不足以覆盖该回看天数。".into());
        }
        Ok(period)
    }

    fn bar_counts(&self, kind: Kind, period: KlinePeriod) -> (usize, usize) {
        match kind {
            Kind::Signal => (
                match period {
                    KlinePeriod::Min1 => 1000,
                    KlinePeriod::Min5 => 600,
                    KlinePeriod::Min15 | KlinePeriod::Min30 | KlinePeriod::Min60 => 500,
                    _ => 300,
                },
                300,
            ),
            Kind::Mass => (300, 150),
            Kind::Backtest => (self.lookback, 250),
            Kind::Sync => unreachable!(),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    kind: Kind,
    id: u64,
    running: bool,
    stopped: bool,
    total: usize,
    scanned: usize,
    valid: usize,
    skipped_errors: usize,
    market_errors: Vec<String>,
    hits: usize,
    buys: usize,
    sells: usize,
    current: String,
    started_at: i64,
    finished_at: Option<i64>,
    error: Option<String>,
    request: Option<Request>,
}

impl Progress {
    fn new(kind: Kind, id: u64) -> Self {
        Self {
            kind,
            id,
            running: true,
            stopped: false,
            total: 0,
            scanned: 0,
            valid: 0,
            skipped_errors: 0,
            market_errors: Vec::new(),
            hits: 0,
            buys: 0,
            sells: 0,
            current: String::new(),
            started_at: Utc::now().timestamp_millis(),
            finished_at: None,
            error: None,
            request: None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SignalHit {
    signal: ChartSignal,
    lag: usize,
    bars: usize,
    latest_close: f64,
    latest_change: Option<f64>,
    relative_change: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Match<T> {
    stock: Stock,
    period: &'static str,
    #[serde(flatten)]
    data: T,
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
enum Row {
    Signal(Match<SignalHit>),
    Mass(Match<mass::MassHit>),
    Backtest(mass::Entry),
}

struct Results {
    id: u64,
    progress: Option<Progress>,
    rows: Vec<Arc<Row>>,
    recent_entries: BTreeMap<(String, &'static str, String), (usize, Arc<Row>)>,
    revision: usize,
    statistics: Option<mass::Statistics>,
}

impl Results {
    fn new(id: u64) -> Self {
        Self {
            id,
            progress: None,
            rows: Vec::new(),
            recent_entries: BTreeMap::new(),
            revision: 0,
            statistics: None,
        }
    }

    fn record(&mut self, row: Row) {
        self.revision += 1;
        if let Row::Backtest(entry) = &row {
            let key = (
                entry.signal_date.clone(),
                entry.stock.market.suffix(),
                entry.stock.code.clone(),
            );
            self.recent_entries
                .insert(key, (self.revision, Arc::new(row)));
            if self.recent_entries.len() > 1000 {
                self.recent_entries.pop_first();
            }
        } else {
            self.rows.push(Arc::new(row));
        }
    }
}

struct Job {
    progress: Progress,
    stop: watch::Sender<bool>,
}

#[derive(Default)]
struct Jobs {
    next_id: u64,
    latest: HashMap<Kind, Job>,
    results: HashMap<Kind, Results>,
}

pub(crate) struct Workbench {
    database: PathBuf,
    client: reqwest::Client,
    tdx: TdxStdConfig,
    jobs: Mutex<Jobs>,
    sparklines: tokio::sync::Semaphore,
}

impl Workbench {
    pub fn new(database: PathBuf, client: reqwest::Client, tdx: TdxStdConfig) -> Self {
        Self {
            database,
            client,
            tdx,
            jobs: Mutex::new(Jobs::default()),
            sparklines: tokio::sync::Semaphore::new(4),
        }
    }

    fn change(&self, kind: Kind, change: impl FnOnce(&mut Progress)) {
        if let Some(job) = self.jobs.lock().unwrap().latest.get_mut(&kind) {
            change(&mut job.progress);
        }
    }

    fn begin_results(&self, kind: Kind, id: u64) {
        self.jobs
            .lock()
            .unwrap()
            .results
            .insert(kind, Results::new(id));
    }

    fn append(&self, kind: Kind, rows: Vec<Row>) {
        let mut jobs = self.jobs.lock().unwrap();
        let job = &mut jobs.latest.get_mut(&kind).unwrap().progress;
        job.scanned += 1;
        job.valid += 1;
        job.hits += rows.len();
        for row in &rows {
            if let Row::Signal(hit) = row {
                match hit.data.signal.kind {
                    SignalKind::Buy => job.buys += 1,
                    SignalKind::Sell => job.sells += 1,
                    _ => {}
                }
            }
        }
        let results = jobs.results.get_mut(&kind).unwrap();
        for row in rows {
            results.record(row);
        }
    }

    async fn run_market(
        &self,
        kind: Kind,
        id: u64,
        request: Request,
        period: KlinePeriod,
        stop: watch::Receiver<bool>,
    ) -> (Result<(), String>, Option<mass::Statistics>) {
        let mut aggregate = mass::Aggregate::default();
        let mut started = false;
        let now = Utc::now().with_timezone(&chrono_tz::Asia::Shanghai);
        let before = (kind == Kind::Backtest).then(|| {
            let date = now.date_naive();
            let closed = if now.hour() < 15 {
                date.pred_opt().unwrap_or(date)
            } else {
                date
            };
            KlineCutoff::Date(closed)
        });
        let work = async {
            let mut session = Some(
                Session::connect(&self.tdx)
                    .await
                    .map_err(|e| e.to_string())?,
            );
            let mut stocks = Vec::new();
            for market in [Market::Sz, Market::Sh, Market::Bj] {
                if !request.markets.is_empty() && !request.markets.contains(&market) {
                    continue;
                }
                let mut rows = self.market_stocks(&mut session, market).await;
                if rows.is_err() {
                    rows = self.market_stocks(&mut session, market).await;
                }
                let market_rows = match rows {
                    Ok(rows) => rows,
                    Err(error) => {
                        self.change(kind, |p| {
                            p.market_errors
                                .push(format!("{}（{error}）", market.suffix()));
                        });
                        continue;
                    }
                };
                stocks.extend(market_rows.into_iter().filter(|row| {
                    request.boards.is_empty()
                        || row
                            .board()
                            .is_some_and(|board| request.boards.iter().any(|b| b == board))
                }));
            }
            if kind == Kind::Backtest && request.sample > 0 {
                stocks.truncate(request.sample);
            }
            if stocks.is_empty() {
                return Err("未取得符合条件的 A 股标的，请检查市场范围与取数状态。".into());
            }
            self.change(kind, |p| p.total = stocks.len());
            let mut session = match session {
                Some(session) => session,
                None => Session::connect(&self.tdx)
                    .await
                    .map_err(|e| e.to_string())?,
            };
            let (limit, minimum) = request.bar_counts(kind, period);
            let turnover = kind == Kind::Signal && !period.is_minute();
            let mut errors = 0;
            for stock in stocks {
                if *stop.borrow() {
                    break;
                }
                self.change(kind, |p| {
                    p.current = format!("{} {}", stock.name, stock.code)
                });
                let mut page = session.bars(&stock, period, limit, before, turnover).await;
                if !matches!(&page, Ok(_) | Err(TdxStdError::NoData)) {
                    session = Session::connect(&self.tdx)
                        .await
                        .map_err(|e| e.to_string())?;
                    page = session.bars(&stock, period, limit, before, turnover).await;
                }
                let bars = match page {
                    Ok(bars) => {
                        errors = 0;
                        bars
                    }
                    Err(TdxStdError::NoData) => {
                        errors = 0;
                        Vec::new()
                    }
                    Err(error) => {
                        errors += 1;
                        self.change(kind, |p| {
                            p.scanned += 1;
                            p.skipped_errors += 1;
                        });
                        if errors >= 3 {
                            return Err(format!("通达信连续取数失败（{error}）。"));
                        }
                        continue;
                    }
                };
                if bars.len() < minimum {
                    self.change(kind, |p| p.scanned += 1);
                    continue;
                }
                if !started {
                    self.begin_results(kind, id);
                    started = true;
                }
                let rows = match kind {
                    Kind::Signal => signal_rows(stock, &bars, period, &request),
                    Kind::Mass => mass::scan(
                        &bars,
                        period.is_minute(),
                        &request.trend,
                        request.min_trend,
                        request.min_zone,
                        request.max_zone,
                    )
                    .map(|data| {
                        Row::Mass(Match {
                            stock,
                            period: period.code(),
                            data,
                        })
                    })
                    .into_iter()
                    .collect(),
                    Kind::Backtest => mass::backtest(&stock, &bars)
                        .into_iter()
                        .map(|entry| {
                            aggregate.record(&entry);
                            Row::Backtest(entry)
                        })
                        .collect(),
                    Kind::Sync => unreachable!(),
                };
                self.append(kind, rows);
            }
            if !started && !*stop.borrow() {
                self.begin_results(kind, id);
                started = true;
            }
            Ok(())
        };
        // Poll cancellation independently of any in-flight connection or K-line request.
        let mut cancel = stop.clone();
        let result = tokio::select! {
            biased;
            _ = cancel.wait_for(|stopped| *stopped) => Ok(()),
            outcome = work => outcome,
        };
        let statistics = (kind == Kind::Backtest && started).then(|| aggregate.finish());
        (result, statistics)
    }

    async fn market_stocks(
        &self,
        session: &mut Option<Session>,
        market: Market,
    ) -> Result<Vec<Stock>, TdxStdError> {
        let mut connection = match session.take() {
            Some(connection) => connection,
            None => Session::connect(&self.tdx).await?,
        };
        let rows = connection.stocks(market).await?;
        *session = Some(connection);
        Ok(rows)
    }

    async fn sync(&self, mut stop: watch::Receiver<bool>) -> Result<(), String> {
        let mut page = 1;
        let mut keys = HashSet::new();
        let synced_at = Utc::now().timestamp_millis();
        loop {
            let mut query = ScreenQuery::default();
            query.page = page;
            let data = tokio::select! {
                biased;
                _ = stop.wait_for(|stopped| *stopped) => return Ok(()),
                data = screener::fetch(&self.client, &query, 1000, true) => data?,
            };
            if data.rows.is_empty() {
                return Err("东方财富未返回可同步的快照记录。".into());
            }
            for row in &data.rows {
                if !keys.insert(format!("{}.{}", row.code, row.exchange)) {
                    return Err("东方财富快照分页出现重复股票，已保存先前页面，请重新同步。".into());
                }
            }
            self.change(Kind::Sync, |p| {
                p.total = data.total;
                p.current = format!("正在写入第 {page} 页");
            });
            screener::save_page(self.database.clone(), data.rows, synced_at).await?;
            self.change(Kind::Sync, |p| p.scanned = keys.len());
            if *stop.borrow() {
                return Ok(());
            }
            if !data.has_next {
                self.change(Kind::Sync, |p| {
                    p.total = keys.len();
                    p.current = "更新板块与概念映射".into();
                });
                return screener::finish_sync(self.database.clone(), keys).await;
            }
            page += 1;
        }
    }
}

fn trading_day(time: &str) -> &str {
    time.get(..10).unwrap_or(time)
}

fn recent_trading_days<'a>(
    times: impl DoubleEndedIterator<Item = &'a str>,
    limit: usize,
) -> HashSet<&'a str> {
    let mut days = HashSet::new();
    for time in times.rev() {
        let d = trading_day(time);
        if !days.contains(d) && days.len() == limit {
            break;
        }
        days.insert(d);
    }
    days
}

fn signal_rows(
    stock: Stock,
    bars: &[DailyBar],
    period: KlinePeriod,
    request: &Request,
) -> Vec<Row> {
    let days = recent_trading_days(
        bars.iter().map(|bar| bar.trading_date.as_str()),
        request.recent_days,
    );
    let last = bars.last().unwrap();
    market_resonance(bars, period, request.sensitivity)
        .into_iter()
        .filter_map(|signal| {
            if !days.contains(trading_day(&signal.time)) {
                return None;
            }
            let index = bars
                .binary_search_by(|bar| bar.trading_date.cmp(&signal.time))
                .ok()?;
            let relative_change =
                (signal.price > 0.0).then(|| (last.close / signal.price - 1.0) * 100.0);
            Some(Row::Signal(Match {
                stock: stock.clone(),
                period: period.code(),
                data: SignalHit {
                    signal,
                    lag: bars.len() - 1 - index,
                    bars: bars.len(),
                    latest_close: last.close,
                    latest_change: last.change_percent,
                    relative_change,
                },
            }))
        })
        .collect()
}

#[tauri::command]
pub(crate) async fn scan_start(
    state: State<'_, Arc<Workbench>>,
    kind: Kind,
    request: Request,
) -> Result<(), String> {
    let period = request.validate(kind)?;
    let (id, receiver) = {
        let mut jobs = state.jobs.lock().unwrap();
        if jobs.latest.values().any(|job| {
            job.progress.running && ((kind == Kind::Sync) == (job.progress.kind == Kind::Sync))
        }) {
            return Err(if kind == Kind::Sync {
                "快照正在同步。"
            } else {
                "已有通达信扫描或回测任务在运行。"
            }
            .into());
        }
        jobs.next_id += 1;
        let id = jobs.next_id;
        let (stop, receiver) = watch::channel(false);
        let mut progress = Progress::new(kind, id);
        progress.request = (kind != Kind::Sync).then(|| request.clone());
        jobs.latest.insert(kind, Job { progress, stop });
        (id, receiver)
    };
    let workbench = Arc::clone(state.inner());
    tauri::async_runtime::spawn(async move {
        let stop = receiver.clone();
        let (outcome, statistics) = if kind == Kind::Sync {
            (workbench.sync(receiver).await, None)
        } else {
            workbench
                .run_market(kind, id, request, period, receiver)
                .await
        };
        let mut jobs = workbench.jobs.lock().unwrap();
        let p = &mut jobs.latest.get_mut(&kind).unwrap().progress;
        p.running = false;
        p.stopped = *stop.borrow() && outcome.is_ok();
        p.error = outcome.err();
        p.finished_at = Some(Utc::now().timestamp_millis());
        let progress = p.clone();
        if let Some(results) = jobs.results.get_mut(&kind).filter(|r| r.id == id) {
            results.progress = Some(progress);
            results.statistics = statistics;
        }
    });
    Ok(())
}

#[tauri::command]
pub(crate) fn scan_stop(state: State<'_, Arc<Workbench>>, kind: Kind) {
    let jobs = state.jobs.lock().unwrap();
    if let Some(job) = jobs.latest.get(&kind).filter(|job| job.progress.running) {
        job.stop.send_replace(true);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Update {
    jobs: Vec<Progress>,
    result_id: u64,
    result_progress: Option<Progress>,
    revision: usize,
    rows: Vec<Arc<Row>>,
    statistics: Option<mass::Statistics>,
}

#[tauri::command]
pub(crate) fn scan_update(
    state: State<'_, Arc<Workbench>>,
    kind: Kind,
    result_id: u64,
    after: usize,
) -> Update {
    let jobs = state.jobs.lock().unwrap();
    let mut update = Update {
        jobs: jobs
            .latest
            .values()
            .map(|job| job.progress.clone())
            .collect(),
        result_id: 0,
        result_progress: None,
        revision: 0,
        rows: vec![],
        statistics: None,
    };
    if let Some(result) = jobs.results.get(&kind) {
        let after = if result_id == result.id { after } else { 0 };
        update.result_id = result.id;
        update.result_progress = result.progress.clone();
        update.revision = result.revision;
        if kind == Kind::Backtest {
            update.rows = result
                .recent_entries
                .values()
                .filter(|(rev, _)| *rev > after)
                .map(|(_, row)| row.clone())
                .collect();
        } else {
            update.rows = result.rows.get(after..).unwrap_or_default().to_vec();
        }
        update.statistics = result.statistics.clone();
    }
    update
}

#[tauri::command]
pub(crate) async fn scan_screen(
    state: State<'_, Arc<Workbench>>,
    online: bool,
    query: ScreenQuery,
) -> Result<Page, String> {
    if online {
        screener::fetch(&state.client, &query, 30, false).await
    } else {
        screener::local(state.database.clone(), query, false).await
    }
}

#[tauri::command]
pub(crate) async fn scan_snapshot(state: State<'_, Arc<Workbench>>) -> Result<Snapshot, String> {
    screener::snapshot(state.database.clone()).await
}

#[tauri::command]
pub(crate) async fn scan_mappings(
    state: State<'_, Arc<Workbench>>,
) -> Result<Vec<screener::StockRow>, String> {
    Ok(
        screener::local(state.database.clone(), ScreenQuery::default(), true)
            .await?
            .rows,
    )
}

#[tauri::command]
pub(crate) async fn scan_sparkline(
    input: String,
    state: State<'_, Arc<Workbench>>,
    app: State<'_, crate::commands::AppState>,
) -> Result<Vec<f64>, String> {
    let instrument = crate::instrument::Instrument::lookup(&input)?;
    let _permit = state
        .sparklines
        .acquire()
        .await
        .map_err(|e| e.to_string())?;
    let reply = crate::tencent::fetch_minute_timeshare(&app.quote_client, &instrument).await?;
    Ok(reply.points.into_iter().map(|point| point.price).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tdx_std::tests::build_frame;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn minute_signal_window_counts_trading_days_instead_of_candles() {
        let times = [
            "2026-11-26 14:29",
            "2026-11-27 10:00",
            "2026-11-27 14:45",
            "2026-11-30 10:00",
            "2026-11-30 14:59",
        ];
        assert_eq!(
            recent_trading_days(times.into_iter(), 2),
            HashSet::from(["2026-11-27", "2026-11-30"])
        );
        for (period, available, too_long) in [("1", 3, 5), ("5", 10, 20)] {
            let mut request = Request {
                period: period.into(),
                recent_days: available,
                ..Request::default()
            };
            assert!(request.validate(Kind::Signal).is_ok());
            request.recent_days = too_long;
            assert!(request.validate(Kind::Signal).is_err());
        }
        let request = Request {
            period: "15".into(),
            recent_days: 20,
            ..Request::default()
        };
        assert!(request.validate(Kind::Signal).is_ok());
    }

    #[tokio::test]
    async fn scan_continues_with_surviving_markets_after_a_list_retry_fails() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = TdxStdConfig {
            hosts: vec![listener.local_addr().unwrap().to_string()],
            io_timeout: Duration::from_secs(1),
            request_timeout: Duration::from_secs(1),
            ..TdxStdConfig::default()
        };
        let server = tokio::spawn(async move {
            for connection in 0..3 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut hello = [0; 13];
                socket.read_exact(&mut hello).await.unwrap();
                socket
                    .write_all(&build_frame(0x000d, &[0; 200], false))
                    .await
                    .unwrap();
                if connection == 0 {
                    for (market, code) in [(0, b"000001"), (1, b"600000")] {
                        let mut request = [0; 26];
                        socket.read_exact(&mut request).await.unwrap();
                        assert_eq!(request[12], market);
                        let mut payload = [0; 39];
                        payload[0] = 1;
                        payload[2..8].copy_from_slice(code);
                        socket
                            .write_all(&build_frame(0x044d, &payload, false))
                            .await
                            .unwrap();
                    }
                }
                if connection < 2 {
                    let mut request = [0; 26];
                    socket.read_exact(&mut request).await.unwrap();
                    assert_eq!(request[12], 2); // Beijing list fails both attempts.
                } else {
                    for _ in 0..2 {
                        let mut request = [0; 38];
                        socket.read_exact(&mut request).await.unwrap();
                        assert_eq!(&request[10..12], &0x0523u16.to_le_bytes());
                        socket
                            .write_all(&build_frame(0x0523, &[0; 2], false))
                            .await
                            .unwrap();
                    }
                }
            }
        });
        let workbench = Workbench::new(PathBuf::new(), reqwest::Client::new(), config);
        let (stop, receiver) = watch::channel(false);
        workbench.jobs.lock().unwrap().latest.insert(
            Kind::Signal,
            Job {
                progress: Progress::new(Kind::Signal, 1),
                stop,
            },
        );
        let (result, _) = workbench
            .run_market(
                Kind::Signal,
                1,
                Request::default(),
                KlinePeriod::Day,
                receiver,
            )
            .await;
        result.unwrap();
        server.await.unwrap();
        let jobs = workbench.jobs.lock().unwrap();
        let progress = &jobs.latest[&Kind::Signal].progress;
        assert_eq!((progress.total, progress.scanned), (2, 2));
        assert_eq!(progress.market_errors.len(), 1);
        assert!(progress.market_errors[0].starts_with("BJ"));
        assert_eq!(jobs.results[&Kind::Signal].id, 1);
    }

    #[tokio::test]
    async fn stop_interrupts_an_inflight_tdx_request_without_losing_previous_results() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = TdxStdConfig {
            hosts: vec![listener.local_addr().unwrap().to_string()],
            ..TdxStdConfig::default()
        };
        let workbench = Workbench::new(PathBuf::new(), reqwest::Client::new(), config);
        workbench.begin_results(Kind::Backtest, 1);
        let (stop, receiver) = watch::channel(false);
        let run = workbench.run_market(
            Kind::Backtest,
            2,
            Request::default(),
            KlinePeriod::Day,
            receiver,
        );
        let cancel = async {
            let (connection, _) = listener.accept().await.unwrap();
            stop.send_replace(true);
            connection
        };
        let ((result, stats), _connection) =
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                tokio::join!(run, cancel)
            })
            .await
            .unwrap();
        assert!(result.is_ok());
        assert!(stats.is_none());
        assert_eq!(
            workbench.jobs.lock().unwrap().results[&Kind::Backtest].id,
            1
        );
    }

    #[tokio::test]
    #[ignore = "read-only live Eastmoney and TDX standard requests"]
    async fn live_phase4d_sources() {
        let mut query = ScreenQuery::default();
        query.page = 1;
        let page = screener::fetch(&crate::eastmoney::client().unwrap(), &query, 30, false)
            .await
            .unwrap();
        assert!(!page.rows.is_empty());

        let mut session = Session::connect(&TdxStdConfig::default()).await.unwrap();
        let stocks = session.stocks(Market::Sh).await.unwrap();
        let stock = stocks.iter().find(|stock| stock.code == "600519").unwrap();
        assert_eq!(stock.name, "贵州茅台");
        let bars = session
            .bars(stock, KlinePeriod::Day, 500, None, true)
            .await
            .unwrap();
        assert_eq!(bars.len(), 500);
        assert!(bars.iter().any(|bar| bar.turnover_rate.is_some()));
        let _ = market_resonance(&bars, KlinePeriod::Day, 6);
        assert!(!mass::backtest(stock, &bars).is_empty());
        let intraday = session
            .bars(stock, KlinePeriod::Min30, 300, None, false)
            .await
            .unwrap();
        assert_eq!(intraday.len(), 300);
        assert!(intraday[0].trading_date.contains(' '));
        let one_minute = session
            .bars(stock, KlinePeriod::Min1, 500, None, false)
            .await
            .unwrap();
        assert!(one_minute.len() >= 500);
        let opening_count = one_minute
            .windows(2)
            .filter(|rows| {
                rows[1].trading_date.ends_with(" 09:31") && rows[0].trading_date.ends_with(" 09:30")
            })
            .count();
        assert!(opening_count >= 2, "only {opening_count} complete openings");
    }
}
