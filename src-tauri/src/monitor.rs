use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::Utc;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{Notify, watch};

use crate::{
    alerts::{
        self, AlertEvent, AllMarketSessions, HolidayCache, MarketHolidayFlags, MarketSessionKind,
    },
    instrument::Instrument,
    tencent::{self, Quote},
    tray, watchlist,
};

const POLL_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotesUpdatedEvent {
    pub quotes: Vec<Quote>,
    pub requested_keys: Vec<String>,
    pub missing_keys: Vec<String>,
    pub partial_error: Option<String>,
    pub fetched_at: String,
    pub started_at: i64,
    pub trading_session: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotesRefreshErrorEvent {
    pub error: String,
    pub requested_keys: Vec<String>,
    pub started_at: i64,
}

struct MonitorSnapshot {
    instruments: Vec<Instrument>,
    enabled_alerts: Vec<alerts::PriceAlert>,
    allow_after_hours: bool,
}

async fn load_monitor_snapshot(database_path: PathBuf) -> Result<MonitorSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = watchlist::open(&database_path)?;
        let watch_items = watchlist::list(&conn)?;
        let enabled_alerts = alerts::list_enabled_alerts(&conn)?;
        let allow_after_hours = alerts::get_allow_after_hours(&conn)?;

        let mut instruments = Vec::new();
        let mut seen = HashSet::new();
        for item in &watch_items {
            if let Some(inst) = item.instrument()
                && seen.insert(inst.storage_key())
            {
                instruments.push(inst);
            }
        }
        for alert in &enabled_alerts {
            if let Some(inst) = alert.instrument()
                && seen.insert(inst.storage_key())
            {
                instruments.push(inst);
            }
        }

        Ok::<MonitorSnapshot, anyhow::Error>(MonitorSnapshot {
            instruments,
            enabled_alerts,
            allow_after_hours,
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

fn any_watched_market_open(instruments: &[Instrument], sessions: &AllMarketSessions) -> bool {
    instruments.iter().any(|inst| {
        match MarketSessionKind::from_instrument_parts(inst.market.as_ref(), inst.symbol.as_ref()) {
            Some(MarketSessionKind::Cn) => sessions.cn.is_trading,
            Some(MarketSessionKind::Hk) => sessions.hk.is_trading,
            Some(MarketSessionKind::Us) => sessions.us.is_trading,
            None => false,
        }
    })
}

fn spawn_market_clock(
    app: AppHandle,
    database_path: PathBuf,
    quote_client: reqwest::Client,
    mut shutdown: watch::Receiver<bool>,
) -> watch::Receiver<Option<MarketHolidayFlags>> {
    let (send_holidays, holidays) = watch::channel(None);
    tauri::async_runtime::spawn(async move {
        let calendar = HolidayCache::new();
        let mut interval = tokio::time::interval(POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = interval.tick() => {}
            }
            let now = Utc::now();
            let flags = calendar
                .resolve_all_holidays(&quote_client, Some(&database_path), now)
                .await;
            if *shutdown.borrow() || send_holidays.send(Some(flags)).is_err() {
                break;
            }
            let _ = app.emit(
                "market-sessions-updated",
                alerts::build_all_market_sessions(now, flags),
            );
        }
    });
    holidays
}

pub fn spawn_monitor(
    app: AppHandle,
    database_path: PathBuf,
    quote_client: reqwest::Client,
    mut shutdown_rx: watch::Receiver<bool>,
    wake_notify: Arc<Notify>,
    latest_alert_event: Arc<Mutex<Option<AlertEvent>>>,
) {
    let holiday_rx = spawn_market_clock(
        app.clone(),
        database_path.clone(),
        quote_client.clone(),
        shutdown_rx.clone(),
    );
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = wake_notify.notified() => {}
                _ = interval.tick() => {}
            }

            if *shutdown_rx.borrow() {
                break;
            }

            let Ok(snapshot) = load_monitor_snapshot(database_path.clone()).await else {
                continue;
            };

            let Some(holidays) = *holiday_rx.borrow() else {
                continue;
            };
            let now_utc = Utc::now();
            let sessions = alerts::build_all_market_sessions(now_utc, holidays);
            let watched_open = any_watched_market_open(&snapshot.instruments, &sessions);

            let main_visible = app
                .get_webview_window("main")
                .and_then(|window| window.is_visible().ok())
                .unwrap_or(false);

            let should_poll_quotes = !snapshot.instruments.is_empty()
                && (watched_open || snapshot.allow_after_hours || main_visible);

            if !should_poll_quotes {
                continue;
            }

            let started_at = alerts::beijing_now();
            match tencent::fetch_any_batch_detailed(&quote_client, &snapshot.instruments).await {
                Ok(batch) => {
                    let _ = app.emit(
                        "quotes-updated",
                        QuotesUpdatedEvent {
                            quotes: batch.quotes.clone(),
                            requested_keys: batch.requested_keys,
                            missing_keys: batch.missing_keys,
                            partial_error: batch.partial_error,
                            fetched_at: started_at.format("%H:%M:%S").to_string(),
                            started_at: started_at.timestamp_millis(),
                            trading_session: sessions.any_trading(),
                        },
                    );

                    if !snapshot.enabled_alerts.is_empty() {
                        let quotes_by_key: HashMap<String, Quote> = batch
                            .quotes
                            .into_iter()
                            .map(|quote| (quote.storage_key(), quote))
                            .collect();
                        let hits = alerts::evaluate_alerts_multi_market(
                            &snapshot.enabled_alerts,
                            &quotes_by_key,
                            Utc::now(),
                            (*holiday_rx.borrow()).unwrap_or(holidays),
                            snapshot.allow_after_hours,
                        );

                        for hit in hits {
                            if *shutdown_rx.borrow() {
                                break;
                            }
                            let db_path = database_path.clone();
                            let hit_clone = hit.clone();
                            let persisted = tauri::async_runtime::spawn_blocking(move || {
                                let mut conn = watchlist::open(&db_path)?;
                                alerts::record_trigger(&mut conn, &hit_clone)
                            })
                            .await;

                            if let Ok(Ok(Some((event, live_enabled_count)))) = persisted {
                                if let Ok(mut guard) = latest_alert_event.lock() {
                                    *guard = Some(event.clone());
                                }
                                let _ = app.emit("alert-triggered", &event);
                                tray::send_alert_notification(&app, &event);
                                tray::refresh_tray(&app, live_enabled_count, Some(&event));
                            }
                        }
                    }
                }
                Err(error) => {
                    let _ = app.emit(
                        "quotes-refresh-error",
                        QuotesRefreshErrorEvent {
                            error,
                            requested_keys: snapshot
                                .instruments
                                .iter()
                                .map(Instrument::storage_key)
                                .collect(),
                            started_at: started_at.timestamp_millis(),
                        },
                    );
                }
            }
        }
    });
}
