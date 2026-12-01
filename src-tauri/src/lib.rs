pub mod alerts;
mod auction;
mod chart_analysis;
mod chart_indicators;
mod commands;
mod drawings;
pub mod eastmoney;
mod fund;
mod fund_flow;
mod fund_kline;
pub mod instrument;
pub mod kline;
pub mod kline_router;
mod market_board;
mod monitor;
mod research;
mod scan;
mod signal_delivery;
mod signal_monitor;
pub mod sina_kline;
pub mod sina_quote;
pub mod tdx_mac;
pub mod tdx_mac_ex;
pub mod tdx_std;
pub mod tencent;
pub mod tencent_kline;
pub mod ticks;
pub mod timeshare;
mod trading;
mod tray;
mod watch_assets;
mod watchlist;
pub mod yahoo;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use tauri::{Emitter, Manager, WindowEvent};
use tokio::sync::{Notify, watch};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let database_path = app.path().app_local_data_dir()?.join("stock.sqlite3");
            let quote_client = tencent::client()?;
            let eastmoney_client = eastmoney::client()?;
            let yahoo_client = yahoo::client()?;
            let tdx_mac_cfg = tdx_mac::MacClientConfig::default();
            let tdx_mac_ex_cfg = tdx_mac_ex::MacExClientConfig::default();
            let tdx_std_cfg = tdx_std::TdxStdConfig::default();
            app.manage(Arc::new(scan::Workbench::new(
                database_path.clone(),
                eastmoney_client.clone(),
                tdx_std_cfg.clone(),
            )));
            app.manage(auction::AuctionRouter {
                std: tdx_std_cfg.clone(),
                mac: tdx_mac_cfg.clone(),
            });

            let kline_router = Arc::new(kline_router::KlineRouter::live(
                tdx_mac_cfg.clone(),
                tdx_mac_ex_cfg.clone(),
                tdx_std_cfg.clone(),
                eastmoney_client.clone(),
                yahoo_client.clone(),
                sina_kline::client()?,
                tencent_kline::client()?,
            ));
            let timeshare_router = Arc::new(timeshare::TimeshareRouter::live(
                tdx_std_cfg.clone(),
                tdx_mac_cfg.clone(),
                tdx_mac_ex_cfg.clone(),
                eastmoney_client,
                quote_client.clone(),
                yahoo_client,
            ));
            let tick_router = Arc::new(ticks::TickRouter::live(
                tdx_std_cfg.clone(),
                tdx_mac_cfg,
                tdx_mac_ex_cfg,
            ));

            let (initial_enabled_alerts, initial_latest_event) = watchlist::open(&database_path)
                .ok()
                .map(|conn| {
                    let enabled = alerts::list_enabled_alerts(&conn)
                        .map(|list| list.len())
                        .unwrap_or(0);
                    let latest = alerts::list_recent_events(&conn, 1)
                        .ok()
                        .and_then(|mut list| list.pop());
                    (enabled, latest)
                })
                .unwrap_or((0, None));

            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            let webhook_client = signal_delivery::client()?;
            trading::plans::spawn(
                app.handle().clone(),
                database_path.clone(),
                quote_client.clone(),
                webhook_client.clone(),
                shutdown_rx.clone(),
            );
            let signals = Arc::new(signal_monitor::Monitor::new(
                database_path.clone(),
                kline_router.clone(),
                webhook_client,
            )?);
            app.manage(signals.clone());
            signals.spawn(app.handle().clone(), shutdown_rx.clone());
            let research_client = research::client()?;
            let unusual = Arc::new(research::unusual::Collector::new(
                database_path.clone(),
                tdx_std_cfg,
            ));
            app.manage(research_client.clone());
            app.manage(research::leaderboard::SeatCache::default());
            app.manage(unusual.clone());
            unusual.spawn(app.handle().clone(), research_client, shutdown_rx.clone());
            let board = Arc::new(market_board::MarketBoard::new(
                database_path.clone(),
                fund_flow::client()?,
            ));
            app.manage(board.clone());
            board.spawn(shutdown_rx.clone());
            let monitor_wake = Arc::new(Notify::new());
            let allow_exit = Arc::new(AtomicBool::new(false));
            let latest_alert_event = Arc::new(Mutex::new(initial_latest_event.clone()));

            app.manage(commands::AppState {
                database_path: database_path.clone(),
                quote_client: quote_client.clone(),
                fund_client: fund::client()?,
                kline_router,
                timeshare_router,
                tick_router,
                shutdown_tx,
                monitor_wake: Arc::clone(&monitor_wake),
                allow_exit,
                latest_alert_event: Arc::clone(&latest_alert_event),
            });

            tray::setup_tray(
                app.handle(),
                initial_enabled_alerts,
                initial_latest_event.as_ref(),
            )?;

            monitor::spawn_monitor(
                app.handle().clone(),
                database_path,
                quote_client,
                shutdown_rx,
                monitor_wake,
                latest_alert_event,
            );

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main"
                && let WindowEvent::CloseRequested { api, .. } = event
            {
                let allow_exit = window
                    .app_handle()
                    .try_state::<commands::AppState>()
                    .map(|state| state.allow_exit.load(Ordering::SeqCst))
                    .unwrap_or(true);
                if !allow_exit {
                    api.prevent_close();
                    let _ = window.emit("close-requested", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::open_workspace,
            commands::search_instruments,
            commands::quote_stock,
            commands::quote_batch,
            commands::daily_kline,
            commands::kline_page,
            commands::timeshare_series,
            commands::tick_transactions,
            auction::auction_series,
            chart_analysis::chart_analysis,
            drawings::chart_drawings,
            drawings::chart_save_drawing,
            drawings::chart_delete_drawings,
            signal_monitor::signal_snapshot,
            signal_monitor::signal_instrument,
            signal_monitor::signal_settings,
            signal_monitor::signal_pool_change,
            signal_monitor::signal_scan_now,
            signal_monitor::signal_chart_observe,
            signal_monitor::signal_test_channel,
            signal_monitor::signal_events,
            signal_monitor::signal_stats,
            scan::scan_start,
            scan::scan_stop,
            scan::scan_update,
            scan::scan_screen,
            scan::scan_snapshot,
            scan::scan_mappings,
            scan::scan_sparkline,
            scan::export::scan_export,
            scan::export::scan_export_screen,
            commands::market_snapshot_refresh,
            commands::market_snapshot_by_date,
            commands::market_snapshot_dates,
            commands::market_snapshot_index,
            commands::sector_fund_flow_refresh,
            commands::sector_fund_flow_rank,
            commands::sector_fund_flow_trend,
            commands::sector_constituents,
            commands::stock_money_rank,
            commands::stock_money_trend,
            research::research_open_url,
            research::research_stock,
            research::news::research_news,
            research::news::research_policy_directory,
            research::news::research_policies,
            research::news::research_documents,
            research::news::research_article,
            research::leaderboard::research_board,
            research::leaderboard::research_seats,
            research::leaderboard::research_motions,
            research::leaderboard::research_seat_directory,
            research::unusual::research_tdx_status,
            research::unusual::research_tdx_enable,
            research::unusual::research_eastmoney_unusual,
            research::unusual::research_unusual_history,
            research::unusual::research_unusual_stats,
            commands::search_funds,
            commands::fund_ranking,
            commands::fund_estimated_nav,
            commands::fund_exchange_quote,
            commands::fund_kline,
            commands::fund_history_nav,
            commands::list_followed_funds,
            commands::follow_fund,
            commands::unfollow_fund,
            commands::follow_stock,
            commands::unfollow_stock,
            watch_assets::watch_assets,
            watch_assets::change_watch_assets,
            trading::trading_journal,
            trading::trading_save,
            trading::trading_delete,
            trading::trading_frequency,
            trading::trading_backfill,
            trading::import::trading_import,
            trading::import::trading_template,
            trading::plans::operation_plans,
            trading::plans::operation_plan_save,
            trading::plans::operation_plan_update,
            trading::plans::operation_plan_delete,
            trading::plans::operation_plan_ack,
            commands::list_alerts,
            commands::create_alert,
            commands::toggle_alert,
            commands::delete_alert,
            commands::acknowledge_alert_event,
            commands::set_after_hours_alerts,
            commands::send_test_alert_notification,
            commands::hide_to_tray,
            commands::confirm_quit,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
