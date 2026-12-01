use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use chrono::{NaiveDate, TimeZone, Utc};
use futures_util::{StreamExt, stream};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{Notify, watch};

use crate::{
    alerts::{self, HolidayCache, MarketSessionKind},
    chart_analysis::{ChartSignal, SignalKind, SignalMode, SignalRules, compute_signals},
    instrument::Instrument,
    kline::{KlinePeriod, parse_bar_timestamp, resolve_effective_adjust},
    kline_router::KlineRouter,
    signal_delivery::{self, Channel, Channels},
    tdx_mac::{Adjust, DailyKLinePage},
    watchlist::{self, with_database},
};

const PERIODS: [&str; 7] = ["1", "5", "15", "30", "60", "101", "102"];
const BATCH_SIZE: usize = 12;
const MIN_MONITOR_BARS: usize = 300;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Settings {
    enabled: bool,
    interval: u64,
    sound: bool,
    voice: bool,
    chart_sound: bool,
    tema: bool,
    default_periods: Vec<String>,
    rules: SignalRules,
    pub(crate) channels: Channels,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            interval: 60,
            sound: true,
            voice: false,
            chart_sound: false,
            tema: true,
            default_periods: vec!["101".into()],
            rules: SignalRules::default(),
            channels: Channels::default(),
        }
    }
}

impl Settings {
    fn normalize(&mut self) -> Result<(), String> {
        if !(15..=600).contains(&self.interval) {
            return Err("轮询间隔须为 15–600 秒。".into());
        }
        self.default_periods = canonical_periods(&self.default_periods)?;
        if self.default_periods.is_empty() {
            return Err("至少选择一个默认监控周期。".into());
        }
        self.rules.normalize()?;
        self.channels.normalize()
    }

    fn fingerprint(&self, adjust: Adjust) -> String {
        serde_json::to_string(&(&self.rules, self.tema, adjust)).expect("signal rules serialize")
    }
}

