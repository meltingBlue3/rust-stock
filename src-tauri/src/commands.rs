use std::{
    borrow::Cow,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{Notify, watch};

use crate::{
    alerts::{self, AlertEvent, AlertRuleType, CreateAlertInput, PriceAlert},
    fund::{
        self, Fund, FundEstimate, FundValuation, RankingFundType, RankingMarket, RankingPage,
        RankingSort,
    },
    fund_flow::{
        self, BoardType, Constituents, SectorPoint, SectorRank, StockRank, StockSort,
        StockTrendPoint,
    },
    fund_kline::{self, FundPeriod, FundSeries, HistoryPage},
    instrument::{Instrument, SAMPLE},
    kline::{KlineCutoff, KlinePeriod, resolve_effective_adjust},
    kline_router::KlineRouter,
    market_board::{self, BoardView, MarketBoard, MarketSnapshot, RefreshMode},
    tdx_mac::{self, Adjust, DailyKLinePage},
    tencent::{self, Quote},
    ticks::{TickBundle, TickRouter},
    timeshare::{TimeshareBundle, TimeshareQuoteHint, TimeshareRouter},
    tray,
    watchlist::{self, WatchItem, with_database},
};

pub(crate) struct AppState {
    pub database_path: PathBuf,
    pub quote_client: reqwest::Client,
    pub fund_client: reqwest::Client,
    pub kline_router: Arc<KlineRouter>,
    pub timeshare_router: Arc<TimeshareRouter>,
    pub tick_router: Arc<TickRouter>,
    pub shutdown_tx: watch::Sender<bool>,
    pub monitor_wake: Arc<Notify>,
    pub allow_exit: Arc<AtomicBool>,
    pub latest_alert_event: Arc<Mutex<Option<AlertEvent>>>,
}

#[tauri::command]
pub(crate) async fn market_snapshot_refresh(
    mode: RefreshMode,
    board: State<'_, Arc<MarketBoard>>,
) -> Result<BoardView<Vec<MarketSnapshot>>, String> {
    board.market_refresh(mode).await
}

#[tauri::command]
pub(crate) async fn market_snapshot_by_date(
    date: String,
    board: State<'_, Arc<MarketBoard>>,
) -> Result<BoardView<Vec<MarketSnapshot>>, String> {
    board.market_by_date(date).await
}

#[tauri::command]
pub(crate) async fn market_snapshot_dates(
    board: State<'_, Arc<MarketBoard>>,
) -> Result<Vec<String>, String> {
    board.market_dates().await
}

#[tauri::command]
pub(crate) async fn sector_fund_flow_refresh(
    board_type: BoardType,
    mode: RefreshMode,
    board: State<'_, Arc<MarketBoard>>,
) -> Result<BoardView<Option<SectorRank>>, String> {
    board.sector_refresh(board_type, mode).await
}

#[tauri::command]
pub(crate) async fn sector_fund_flow_rank(
    board_type: BoardType,
    date: String,
    board: State<'_, Arc<MarketBoard>>,
) -> Result<BoardView<Option<SectorRank>>, String> {
    board.sector_rank(board_type, date).await
}

#[tauri::command]
pub(crate) async fn sector_fund_flow_trend(
    board_type: BoardType,
    date: String,
    codes: Vec<String>,
    state: State<'_, AppState>,
) -> Result<Vec<SectorPoint>, String> {
    market_board::parse_date(&date)?;
    with_database(state.database_path.clone(), move |conn| {
        fund_flow::sector_trend(conn, board_type, &date, &codes)
    })
    .await
}

#[tauri::command]
pub(crate) async fn sector_constituents(
    code: String,
    board: State<'_, Arc<MarketBoard>>,
) -> Result<Constituents, String> {
    fund_flow::constituents(&board.client, &code)
        .await
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub(crate) async fn stock_money_rank(
    sort: StockSort,
    board: State<'_, Arc<MarketBoard>>,
) -> Result<StockRank, String> {
    fund_flow::stock_rank(&board.client, sort)
        .await
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub(crate) async fn stock_money_trend(
    input: String,
    board: State<'_, Arc<MarketBoard>>,
) -> Result<Vec<StockTrendPoint>, String> {
    fund_flow::stock_trend(&board.client, &input)
        .await
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub(crate) fn market_snapshot_index(code: String) -> Result<Instrument, String> {
    market_board::index_instrument(&code).ok_or_else(|| format!("无法识别指数 {code}"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Workspace {
    instrument: Instrument,
    watchlist: Vec<WatchItem>,
    alerts: Vec<PriceAlert>,
    recent_events: Vec<AlertEvent>,
    allow_after_hours_alerts: bool,
}

#[derive(Serialize)]
pub(crate) struct FollowResult {
    quote: Quote,
    watchlist: Vec<WatchItem>,
}

struct KlineBefore<'a> {
    time: &'a str,
    timezone: Option<&'a str>,
}

fn resolve_kline_params(
    input: &str,
    period: Option<&str>,
    adjust: Option<Adjust>,
    limit: Option<usize>,
    before: Option<KlineBefore<'_>>,
) -> Result<(Instrument, KlinePeriod, Adjust, usize, Option<KlineCutoff>), String> {
    let instrument = Instrument::lookup(input)?;
    let resolved_period = match period.map(str::trim).filter(|value| !value.is_empty()) {
        Some(raw) => KlinePeriod::parse(raw)?,
        None => KlinePeriod::Day,
    };
    let effective_adjust = resolve_effective_adjust(&instrument, resolved_period, adjust);
    let cutoff = before
        .filter(|before| !before.time.trim().is_empty())
        .map(|before| {
            let cutoff = KlineCutoff::parse(before.time, resolved_period)?;
            match before.timezone {
                Some(timezone) => cutoff.with_timezone(timezone),
                None => Ok(cutoff),
            }
        })
        .transpose()?;
    let effective_limit = match cutoff {
        Some(_) => limit.unwrap_or(tdx_mac::DEFAULT_PAGE_LIMIT),
        None => limit.unwrap_or(resolved_period.default_initial_limit()),
    };
    if effective_limit == 0 {
        return Err("请求条数必须大于 0。".to_string());
    }
    Ok((
        instrument,
        resolved_period,
        effective_adjust,
        effective_limit,
        cutoff,
    ))
}

async fn fetch_kline_routed(
    input: &str,
    period: Option<&str>,
    adjust: Option<Adjust>,
    limit: Option<usize>,
    before: Option<KlineBefore<'_>>,
    source: Option<&str>,
    router: &KlineRouter,
) -> Result<DailyKLinePage, String> {
    let (instrument, resolved_period, effective_adjust, effective_limit, cutoff) =
        resolve_kline_params(input, period, adjust, limit, before)?;
    let mut page = router
        .fetch(
            &instrument,
            resolved_period,
            effective_adjust,
            effective_limit,
            cutoff,
            source,
        )
        .await?;
    if page.name.is_empty() {
        page.name = instrument.name.to_string();
    }
    if page.instrument_key.is_empty() {
        page.instrument_key = instrument.storage_key();
    }
    Ok(page)
}

async fn fetch_daily_kline_routed(
    input: &str,
    adjust: Option<Adjust>,
    limit: Option<usize>,
    before: Option<&str>,
    source: Option<&str>,
    router: &KlineRouter,
) -> Result<DailyKLinePage, String> {
    let before = before.map(|time| KlineBefore {
        time,
        timezone: None,
    });
    fetch_kline_routed(input, Some("101"), adjust, limit, before, source, router).await
}

fn refresh_tray_from_alerts(
    app: &AppHandle,
    alerts: &[PriceAlert],
    latest_event_lock: &Arc<Mutex<Option<AlertEvent>>>,
) {
    let enabled_count = alerts.iter().filter(|a| a.enabled).count();
    let latest = latest_event_lock.lock().ok().and_then(|g| g.clone());
    tray::refresh_tray(app, enabled_count, latest.as_ref());
}

fn initial_workspace_instrument(watchlist: &[WatchItem]) -> Instrument {
    watchlist
        .iter()
        .find_map(|item| {
            let mut instrument = item.instrument()?;
            let saved_name = item.name.trim();
            if !saved_name.is_empty() {
                instrument.name = Cow::Owned(saved_name.to_owned());
            }
            Some(instrument)
        })
        .unwrap_or_else(|| SAMPLE.clone())
}

fn load_workspace(connection: &Connection) -> anyhow::Result<Workspace> {
    let watchlist = watchlist::list(connection)?;
    let alerts = alerts::list_alerts(connection)?;
    let recent_events = alerts::list_recent_events(connection, 20)?;
    let allow_after_hours_alerts = alerts::get_allow_after_hours(connection)?;
    let instrument = initial_workspace_instrument(&watchlist);
    Ok(Workspace {
        instrument,
        watchlist,
        alerts,
        recent_events,
        allow_after_hours_alerts,
    })
}

#[tauri::command]
pub(crate) async fn open_workspace(state: State<'_, AppState>) -> Result<Workspace, String> {
    let workspace = with_database(state.database_path.clone(), |connection| {
        load_workspace(connection)
    })
    .await?;

    state.monitor_wake.notify_one();

    Ok(workspace)
}

#[tauri::command]
pub(crate) fn search_instruments(
    query: String,
    markets: Option<Vec<String>>,
    kinds: Option<Vec<String>>,
    limit: Option<usize>,
) -> Vec<Instrument> {
    Instrument::search_filtered(
        &query,
        markets.as_deref(),
        kinds.as_deref(),
        limit.unwrap_or(12).clamp(1, 50),
    )
}

#[tauri::command]
pub(crate) async fn quote_stock(
    input: String,
    state: State<'_, AppState>,
) -> Result<Quote, String> {
    let instrument = Instrument::lookup(&input)?;
    tencent::fetch_any(&state.quote_client, &instrument).await
}

#[tauri::command]
pub(crate) async fn quote_batch(
    inputs: Vec<String>,
    state: State<'_, AppState>,
) -> Result<Vec<Quote>, String> {
    let mut instruments = Vec::with_capacity(inputs.len());
    for raw in inputs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        instruments.push(Instrument::lookup(trimmed)?);
    }
    if instruments.is_empty() {
        return Ok(Vec::new());
    }
    tencent::fetch_any_batch_detailed(&state.quote_client, &instruments)
        .await
        .map(|batch| batch.quotes)
}

#[tauri::command]
pub(crate) async fn daily_kline(
    input: String,
    adjust: Option<Adjust>,
    limit: Option<usize>,
    before: Option<String>,
    source: Option<String>,
    state: State<'_, AppState>,
) -> Result<DailyKLinePage, String> {
    fetch_daily_kline_routed(
        &input,
        adjust,
        limit,
        before.as_deref(),
        source.as_deref(),
        &state.kline_router,
    )
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn kline_page(
    input: String,
    period: Option<String>,
    adjust: Option<Adjust>,
    limit: Option<usize>,
    before: Option<String>,
    before_timezone: Option<String>,
    source: Option<String>,
    state: State<'_, AppState>,
) -> Result<DailyKLinePage, String> {
    fetch_kline_routed(
        &input,
        period.as_deref(),
        adjust,
        limit,
        before.as_deref().map(|time| KlineBefore {
            time,
            timezone: before_timezone.as_deref(),
        }),
        source.as_deref(),
        &state.kline_router,
    )
    .await
}

fn parse_optional_trade_date(raw: Option<&str>) -> Result<Option<chrono::NaiveDate>, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    tdx_mac::parse_cutoff_date(trimmed)
        .map(Some)
        .map_err(|_| format!("无效的交易日期「{trimmed}」，请使用 YYYY-MM-DD 格式。"))
}

pub(crate) async fn cached_holidays(
    state: &AppState,
    instrument: &Instrument,
) -> Option<std::collections::HashSet<chrono::NaiveDate>> {
    let kind =
        alerts::MarketSessionKind::from_instrument_parts(&instrument.market, &instrument.symbol)?;
    with_database(state.database_path.clone(), move |conn| {
        alerts::cached_market_holidays(conn, kind, chrono::Utc::now().timestamp())
    })
    .await
    .ok()
}

#[tauri::command]
pub(crate) async fn timeshare_series(
    input: String,
    trade_date: Option<String>,
    days: Option<u8>,
    quote_hint: Option<TimeshareQuoteHint>,
    state: State<'_, AppState>,
) -> Result<TimeshareBundle, String> {
    let instrument = Instrument::lookup(&input)?;
    let parsed_date = parse_optional_trade_date(trade_date.as_deref())?;
    let eff_days = days.unwrap_or(1).clamp(1, 5);
    let holidays = if parsed_date.is_none() || eff_days > 1 {
        cached_holidays(&state, &instrument).await
    } else {
        None
    };
    state
        .timeshare_router
        .fetch(
            &instrument,
            parsed_date,
            eff_days,
            quote_hint,
            holidays.as_ref(),
        )
        .await
}

#[tauri::command]
pub(crate) async fn tick_transactions(
    input: String,
    trade_date: Option<String>,
    days: Option<u8>,
    skip_cache: Option<bool>,
    explicit_dates: Option<Vec<String>>,
    state: State<'_, AppState>,
) -> Result<TickBundle, String> {
    let instrument = Instrument::lookup(&input)?;
    let parsed_date = parse_optional_trade_date(trade_date.as_deref())?;
    let eff_days = days.unwrap_or(1).clamp(1, 5);
    let parsed_explicit = explicit_dates
        .map(|list| {
            list.iter()
                .map(|date| {
                    parse_optional_trade_date(Some(date))?
                        .ok_or_else(|| "分笔交易日不能为空。".to_string())
                })
                .collect::<Result<Vec<_>, String>>()
        })
        .transpose()?;
    let holidays = if parsed_explicit.is_none() && eff_days > 1 {
        cached_holidays(&state, &instrument).await
    } else {
        None
    };
    state
        .tick_router
        .fetch_with_cache(
            &state.database_path,
            &instrument,
            parsed_date,
            eff_days,
            skip_cache.unwrap_or(false),
            parsed_explicit.as_deref(),
            holidays.as_ref(),
        )
        .await
}

#[tauri::command]
pub(crate) async fn search_funds(
    query: String,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<Vec<Fund>, String> {
    fund::search(&state.fund_client, &query, limit.unwrap_or(12)).await
}

#[tauri::command]
pub(crate) async fn fund_ranking(
    market: RankingMarket,
    filter: Option<RankingFundType>,
    sort: RankingSort,
    ascending: Option<bool>,
    page: Option<usize>,
    size: Option<usize>,
    state: State<'_, AppState>,
) -> Result<RankingPage, String> {
    fund::ranking(
        &state.fund_client,
        market,
        filter,
        sort,
        ascending.unwrap_or(false),
        page.unwrap_or(1),
        size.unwrap_or(20),
    )
    .await
}

#[tauri::command]
pub(crate) async fn fund_estimated_nav(
    code: String,
    published_through: Option<chrono::NaiveDate>,
    state: State<'_, AppState>,
) -> Result<Option<FundEstimate>, String> {
    fund::estimated_nav(&state.fund_client, &code, published_through).await
}

#[tauri::command]
pub(crate) async fn fund_exchange_quote(
    code: String,
    state: State<'_, AppState>,
) -> Result<FundValuation, String> {
    fund::exchange_quote(&state.fund_client, &code).await
}

#[tauri::command]
pub(crate) async fn fund_kline(
    code: String,
    period: FundPeriod,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<FundSeries, String> {
    fund_kline::series(&state.fund_client, &code, period, limit.unwrap_or(30)).await
}

#[tauri::command]
pub(crate) async fn fund_history_nav(
    code: String,
    before: Option<chrono::NaiveDate>,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<HistoryPage, String> {
    fund_kline::history(&state.fund_client, &code, before, limit.unwrap_or(15)).await
}

#[tauri::command]
pub(crate) async fn list_followed_funds(state: State<'_, AppState>) -> Result<Vec<Fund>, String> {
    with_database(state.database_path.clone(), |connection| {
        Ok(fund::list(connection)?)
    })
    .await
}

#[tauri::command]
pub(crate) async fn follow_fund(
    code: String,
    name: String,
    fund_type: String,
    state: State<'_, AppState>,
) -> Result<Vec<Fund>, String> {
    let fund = Fund::new(&code, &name, &fund_type)?;
    if fund.name.is_empty() {
        return Err("基金名称不能为空。".into());
    }
    with_database(state.database_path.clone(), move |connection| {
        let transaction = connection.transaction()?;
        fund::follow(&transaction, &fund)?;
        let funds = fund::list(&transaction)?;
        transaction.commit()?;
        Ok(funds)
    })
    .await
}

#[tauri::command]
pub(crate) async fn unfollow_fund(
    code: String,
    state: State<'_, AppState>,
) -> Result<Vec<Fund>, String> {
    let code = fund::validated_code(&code)?.to_owned();
    with_database(state.database_path.clone(), move |connection| {
        let transaction = connection.transaction()?;
        fund::unfollow(&transaction, &code)?;
        let funds = fund::list(&transaction)?;
        transaction.commit()?;
        Ok(funds)
    })
    .await
}

#[tauri::command]
pub(crate) async fn follow_stock(
    input: String,
    state: State<'_, AppState>,
) -> Result<FollowResult, String> {
    let instrument = Instrument::lookup(&input)?;
    let quote = tencent::fetch_any(&state.quote_client, &instrument).await?;
    let name = quote.name.clone();
    let watchlist = with_database(state.database_path.clone(), move |connection| {
        watchlist::update(connection, |tx| watchlist::add(tx, &instrument, &name))
    })
    .await?;
    state.monitor_wake.notify_one();
    Ok(FollowResult { quote, watchlist })
}

#[tauri::command]
pub(crate) async fn unfollow_stock(
    input: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<WatchItem>, String> {
    let instrument = Instrument::lookup(&input)?;
    let (watchlist, alerts) = with_database(state.database_path.clone(), move |connection| {
        let watchlist = watchlist::update(connection, |tx| watchlist::remove(tx, &instrument))?;
        Ok((watchlist, alerts::list_alerts(connection)?))
    })
    .await?;
    refresh_tray_from_alerts(&app, &alerts, &state.latest_alert_event);
    state.monitor_wake.notify_one();
    Ok(watchlist)
}

#[tauri::command]
pub(crate) async fn list_alerts(state: State<'_, AppState>) -> Result<Vec<PriceAlert>, String> {
    with_database(state.database_path.clone(), |connection| {
        alerts::list_alerts(connection)
    })
    .await
}

#[tauri::command]
pub(crate) async fn create_alert(
    input: String,
    rule_type: AlertRuleType,
    threshold: f64,
    cooldown_seconds: Option<i64>,
    once_per_day: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<PriceAlert>, String> {
    let instrument = Instrument::lookup(&input)?;
    let name = instrument.name.to_string();
    let create_input = CreateAlertInput {
        instrument,
        name,
        rule_type,
        threshold,
        cooldown_seconds: cooldown_seconds.unwrap_or(alerts::DEFAULT_COOLDOWN_SECONDS),
        once_per_day: once_per_day.unwrap_or(false),
    };
    let alerts = with_database(state.database_path.clone(), move |connection| {
        alerts::create_alert(connection, create_input)
    })
    .await?;

    refresh_tray_from_alerts(&app, &alerts, &state.latest_alert_event);
    state.monitor_wake.notify_one();
    Ok(alerts)
}

#[tauri::command]
pub(crate) async fn toggle_alert(
    id: i64,
    enabled: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<PriceAlert>, String> {
    let alerts = with_database(state.database_path.clone(), move |connection| {
        alerts::toggle_alert(connection, id, enabled)
    })
    .await?;
    refresh_tray_from_alerts(&app, &alerts, &state.latest_alert_event);
    state.monitor_wake.notify_one();
    Ok(alerts)
}

#[tauri::command]
pub(crate) async fn delete_alert(
    id: i64,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<PriceAlert>, String> {
    let alerts = with_database(state.database_path.clone(), move |connection| {
        alerts::delete_alert(connection, id)
    })
    .await?;
    refresh_tray_from_alerts(&app, &alerts, &state.latest_alert_event);
    state.monitor_wake.notify_one();
    Ok(alerts)
}

#[tauri::command]
pub(crate) async fn acknowledge_alert_event(
    event_id: i64,
    state: State<'_, AppState>,
) -> Result<Vec<AlertEvent>, String> {
    with_database(state.database_path.clone(), move |connection| {
        alerts::acknowledge_event(connection, event_id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn set_after_hours_alerts(
    enabled: bool,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    let value = with_database(state.database_path.clone(), move |connection| {
        alerts::set_allow_after_hours(connection, enabled)
    })
    .await?;
    state.monitor_wake.notify_one();
    Ok(value)
}

#[tauri::command]
pub(crate) async fn send_test_alert_notification(
    input: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AlertEvent, String> {
    let instrument = Instrument::lookup(&input)?;
    let quote = tencent::fetch_any(&state.quote_client, &instrument)
        .await
        .ok();
    let now_bj = alerts::beijing_now();

    let (event, enabled_count) = with_database(state.database_path.clone(), move |connection| {
        let event = alerts::record_test_event(connection, &instrument, quote.as_ref(), now_bj)?;
        let enabled_count = alerts::list_enabled_alerts(connection)?.len();
        Ok((event, enabled_count))
    })
    .await?;

    if let Ok(mut guard) = state.latest_alert_event.lock() {
        *guard = Some(event.clone());
    }
    let _ = app.emit("alert-triggered", &event);
    tray::send_alert_notification(&app, &event);
    tray::refresh_tray(&app, enabled_count, Some(&event));
    Ok(event)
}

#[tauri::command]
pub(crate) fn hide_to_tray(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window
            .hide()
            .map_err(|error| format!("无法隐藏主窗口至托盘（{error}）。"))?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn confirm_quit(app: AppHandle) {
    tray::shutdown_and_exit(&app);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

    use super::*;
    use crate::{
        kline_router::{DailyKlineSource, SourceFuture},
        tdx_mac::{MacClientConfig, Market},
    };

    const QFQ_START0_FRAME: &[u8] =
        include_bytes!("../tests/fixtures/mac-sz002241-daily-qfq-start0.frame.bin");
    const QFQ_START699_FRAME: &[u8] =
        include_bytes!("../tests/fixtures/mac-sz002241-daily-qfq-start699.frame.bin");
    const NONE_START699_FRAME: &[u8] =
        include_bytes!("../tests/fixtures/mac-sz002241-daily-none-start699.frame.bin");

    fn build_empty_mac_frame(start: u32) -> Vec<u8> {
        let mut payload = vec![0u8; 33];
        payload[0..2].copy_from_slice(&0u16.to_le_bytes()); // SZ
        payload[2..8].copy_from_slice(b"002241");
        payload[24] = 4; // Daily
        payload[27..29].copy_from_slice(&0u16.to_le_bytes()); // raw_count = 0
        payload[29..33].copy_from_slice(&start.to_le_bytes());

        let mut frame = vec![0u8; 16 + payload.len()];
        frame[10..12].copy_from_slice(&0x122eu16.to_le_bytes());
        let len = payload.len() as u16;
        frame[12..14].copy_from_slice(&len.to_le_bytes());
        frame[14..16].copy_from_slice(&len.to_le_bytes());
        frame[16..].copy_from_slice(&payload);
        frame
    }

    fn spawn_fixture_mac_stream() -> DuplexStream {
        let (client, mut server) = tokio::io::duplex(65_536);
        tokio::spawn(async move {
            let mut req = [0u8; 58];
            while server.read_exact(&mut req).await.is_ok() {
                let start = u32::from_le_bytes([req[40], req[41], req[42], req[43]]);
                let adjust = u16::from_le_bytes([req[46], req[47]]);
                let response: Vec<u8> = match (adjust, start) {
                    (1, 0) => QFQ_START0_FRAME.to_vec(),
                    (1, 699) => QFQ_START699_FRAME.to_vec(),
                    (0, 699) => NONE_START699_FRAME.to_vec(),
                    _ => build_empty_mac_frame(start),
                };
                if server.write_all(&response).await.is_err() {
                    break;
                }
            }
        });
        client
    }

    struct FixtureMacSource {
        config: MacClientConfig,
    }

    impl DailyKlineSource for FixtureMacSource {
        fn id(&self) -> &'static str {
            tdx_mac::SOURCE_ID
        }

        fn label(&self) -> &'static str {
            tdx_mac::SOURCE_LABEL
        }

        fn fetch<'a>(
            &'a self,
            instrument: &'a Instrument,
            period: KlinePeriod,
            adjust: Adjust,
            limit: usize,
            before: Option<KlineCutoff>,
        ) -> SourceFuture<'a> {
            Box::pin(async move {
                let market =
                    Market::from_code(instrument.market.as_ref()).map_err(|e| e.to_string())?;
                tdx_mac::fetch_kline_with_connector(
                    market,
                    instrument.symbol.as_ref(),
                    instrument.storage_key(),
                    period,
                    limit,
                    before,
                    adjust,
                    &self.config,
                    |_addr| async move { Ok(spawn_fixture_mac_stream()) },
                )
                .await
                .map_err(|e| e.to_string())
            })
        }
    }

    #[tokio::test]
    async fn daily_kline_command_serves_recent_and_earlier_pages_and_exhaustion() {
        let mock_host = "mock-tdx-mac:7709".to_string();
        let config = MacClientConfig {
            hosts: vec![mock_host.clone()],
            probe_timeout: Duration::from_secs(1),
            io_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_secs(3),
        };
        let router = KlineRouter::new(vec![Box::new(FixtureMacSource { config })]);

        let page1 = fetch_daily_kline_routed("gegf", None, None, Some("   "), None, &router)
            .await
            .unwrap();
        assert_eq!(page1.code, "002241.SZ");
        assert_eq!(page1.name, "歌尔股份");
        assert_eq!(page1.source, "tdx-mac");
        assert_eq!(page1.source_label, "通达信 MAC");
        assert_eq!(page1.host.as_deref(), Some(mock_host.as_str()));
        assert_eq!(page1.period, "101");
        assert_eq!(page1.requested_adjust, Adjust::Qfq);
        assert_eq!(page1.actual_adjust, Adjust::Qfq);
        assert_eq!(page1.bars.len(), 800);
        assert_eq!(page1.oldest_trading_date.as_deref(), Some("2023-08-08"));
        assert_eq!(page1.latest_trading_date.as_deref(), Some("2026-11-26"));
        assert_eq!(page1.next_before_date.as_deref(), Some("2023-08-07"));
        assert!(page1.has_more);

        let page2 = fetch_daily_kline_routed(
            "002241.SZ",
            Some(Adjust::Qfq),
            None,
            page1.next_before_date.as_deref(),
            None,
            &router,
        )
        .await
        .unwrap();
        assert_eq!(page2.bars.len(), 400);
        assert_eq!(page2.oldest_trading_date.as_deref(), Some("2021-12-14"));
        assert_eq!(page2.latest_trading_date.as_deref(), Some("2023-08-07"));
        assert!(page2.has_more);
        assert!(page2.bars.last().unwrap().trading_date < page1.bars.first().unwrap().trading_date);

        let exhausted = fetch_daily_kline_routed(
            "sz002241",
            Some(Adjust::Qfq),
            Some(400),
            Some("2020-01-01"),
            None,
            &router,
        )
        .await
        .unwrap();
        assert_eq!(exhausted.code, "002241.SZ");
        assert_eq!(exhausted.name, "歌尔股份");
        assert!(exhausted.bars.is_empty());
        assert!(!exhausted.has_more);
        assert_eq!(exhausted.next_before_date, None);
    }

    #[tokio::test]
    async fn daily_kline_command_validates_instrument_and_parameters() {
        let router = KlineRouter::new(vec![]);

        let (inst, period, adj, limit, _) =
            resolve_kline_params("600519.SH", None, None, None, None).unwrap();
        assert_eq!(inst.symbol, "600519");
        assert_eq!(inst.market, "SH");
        assert_eq!(period, KlinePeriod::Day);
        assert_eq!(adj, Adjust::Qfq);
        assert_eq!(limit, 800);

        // Minute period locks adjust to None and uses minute initial limit
        let (_, p5, adj5, lim5, cut5) = resolve_kline_params(
            "002241.SZ",
            Some("5"),
            Some(Adjust::Qfq),
            None,
            Some(KlineBefore {
                time: "20261127143000",
                timezone: Some("Asia/Shanghai"),
            }),
        )
        .unwrap();
        assert_eq!(p5, KlinePeriod::Min5);
        assert_eq!(adj5, Adjust::None);
        assert_eq!(lim5, 400);
        assert_eq!(cut5.unwrap().eastmoney_end_param(), "20261127143000");

        // ETFs and SH/SZ/BJ indices are locked to unadjusted (`none`)
        let (etf, _, etf_adj, _, _) =
            resolve_kline_params("510300.SH", Some("101"), Some(Adjust::Qfq), None, None).unwrap();
        assert_eq!(etf.kind, "etf");
        assert_eq!(etf_adj, Adjust::None);

        let (idx, _, idx_adj, _, _) =
            resolve_kline_params("000001.SH", Some("101"), Some(Adjust::Qfq), None, None).unwrap();
        assert_eq!(idx.kind, "index");
        assert_eq!(idx_adj, Adjust::None);

        // HK / US / CSI default to None on daily+ but allow explicit Qfq request (for EastMoney)
        let (hk, _, hk_def, _, _) =
            resolve_kline_params("00700.HK", Some("101"), None, None, None).unwrap();
        assert_eq!(hk.market, "HK");
        assert_eq!(hk_def, Adjust::None);
        let (_, _, hk_qfq, _, _) =
            resolve_kline_params("00700.HK", Some("101"), Some(Adjust::Qfq), None, None).unwrap();
        assert_eq!(hk_qfq, Adjust::Qfq);

        // Empty router returns clean unavailable error for HK (never falls into MAC main)
        let hk_err = fetch_kline_routed("00700.HK", Some("101"), None, None, None, None, &router)
            .await
            .unwrap_err();
        assert!(hk_err.contains("不可用"));

        let bad_period = fetch_kline_routed("002241", Some("999"), None, None, None, None, &router)
            .await
            .unwrap_err();
        assert!(bad_period.contains("不支持的 K 线周期"));

        let bad_date =
            fetch_daily_kline_routed("002241", None, None, Some("not-a-date"), None, &router)
                .await
                .unwrap_err();
        assert!(bad_date.contains("无效的截止日期"));

        let zero_limit = fetch_daily_kline_routed("002241", None, Some(0), None, None, &router)
            .await
            .unwrap_err();
        assert!(zero_limit.contains("大于 0"));

        // Phase 3C trade_date parsing & index tick guard
        assert_eq!(parse_optional_trade_date(None).unwrap(), None);
        assert_eq!(parse_optional_trade_date(Some("  ")).unwrap(), None);
        assert_eq!(
            parse_optional_trade_date(Some("2026-11-26"))
                .unwrap()
                .unwrap()
                .format("%Y-%m-%d")
                .to_string(),
            "2026-11-26"
        );
        assert!(parse_optional_trade_date(Some("invalid")).is_err());
    }

    #[test]
    fn open_workspace_prefers_first_watchlist_item_and_falls_back_to_sample() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("stock.sqlite3");
        let mut conn = watchlist::open(&db_path).unwrap();

        // Empty watchlist keeps SAMPLE (002241.SZ 歌尔股份) as the starter stock.
        let empty = load_workspace(&conn).unwrap();
        assert_eq!(empty.instrument.storage_key(), SAMPLE.storage_key());
        assert!(empty.watchlist.is_empty());

        // Non-empty watchlist opens the first watchlist item in sort_order, not SAMPLE.
        let cmb = Instrument::lookup("600036.SH").unwrap();
        let nvda = Instrument::lookup("NVDA.US").unwrap();
        let sse = Instrument::lookup("SH:index:000001").unwrap();
        watchlist::update(&mut conn, |tx| {
            watchlist::add(tx, &cmb, "招商银行")?;
            watchlist::add(tx, &nvda, "英伟达")?;
            watchlist::add(tx, &sse, "上证指数")
        })
        .unwrap();

        let populated = load_workspace(&conn).unwrap();
        assert_eq!(populated.instrument.storage_key(), "SH:stock:600036");
        assert_eq!(populated.instrument.name, "招商银行");
        assert_eq!(populated.instrument.industry, "银行");
        assert_eq!(populated.watchlist.len(), 3);

        // Reordering via sort_order updates the initial instrument and preserves saved watchlist name.
        conn.execute(
            "UPDATE watchlist SET sort_order = 0 WHERE market = 'US' AND symbol = 'NVDA' AND removed_at IS NULL",
            [],
        )
        .unwrap();
        let reordered = load_workspace(&conn).unwrap();
        assert_eq!(reordered.instrument.storage_key(), "US:stock:NVDA");
        assert_eq!(reordered.instrument.name, "英伟达");
        assert_eq!(reordered.instrument.currency, "USD");
        assert_eq!(reordered.instrument.industry, "NASDAQ");

        // Unresolvable rows are skipped in favor of the next valid watchlist item (including indices).
        conn.execute(
            "INSERT INTO watchlist (market, kind, symbol, name, sort_order) VALUES ('XX', 'stock', 'INVALID', '无效标的', -1)",
            [],
        )
        .unwrap();
        watchlist::update(&mut conn, |tx| {
            watchlist::remove(tx, &nvda)?;
            watchlist::remove(tx, &cmb)
        })
        .unwrap();
        let skipped_invalid = load_workspace(&conn).unwrap();
        assert_eq!(skipped_invalid.instrument.storage_key(), "SH:index:000001");
        assert_eq!(skipped_invalid.instrument.name, "上证指数");

        // Removing all resolvable items falls back cleanly to SAMPLE.
        watchlist::update(&mut conn, |tx| watchlist::remove(tx, &sse)).unwrap();
        let fallback = load_workspace(&conn).unwrap();
        assert_eq!(fallback.instrument.storage_key(), SAMPLE.storage_key());
    }
}
