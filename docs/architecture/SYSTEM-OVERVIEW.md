# System Overview

Architectural map of `rust-stock` (Tauri 2 desktop runtime + React/TypeScript frontend + Rust backend + local SQLite). Consult `src-tauri/src/lib.rs` for the authoritative list of registered Tauri commands and state managers.

## High-Level Topology

```mermaid
flowchart LR
    UI["React 19 + TS + Lightweight Charts v5 (src/)"] -- "invoke() Commands" --> IPC["Tauri IPC Handlers (src-tauri/src/lib.rs)"]
    IPC -- "emit() Events" --> UI
    IPC --> Routers["Domain & Market Routers (kline_router, timeshare, ticks, fund, scan, research, trading)"]
    IPC --> DB["SQLite v8 via rusqlite (watchlist::with_database)"]
    BG["5 Background Tokio Loops (shared shutdown watch)"] --> Routers
    BG --> DB
    BG -- "emit() + Native/Webhook Notify" --> UI
    Routers --> Feeds["Upstream Feeds (TDX Std/MAC/MAC Ex, Tencent, Sina, EastMoney, CLS, Yahoo, Zizizaizai)"]
```

## Layer Responsibilities

### 1. Frontend (`src/`)
- **State & pure domain logic (`src/*.ts`)**: Pure TypeScript modules (`quotes.ts`, `kline.ts`, `timeshare.ts`, `funds.ts`, `marketBoard.ts`, `research.ts`, `scan.ts`, `trading.ts`, `tradingFifo.ts`, `watchAssets.ts`, `chartStudies.ts`, `types.ts`) testable directly via Node's native test runner (`npm test`) without a Tauri runtime.
- **Workbenches (`src/components/`)**:
  - Watchlist & charting (`App.tsx`, `DailyKlineChart.tsx`, `TimesharePanel.tsx`, `AuctionPanel.tsx`, `ChartDrawingLayer.ts`, `SignalMonitorDrawer.tsx`, `WatchlistFilterPanel.tsx`, `AlertModal.tsx`, `CloseConfirmModal.tsx`)
  - Funds (`FundWorkbench.tsx`)
  - Market board (`MarketBoard.tsx`, `BoardChart.tsx`)
  - Research & unusual activity (`ResearchWorkbench.tsx`, `components/research/`)
  - Scanning & backtesting (`ScanWorkbench.tsx`, `components/scan/`)
  - Trading journal & operation plans (`TradingWorkbench.tsx`, `components/trading/`)

### 2. Backend (`src-tauri/src/`)
- **Entry & wiring**: `lib.rs` initializes HTTP/TCP configs, routers (`KlineRouter`, `TimeshareRouter`, `TickRouter`), managed state (`AppState`, `scan::Workbench`, `auction::AuctionRouter`, `signal_monitor::Monitor`, `research::unusual::Collector`, `market_board::MarketBoard`), system tray, and background tasks.
- **Transport vs. parsing separation**: Upstream adapters (`tdx_std`, `tdx_mac`, `tdx_mac_ex`, `tencent`, `tencent_kline`, `sina_quote`, `sina_kline`, `eastmoney`, `yahoo`) separate network I/O from frame/text parsing so parsers replay offline fixtures in `cargo test`.
- **IPC handlers**: Core commands live in `commands.rs`; feature modules (`auction`, `chart_analysis`, `drawings`, `signal_monitor`, `scan`, `research`, `watch_assets`, `trading`) expose their own `#[tauri::command]` functions registered in `lib.rs`.

## Background Tasks & Push Events

`lib.rs` creates a single `tokio::sync::watch` channel (`shutdown_tx` / `shutdown_rx`) shared across 5 long-lived background workers so `confirm_quit` stops all monitoring cleanly:

| Worker | Module | Primary Role | Emitted Frontend Events |
| --- | --- | --- | --- |
| **Quote & Alert Monitor** | `monitor.rs` | Refreshes `watchlist ∪ enabled alerts` every 5s via `tokio::join!`; evaluates price alerts & session states | `quotes-updated`, `quotes-refresh-error`, `market-sessions-updated`, `alert-triggered` |
| **Signal Monitor** | `signal_monitor.rs` | Polls independent signal pool (up to 50 instruments), shares dedup with chart observation, dispatches batch notifications | `signal-status`, `signal-events`, `signal-delivery`, `signal-focus` (`signal-test` via `signal_delivery.rs`) |
| **Operation Plans** | `trading/plans.rs` | Monitors intraday multi-scenario trading plans & dispatches stop-loss / range / target alerts | `operation-plan-status`, `focus-operation-plan` |
| **TDX Unusual Collector** | `research/unusual.rs` | Polls SH/SZ/BJ unusual ticks every 30s with per-market cursor & first-round baseline suppression | `tdx-unusual-status`, `tdx-unusual-events` |
| **Market Board Collector** | `market_board.rs` | Captures CLS market snapshots & sector fund-flow during Beijing trading hours for replay | *(Read on demand via commands)* |

Window and tray lifecycle events: `close-requested` (`lib.rs`) and `focus-alert-instrument` (`tray.rs`).

## Window & Tray Lifecycle

- Closing the main window intercepts `WindowEvent::CloseRequested` unless `AppState.allow_exit` is `true`, emitting `close-requested` so the UI offers "Hide to Tray" (`hide_to_tray`) vs. "Confirm Quit" (`confirm_quit`).
- While hidden to tray, all background monitors keep running and can send native Windows notifications (`tauri-plugin-notification`) or Feishu/DingTalk webhooks (`signal_delivery.rs`).
- On Windows, `tauri-plugin-notification` reports notification clicks only while the toast banner is visible; the tray menu maintains quick-focus entries as a fallback.

## Persistence & Static Seeds

- **SQLite path**: `%LOCALAPPDATA%\com.ruststock.desktop\stock.sqlite3` (resolved via `app.path().app_local_data_dir()`).
- **Concurrency & pragmas**: `watchlist::open()` sets a 5s `busy_timeout`, enables `foreign_keys = ON`, and runs pending migrations inside an `IMMEDIATE` transaction keyed on `PRAGMA user_version`. Async commands run DB work on `tauri::async_runtime::spawn_blocking` via `watchlist::with_database`.
- **Schema evolution**: Migrations `001_watchlist.sql` through `008_phase4e_trading.sql` are compiled in via `include_str!`. Future schema changes append `009_*.sql` and add it to `MIGRATIONS` in `watchlist.rs`.
- **Soft deletes**: Removing watchlist items, alerts, or followed funds sets `removed_at = CURRENT_TIMESTAMP` rather than hard-deleting rows.
- **Embedded seeds (`src-tauri/data/`)**: Compiled into the binary via `include_str!` (`cn_a_shares.tsv`, `bj_stocks.tsv`, `hk_stocks.tsv`, `us_stocks.tsv`, `indices_etfs.tsv`, `hot_money_seats.json`, `policy_departments.json`) for zero-latency local search and seat mapping, with dynamic prefix fallback for unlisted valid codes.