fn canonical_periods(input: &[String]) -> Result<Vec<String>, String> {
    if input.iter().any(|p| !PERIODS.contains(&p.as_str())) {
        return Err("监控周期无效。".into());
    }
    Ok(PERIODS
        .into_iter()
        .filter(|p| input.iter().any(|i| i == p))
        .map(str::to_string)
        .collect())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PoolEntry {
    instrument: Instrument,
    periods: Vec<String>,
    watched: bool,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScanStatus {
    state: &'static str,
    done: usize,
    total: usize,
    warnings: BTreeMap<String, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    settings: Settings,
    pool: Vec<PoolEntry>,
    status: ScanStatus,
    recent: Vec<SignalEvent>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignalEvent {
    pub id: i64,
    pub instrument_key: String,
    pub name: String,
    pub period: String,
    pub period_label: String,
    pub signal: ChartSignal,
    triggered_at: i64,
    bar_epoch: i64,
    mode: SignalMode,
    origin: String,
    source: String,
    industry: String,
    concepts: String,
    delivery: String,
}

pub(crate) fn read_settings(conn: &Connection) -> Result<Settings> {
    let json: Option<String> = conn
        .query_row(
            "SELECT settings FROM signal_config WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    json.map(|value| serde_json::from_str(&value).map_err(Into::into))
        .unwrap_or_else(|| Ok(Settings::default()))
}

fn read_pool(conn: &Connection) -> Result<Vec<PoolEntry>> {
    let watched = watchlist::list(conn)?
        .iter()
        .filter_map(|item| item.instrument())
        .map(|i| i.storage_key())
        .collect::<std::collections::HashSet<_>>();
    let mut statement =
        conn.prepare("SELECT instrument_key,periods FROM signal_pool ORDER BY instrument_key")?;
    let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut pool = vec![];
    for row in rows {
        let (key, periods) = row?;
        if let Ok(instrument) = Instrument::lookup(&key) {
            pool.push(PoolEntry {
                instrument,
                periods: serde_json::from_str(&periods)?,
                watched: watched.contains(&key),
            });
        }
    }
    Ok(pool)
}

const EVENT_COLS: &str = "id,instrument_key,name,period,signal,triggered_at,bar_epoch,mode,origin,source,industry,concepts,delivery";

fn event_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SignalEvent> {
    let json = |index| -> rusqlite::Result<String> { row.get(index) };
    let decode_error = |index, error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    };
    let period: String = row.get(3)?;
    Ok(SignalEvent {
        id: row.get(0)?,
        instrument_key: row.get(1)?,
        name: row.get(2)?,
        period_label: KlinePeriod::parse(&period)
            .map(|p| p.label().to_string())
            .unwrap_or_else(|_| period.clone()),
        period,
        signal: serde_json::from_str(&json(4)?).map_err(|e| decode_error(4, e))?,
        triggered_at: row.get(5)?,
        bar_epoch: row.get(6)?,
        mode: serde_json::from_str(&json(7)?).map_err(|e| decode_error(7, e))?,
        origin: row.get(8)?,
        source: row.get(9)?,
        industry: row.get(10)?,
        concepts: row.get(11)?,
        delivery: row.get(12)?,
    })
}

fn time_for(raw: &str, period: KlinePeriod, timezone: chrono_tz::Tz) -> Option<i64> {
    let local = parse_bar_timestamp(raw, period)?;
    timezone
        .from_local_datetime(&local)
        .earliest()
        .map(|time| time.timestamp())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Observation {
    instrument_key: String,
    period: String,
    source: String,
    timezone: String,
    actual_adjust: Adjust,
    requested_adjust: Adjust,
    latest: String,
    signals: Vec<ChartSignal>,
    rules: SignalRules,
}

impl Observation {
    fn from_page(page: DailyKLinePage, period: KlinePeriod, rules: &SignalRules) -> Option<Self> {
        let latest = page.bars.last()?.trading_date.clone();
        let signals = compute_signals(&page.bars, period, rules);
        Some(Self {
            instrument_key: page.instrument_key,
            period: page.period,
            source: page.source_label,
            timezone: page.timezone,
            actual_adjust: page.actual_adjust,
            requested_adjust: page.requested_adjust,
            latest,
            signals,
            rules: rules.clone(),
        })
    }
}

fn record(
    conn: &mut Connection,
    input: Observation,
    origin: &str,
    now: i64,
) -> Result<Vec<SignalEvent>> {
    if input.actual_adjust != input.requested_adjust {
        return Ok(vec![]);
    }
    let instrument = Instrument::lookup(&input.instrument_key).map_err(|e| anyhow!(e))?;
    let key = instrument.storage_key();
    let period = KlinePeriod::parse(&input.period).map_err(|e| anyhow!(e))?;
    let tz: chrono_tz::Tz = if period.is_minute() {
        &input.timezone
    } else {
        instrument.timezone
    }
    .parse()?;
    let latest = time_for(&input.latest, period, tz).ok_or_else(|| anyhow!("无效的 K 线时间。"))?;
    let transaction = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let settings = read_settings(&transaction)?;
    if settings.rules != input.rules
        || (origin == "chart" && !settings.chart_sound)
        || (origin == "monitor" && !settings.enabled)
    {
        return Ok(vec![]);
    }
    let pool_periods: Option<String> = transaction
        .query_row(
            "SELECT periods FROM signal_pool WHERE instrument_key=?",
            [&key],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(raw) = pool_periods {
        let periods: Vec<String> = serde_json::from_str(&raw)?;
        let periods = if periods.is_empty() {
            &settings.default_periods
        } else {
            &periods
        };
        if origin == "monitor" && !periods.contains(&input.period) {
            return Ok(vec![]);
        }
        if settings.enabled
            && periods.contains(&input.period)
            && resolve_effective_adjust(&instrument, period, None) != input.actual_adjust
        {
            return Ok(vec![]);
        }
    } else if origin == "monitor" {
        return Ok(vec![]);
    }
    let fingerprint = settings.fingerprint(input.actual_adjust);
    let previous = transaction.query_row(
        "SELECT fingerprint,bar_epoch,quiet_kinds FROM signal_baseline WHERE instrument_key=? AND period=?",
        params![key, input.period], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
    ).optional()?;
    let baseline = previous.filter(|(old, _, _)| *old == fingerprint);
    if baseline.as_ref().is_some_and(|(_, time, _)| latest < *time) {
        return Ok(vec![]);
    }
    let quiet_kinds = match &baseline {
        None => serde_json::to_string(
            &input
                .signals
                .iter()
                .filter(|signal| signal.time == input.latest)
                .map(|signal| signal.kind)
                .collect::<Vec<_>>(),
        )?,
        Some((_, time, quiet)) if latest == *time => quiet.clone(),
        _ => "[]".to_string(),
    };
    transaction.execute(
        "INSERT INTO signal_baseline VALUES (?,?,?,?,?) ON CONFLICT(instrument_key,period) DO UPDATE SET fingerprint=excluded.fingerprint,bar_epoch=excluded.bar_epoch,quiet_kinds=excluded.quiet_kinds",
        params![key, input.period, fingerprint, latest, quiet_kinds],
    )?;
    let mut events = vec![];
    if let Some((_, baseline, quiet)) = baseline {
        let quiet: Vec<SignalKind> = serde_json::from_str(&quiet)?;
        let (industry, concepts): (String, String) = transaction.query_row(
            "SELECT industry,concepts FROM research_unusual WHERE source='eastmoney' AND market=? AND code=? AND (industry!='' OR concepts!='') ORDER BY trade_date DESC,trade_time DESC LIMIT 1",
            params![instrument.market.as_ref(), instrument.symbol.as_ref()], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?.unwrap_or_default();
        let concepts = serde_json::from_str::<Vec<String>>(&concepts)
            .map_or(concepts, |names| names.join("、"));
        let delivery = if origin == "chart" {
            "仅图表提示音"
        } else {
            "待推送"
        };
        for signal in input.signals {
            let Some(epoch) = time_for(&signal.time, period, tz) else {
                continue;
            };
            // The current candle may gain a signal between polls. Reject older history and
            // never replay signals merely because a new task or rule fingerprint was loaded.
            if epoch < baseline
                || epoch > latest
                || (epoch == baseline && quiet.contains(&signal.kind))
                || !signal.price.is_finite()
                || signal.price <= 0.0
                || (!settings.tema
                    && matches!(signal.kind, SignalKind::TemaBuy | SignalKind::TemaSell))
            {
                continue;
            }
            let inserted = transaction.execute(
                "INSERT INTO signal_event (instrument_key,name,period,kind,bar_epoch,signal,triggered_at,mode,origin,source,industry,concepts,delivery)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(instrument_key,period,bar_epoch,kind) DO NOTHING",
                params![key, instrument.name.as_ref(), input.period, signal.kind.code(), epoch, serde_json::to_string(&signal)?,
                    now, serde_json::to_string(&settings.rules.mode)?, origin, input.source, industry, concepts, delivery],
            )?;
            if inserted > 0 {
                events.push(transaction.query_row(
                    &format!("SELECT {EVENT_COLS} FROM signal_event WHERE id=?"),
                    [transaction.last_insert_rowid()],
                    event_row,
                )?);
            }
        }
    }
    transaction.commit()?;
    Ok(events)
}

pub(crate) struct Monitor {
    pub(crate) path: PathBuf,
    router: Arc<KlineRouter>,
    client: reqwest::Client,
    holidays: HolidayCache,
    wake: Notify,
    manual: AtomicBool,
    revision: AtomicU64,
    status: Mutex<ScanStatus>,
    tray: Mutex<(usize, Option<SignalEvent>)>,
}

impl Monitor {
    pub fn new(path: PathBuf, router: Arc<KlineRouter>, client: reqwest::Client) -> Result<Self> {
        let conn = watchlist::open(&path)?;
        let settings = read_settings(&conn)?;
        let count = if settings.enabled {
            read_pool(&conn)?.len()
        } else {
            0
        };
        let latest = conn.query_row(&format!("SELECT {EVENT_COLS} FROM signal_event WHERE triggered_at>0 ORDER BY id DESC LIMIT 1"), [], event_row).optional()?;
        Ok(Self {
            path,
            router,
            client,
            holidays: HolidayCache::new(),
            wake: Notify::new(),
            manual: AtomicBool::new(false),
            revision: AtomicU64::new(0),
            status: Mutex::new(ScanStatus {
                state: if settings.enabled { "idle" } else { "disabled" },
                ..ScanStatus::default()
            }),
            tray: Mutex::new((count, latest)),
        })
    }

    pub fn tray_state(&self) -> (usize, Option<SignalEvent>) {
        self.tray
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default()
    }

    fn set_status(&self, app: &AppHandle, change: impl FnOnce(&mut ScanStatus)) {
        if let Ok(mut status) = self.status.lock() {
            change(&mut status);
            let _ = app.emit("signal-status", &*status);
        }
    }

    fn refresh_tray(&self, app: &AppHandle) {
        if let Some(state) = app.try_state::<crate::commands::AppState>() {
            let latest = state.latest_alert_event.lock().ok().and_then(|e| e.clone());
            let app = app.clone();
            let path = self.path.clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(count) =
                    with_database(path, |conn| Ok(alerts::list_enabled_alerts(conn)?.len())).await
                {
                    crate::tray::refresh_tray(&app, count, latest.as_ref());
                }
            });
        }
    }

    fn reconfigure(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.wake.notify_one();
    }

    fn metadata_code(event: &SignalEvent) -> Option<&str> {
        if !event.industry.is_empty() && !event.concepts.is_empty() {
            return None;
        }
        let (market, rest) = event.instrument_key.split_once(':')?;
        let (kind, symbol) = rest.split_once(':')?;
        (matches!(market, "SZ" | "SH" | "BJ") && kind == "stock").then_some(symbol)
    }

    async fn enrich_events(
        &self,
        app: &AppHandle,
        events: &[SignalEvent],
    ) -> Option<Arc<crate::research::unusual::Metadata>> {
        if !events.iter().any(|e| Self::metadata_code(e).is_some()) {
            return None;
        }
        let collector = app.try_state::<Arc<crate::research::unusual::Collector>>()?;
        let client = app.try_state::<reqwest::Client>()?;
        collector.stock_metadata(&client).await.0
    }

    fn publish_events(&self, app: &AppHandle, events: &[SignalEvent], banner: bool) {
        let Some(latest) = events.last() else {
            return;
        };
        if let Ok(mut state) = self.tray.lock()
            && state.1.as_ref().is_none_or(|last| last.id < latest.id)
        {
            state.1 = Some(latest.clone());
        }
        self.refresh_tray(app);
        let _ = app.emit(
            "signal-events",
            serde_json::json!({ "events": events, "banner": banner }),
        );
    }

    async fn push(&self, app: &AppHandle, settings: &Settings, mut events: Vec<SignalEvent>) {
        if events.is_empty() {
            return;
        }
        events.sort_unstable_by_key(|e| e.id);
        self.publish_events(app, &events, settings.channels.local);
        if settings.sound {
            signal_delivery::play_audio(&events, settings.voice);
        }
        let (delivery, metadata) = tokio::join!(
            signal_delivery::deliver(app, &self.client, &settings.channels, &events),
            self.enrich_events(app, &events),
        );
        for (event, status) in events.iter_mut().zip(delivery) {
            event.delivery = status;
            if let Some((industry, concepts)) =
                Self::metadata_code(event).and_then(|symbol| metadata.as_ref()?.get(symbol))
            {
                if event.industry.is_empty() {
                    event.industry.clone_from(industry);
                }
                if event.concepts.is_empty() {
                    event.concepts = concepts.join("、");
                }
            }
        }
        let saved: Vec<_> = events
            .iter()
            .map(|e| {
                (
                    e.id,
                    e.delivery.clone(),
                    e.industry.clone(),
                    e.concepts.clone(),
                )
            })
            .collect();
        if with_database(self.path.clone(), move |conn| {
            let tx = conn.transaction()?;
            for (id, delivery, industry, concepts) in saved {
                tx.execute(
                    "UPDATE signal_event SET delivery=?,industry=?,concepts=? WHERE id=?",
                    params![delivery, industry, concepts, id],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
        .is_ok()
        {
            let _ = app.emit("signal-delivery", &events);
        }
    }

    async fn fetch_task(
        &self,
        instrument: Instrument,
        period: KlinePeriod,
        rules: SignalRules,
    ) -> Result<Observation, String> {
        let adjust = resolve_effective_adjust(&instrument, period, None);
        let page = self
            .router
            .fetch(
                &instrument,
                period,
                adjust,
                period.default_initial_limit(),
                None,
                None,
            )
            .await?;
        if page.actual_adjust != adjust {
            return Err(format!(
                "复权不匹配 · 请求 {}，实际 {}。",
                adjust.label(),
                page.actual_adjust.label()
            ));
        }
        if page.bars.len() < MIN_MONITOR_BARS {
            return Err(format!("K 线数量不足（至少 {MIN_MONITOR_BARS} 根）。"));
        }
        let local = Utc::now().with_timezone(
            &instrument
                .timezone
                .parse::<chrono_tz::Tz>()
                .unwrap_or(chrono_tz::Asia::Shanghai),
        );
        if period.is_minute()
            && page.bars.last().is_some_and(|b| {
                b.trading_date.get(..10) < Some(local.date_naive().to_string().as_str())
            })
        {
            return Err("上游尚未返回当前交易日的分钟 K 线。".into());
        }
        tauri::async_runtime::spawn_blocking(move || Observation::from_page(page, period, &rules))
            .await
            .map_err(|e| e.to_string())?
            .ok_or("上游未返回 K 线。".into())
    }

    async fn tick(
        &self,
        app: &AppHandle,
        settings: &Settings,
        pool: Vec<PoolEntry>,
        manual: bool,
        cursor: &mut usize,
        revision: u64,
    ) {
        let count = if settings.enabled { pool.len() } else { 0 };
        let changed = if let Ok(mut tray) = self.tray.lock() {
            let changed = tray.0 != count;
            tray.0 = count;
            changed
        } else {
            false
        };
        if changed {
            self.refresh_tray(app);
        }
        if !settings.enabled || pool.is_empty() {
            *cursor = 0;
            self.set_status(app, |status| {
                *status = ScanStatus {
                    state: if settings.enabled {
                        "empty"
                    } else {
                        "disabled"
                    },
                    ..ScanStatus::default()
                }
            });
            return;
        }
        let now = Utc::now();
        let mut open = HashMap::new();
        for kind in [
            MarketSessionKind::Cn,
            MarketSessionKind::Hk,
            MarketSessionKind::Us,
        ] {
            if manual {
                open.insert(kind.as_str(), true);
            } else if pool.iter().any(|e| {
                MarketSessionKind::from_instrument_parts(&e.instrument.market, &e.instrument.symbol)
                    == Some(kind)
            }) && alerts::is_phase_active(
                kind,
                alerts::market_trading_phase(kind, now, false),
            ) {
                let holiday = self
                    .holidays
                    .is_market_holiday(&self.client, Some(&self.path), kind, now)
                    .await;
                open.insert(kind.as_str(), !holiday);
            }
        }
        let tasks: Vec<_> = pool
            .into_iter()
            .filter(|e| {
                MarketSessionKind::from_instrument_parts(&e.instrument.market, &e.instrument.symbol)
                    .is_some_and(|kind| open.get(kind.as_str()) == Some(&true))
            })
            .flat_map(|e| {
                let periods = if e.periods.is_empty() {
                    &settings.default_periods
                } else {
                    &e.periods
                };
                periods
                    .iter()
                    .filter_map(|p| KlinePeriod::parse(p).ok())
                    .map(|p| (e.instrument.clone(), p))
                    .collect::<Vec<_>>()
            })
            .collect();
        if tasks.is_empty() {
            *cursor = 0;
            self.set_status(app, |status| {
                status.state = "idle";
                status.done = 0;
                status.total = 0;
            });
            return;
        }
        if manual || *cursor >= tasks.len() {
            *cursor = 0;
        }
        let start = *cursor;
        let end = if manual {
            tasks.len()
        } else {
            (start + BATCH_SIZE).min(tasks.len())
        };
        self.set_status(app, |status| {
            status.state = "scanning";
            status.done = start;
            status.total = tasks.len();
        });
        let mut results = stream::iter(tasks[start..end].iter().cloned())
            .map(|(instrument, period)| {
                let rules = settings.rules.clone();
                async move {
                    let key = format!("{}|{}", instrument.storage_key(), period.code());
                    let result = self.fetch_task(instrument, period, rules).await;
                    (key, result)
                }
            })
            .buffer_unordered(4);
        let mut events = vec![];
        while let Some((key, result)) = results.next().await {
            if self.revision.load(Ordering::SeqCst) != revision {
                break;
            }
            let outcome = match result {
                Ok(observation) => {
                    with_database(self.path.clone(), move |conn| {
                        record(conn, observation, "monitor", Utc::now().timestamp())
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            self.set_status(app, |status| {
                status.done += 1;
                match &outcome {
                    Ok(_) => {
                        status.warnings.remove(&key);
                    }
                    Err(reason) => {
                        status.warnings.insert(key, reason.clone());
                    }
                }
            });
            if let Ok(found) = outcome {
                events.extend(found);
            }
        }
        *cursor = if self.revision.load(Ordering::SeqCst) == revision {
            end
        } else {
            0
        };
        self.set_status(app, |status| status.state = "running");
        self.push(app, settings, events).await;
    }

    pub fn spawn(self: Arc<Self>, app: AppHandle, mut shutdown: watch::Receiver<bool>) {
        tauri::async_runtime::spawn(async move {
            let mut cursor = 0;
            loop {
                let revision = self.revision.load(Ordering::SeqCst);
                let mut next = Duration::from_secs(60);
                let snapshot = with_database(self.path.clone(), |conn| {
                    Ok((read_settings(conn)?, read_pool(conn)?))
                })
                .await;
                if let Ok((settings, pool)) = snapshot {
                    next = Duration::from_secs(settings.interval);
                    let manual = self.manual.swap(false, Ordering::SeqCst);
                    tokio::select! {
                        _ = shutdown.changed() => break,
                        _ = self.tick(&app, &settings, pool, manual, &mut cursor, revision) => {}
                    }
                } else {
                    self.set_status(&app, |status| status.state = "error");
                }
                tokio::select! {
                    _ = shutdown.changed() => break,
                    _ = self.wake.notified() => {}
                    _ = tokio::time::sleep(next) => {}
                }
            }
        });
    }
}

#[tauri::command]
pub(crate) async fn signal_snapshot(monitor: State<'_, Arc<Monitor>>) -> Result<Snapshot, String> {
    let (settings, pool, recent) = with_database(monitor.path.clone(), |conn| {
        let mut statement = conn.prepare(&format!(
            "SELECT {EVENT_COLS} FROM signal_event ORDER BY id DESC LIMIT 120"
        ))?;
        let recent = statement
            .query_map([], event_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok((read_settings(conn)?, read_pool(conn)?, recent))
    })
    .await?;
    let status = monitor.status.lock().map(|s| s.clone()).unwrap_or_default();
    Ok(Snapshot {
        settings,
        pool,
        status,
        recent,
    })
}

#[tauri::command]
pub(crate) fn signal_instrument(instrument_key: String) -> Result<Instrument, String> {
    Instrument::lookup(&instrument_key)
}

#[tauri::command]
pub(crate) async fn signal_settings(
    mut settings: Settings,
    monitor: State<'_, Arc<Monitor>>,
) -> Result<Settings, String> {
    settings.normalize()?;
    let settings = with_database(monitor.path.clone(), move |conn| {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let previous = read_settings(&tx)?;
        if previous.rules != settings.rules || previous.tema != settings.tema || (!previous.enabled && settings.enabled) {
            tx.execute("DELETE FROM signal_baseline", [])?;
        }
        if previous.default_periods != settings.default_periods {
            tx.execute("DELETE FROM signal_baseline WHERE instrument_key IN (SELECT instrument_key FROM signal_pool WHERE periods='[]')", [])?;
        }
        tx.execute("INSERT INTO signal_config VALUES (1,?) ON CONFLICT(singleton) DO UPDATE SET settings=excluded.settings", [serde_json::to_string(&settings)?])?;
        tx.commit()?;
        Ok(settings)
    }).await?;
    monitor.reconfigure();
    Ok(settings)
}

#[tauri::command]
pub(crate) async fn signal_pool_change(
    instrument_key: String,
    periods: Option<Vec<String>>,
    monitor: State<'_, Arc<Monitor>>,
) -> Result<Vec<PoolEntry>, String> {
    let instrument = Instrument::lookup(&instrument_key)?;
    if MarketSessionKind::from_instrument_parts(&instrument.market, &instrument.symbol).is_none() {
        return Err("该标的暂无监控时段。".into());
    }
    let key = instrument.storage_key();
    let periods = periods.map(|p| canonical_periods(&p)).transpose()?;
    let pool = with_database(monitor.path.clone(), move |conn| {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(periods) = periods {
            let existing: Option<String> = tx.query_row("SELECT periods FROM signal_pool WHERE instrument_key=?", [&key], |r| r.get(0)).optional()?;
            if existing.is_none() {
                let count: i64 = tx.query_row("SELECT COUNT(*) FROM signal_pool", [], |r| r.get(0))?;
                ensure!(count < 50, "监控池最多可以添加 50 只标的。");
            }
            let previous: Option<Vec<String>> = existing.map(|s| serde_json::from_str(&s)).transpose()?;
            let defaults = read_settings(&tx)?.default_periods;
            let effective = if periods.is_empty() { &defaults } else { &periods };
            for period in effective {
                let was_active = previous.as_ref().is_some_and(|p| if p.is_empty() { defaults.contains(period) } else { p.contains(period) });
                if !was_active { tx.execute("DELETE FROM signal_baseline WHERE instrument_key=? AND period=?", params![key, period])?; }
            }
            tx.execute("INSERT INTO signal_pool VALUES (?,?) ON CONFLICT(instrument_key) DO UPDATE SET periods=excluded.periods", params![key, serde_json::to_string(&periods)?])?;
        } else {
            tx.execute("DELETE FROM signal_pool WHERE instrument_key=?", [&key])?;
            tx.execute("DELETE FROM signal_baseline WHERE instrument_key=?", [&key])?;
        }
        tx.commit()?;
        read_pool(conn)
    }).await?;
    monitor.reconfigure();
    Ok(pool)
}

#[tauri::command]
pub(crate) fn signal_scan_now(monitor: State<'_, Arc<Monitor>>) {
    monitor.manual.store(true, Ordering::SeqCst);
    monitor.wake.notify_one();
}

#[tauri::command]
pub(crate) async fn signal_chart_observe(
    input: Observation,
    app: AppHandle,
    monitor: State<'_, Arc<Monitor>>,
) -> Result<(), String> {
    if input.signals.len() > 16_000 {
        return Err("信号序列过长。".into());
    }
    let events = with_database(monitor.path.clone(), move |conn| {
        record(conn, input, "chart", Utc::now().timestamp())
    })
    .await?;
    monitor.publish_events(&app, &events, false);
    if !events.is_empty() {
        signal_delivery::play_audio(&events, false);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn signal_test_channel(
    channel: Channel,
    settings: Channels,
    app: AppHandle,
    monitor: State<'_, Arc<Monitor>>,
) -> Result<(), String> {
    signal_delivery::test(&app, &monitor.client, channel, &settings).await
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct EventFilter {
    search: String,
    sector: String,
    kind: String,
    start: i64,
    end: i64,
    page: u32,
}

impl Default for EventFilter {
    fn default() -> Self {
        Self {
            search: String::new(),
            sector: String::new(),
            kind: String::new(),
            start: 0,
            end: i64::MAX,
            page: 0,
        }
    }
}

#[tauri::command]
pub(crate) async fn signal_events(
    filter: EventFilter,
    monitor: State<'_, Arc<Monitor>>,
) -> Result<Vec<SignalEvent>, String> {
    with_database(monitor.path.clone(), move |conn| {
        let mut statement = conn.prepare(&format!(
            "SELECT {EVENT_COLS} FROM signal_event WHERE triggered_at>0 AND triggered_at BETWEEN ?1 AND ?2
             AND (?3='' OR instr(lower(instrument_key),lower(?3))>0 OR instr(lower(name),lower(?3))>0)
             AND (?4='' OR instr(lower(industry),lower(?4))>0 OR instr(lower(concepts),lower(?4))>0)
             AND (?5='' OR kind=?5) ORDER BY triggered_at DESC,id DESC LIMIT 51 OFFSET ?6"
        ))?;
        Ok(statement.query_map(params![filter.start, filter.end, filter.search.trim(), filter.sector.trim(), filter.kind, i64::from(filter.page) * 50], event_row)?.collect::<rusqlite::Result<_>>()?)
    }).await
}

pub(crate) fn focus(app: &AppHandle, id: Option<i64>) {
    crate::tray::show_and_focus_main_window(app);
    let Some(monitor) = app.try_state::<Arc<Monitor>>() else {
        return;
    };
    if id.is_none() {
        if let Some(event) = monitor.tray_state().1 {
            let _ = app.emit("signal-focus", event);
        }
        return;
    }
    let path = monitor.path.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let event = with_database(path, move |conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {EVENT_COLS} FROM signal_event WHERE triggered_at>0 AND id=?"),
                    [id],
                    event_row,
                )
                .optional()?)
        })
        .await;
        if let Ok(Some(event)) = event {
            let _ = app.emit("signal-focus", event);
        }
    });
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct StatsRow {
    instrument_key: String,
    name: String,
    wins: usize,
    closed: usize,
    open: usize,
    return_percent: f64,
    latest: Option<SignalEvent>,
}

#[derive(Serialize)]
pub(crate) struct Stats {
    total: StatsRow,
    rows: Vec<StatsRow>,
}

fn calculate_stats(events: impl IntoIterator<Item = SignalEvent>, start: i64) -> Stats {
    let mut positions: HashMap<(String, String), VecDeque<(f64, bool)>> = HashMap::new();
    let mut by_stock = BTreeMap::new();
    for event in events {
        if event.signal.price <= 0.0 {
            continue;
        }
        let in_range = event.bar_epoch >= start;
        let pending = positions
            .entry((event.instrument_key.clone(), event.period.clone()))
            .or_default();
        let stats = by_stock
            .entry(event.instrument_key.clone())
            .or_insert_with(|| StatsRow {
                instrument_key: event.instrument_key.clone(),
                name: event.name.clone(),
                ..StatsRow::default()
            });
        if in_range {
            stats.latest = Some(event.clone());
        }
        match event.signal.kind {
            SignalKind::Buy => {
                pending.push_back((event.signal.price, in_range));
                stats.open += usize::from(in_range);
            }
            SignalKind::Sell => {
                if let Some((buy_price, counted_open)) = pending.pop_front() {
                    stats.open -= usize::from(counted_open);
                    if in_range {
                        let profit = (event.signal.price / buy_price - 1.0) * 100.0;
                        stats.closed += 1;
                        stats.wins += usize::from(profit > 0.0);
                        stats.return_percent += profit;
                    }
                }
            }
            _ => {}
        }
    }
    let mut rows: Vec<_> = by_stock
        .into_values()
        .filter(|r| r.closed + r.open > 0)
        .collect();
    rows.sort_by(|a, b| {
        b.return_percent
            .total_cmp(&a.return_percent)
            .then_with(|| a.instrument_key.cmp(&b.instrument_key))
    });
    let mut total = StatsRow::default();
    for row in &rows {
        total.wins += row.wins;
        total.open += row.open;
        total.closed += row.closed;
        total.return_percent += row.return_percent;
    }
    Stats { total, rows }
}

#[tauri::command]
pub(crate) async fn signal_stats(
    start: String,
    end: String,
    monitor: State<'_, Arc<Monitor>>,
) -> Result<Stats, String> {
    let parse = |raw: &str, last| {
        NaiveDate::parse_from_str(raw, "%Y-%m-%d")
            .ok()
            .and_then(|d| {
                d.and_hms_opt(
                    if last { 23 } else { 0 },
                    if last { 59 } else { 0 },
                    if last { 59 } else { 0 },
                )
            })
            .and_then(|d| chrono_tz::Asia::Shanghai.from_local_datetime(&d).single())
            .map(|d| d.timestamp())
            .ok_or("统计日期无效。")
    };
    let (start, end) = (parse(&start, false)?, parse(&end, true)?);
    if end < start {
        return Err("结束日期须晚于开始日期。".into());
    }
    with_database(monitor.path.clone(), move |conn| {
        let mut statement = conn.prepare(&format!(
            "SELECT {EVENT_COLS} FROM signal_event WHERE triggered_at>0 AND kind IN ('buy','sell') AND bar_epoch BETWEEN ? AND ? ORDER BY bar_epoch,id"
        ))?;
        let events = statement.query_map(params![start - 120 * 86400, end], event_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(calculate_stats(events, start))
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::SAMPLE;

    fn signal(time: &str, kind: SignalKind, price: f64) -> ChartSignal {
        ChartSignal {
            time: time.into(),
            kind,
            score: 8,
            maximum: 19,
            reasons: vec!["测试".into()],
            price,
            marker_price: price,
        }
    }

    fn observation(time: &str, signals: Vec<ChartSignal>, adjust: Adjust) -> Observation {
        Observation {
            instrument_key: SAMPLE.storage_key(),
            period: "101".into(),
            source: "fixture".into(),
            timezone: "Asia/Shanghai".into(),
            actual_adjust: adjust,
            requested_adjust: Adjust::Qfq,
            latest: time.into(),
            signals,
            rules: SignalRules::default(),
        }
    }

    #[test]
    fn chart_and_monitor_share_dedup_and_restore_the_baseline_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stock.sqlite3");
        let mut conn = watchlist::open(&path).unwrap();
        let settings = Settings {
            enabled: true,
            chart_sound: true,
            ..Settings::default()
        };
        conn.execute(
            "INSERT INTO signal_config VALUES (1,?)",
            [serde_json::to_string(&settings).unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO signal_pool VALUES (?,'[]')",
            [SAMPLE.storage_key()],
        )
        .unwrap();
        let first = "2026-11-25";
        let next = "2026-11-26";
        let first_obs = || {
            observation(
                first,
                vec![signal(first, SignalKind::Buy, 10.0)],
                Adjust::Qfq,
            )
        };
        assert!(
            record(&mut conn, first_obs(), "monitor", 1)
                .unwrap()
                .is_empty()
        );
        assert!(
            record(&mut conn, first_obs(), "chart", 2)
                .unwrap()
                .is_empty()
        );
        let next_obs =
            |adjust| observation(next, vec![signal(next, SignalKind::Buy, 10.0)], adjust);
        assert!(
            record(&mut conn, next_obs(Adjust::None), "monitor", 3)
                .unwrap()
                .is_empty()
        );
        let events = record(&mut conn, next_obs(Adjust::Qfq), "chart", 4).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].origin, "chart");
        assert_eq!(events[0].delivery, "仅图表提示音");
        drop(conn);
        let mut conn = watchlist::open(&path).unwrap();
        assert!(read_settings(&conn).unwrap().enabled);
        assert_eq!(read_pool(&conn).unwrap().len(), 1);
        assert!(
            record(&mut conn, next_obs(Adjust::Qfq), "monitor", 5)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM signal_event", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn statistics_use_fifo_per_period_and_resolve_a_buy_from_before_the_range() {
        let event = |id, epoch, kind, price, period: &str| SignalEvent {
            id,
            instrument_key: SAMPLE.storage_key(),
            name: String::new(),
            period: period.into(),
            period_label: String::new(),
            signal: signal("2026-11-26", kind, price),
            triggered_at: epoch,
            bar_epoch: epoch,
            mode: SignalMode::Score,
            origin: "fixture".into(),
            source: String::new(),
            industry: String::new(),
            concepts: String::new(),
            delivery: String::new(),
        };
        let events = [
            event(1, 10, SignalKind::Buy, 100.0, "101"),
            event(2, 11, SignalKind::Buy, 11.0, "101"),
            event(3, 12, SignalKind::Buy, 50.0, "5"),
            event(4, 13, SignalKind::Sell, 125.0, "101"),
            event(5, 14, SignalKind::TemaSell, 45.0, "5"),
        ];
        let result = calculate_stats(events, 11);
        assert_eq!(
            (result.total.closed, result.total.wins, result.total.open),
            (1, 1, 2)
        );
        assert_eq!(result.total.return_percent, 25.0);
    }
}
