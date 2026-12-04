# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Progressive-disclosure documentation architecture: `AGENTS.md`, `docs/architecture/SYSTEM-OVERVIEW.md`, `docs/reference/MARKET-DATA-ROUTING.md`, `docs/reference/TESTING-AND-VERIFICATION.md`, and core ADRs in `docs/adr/`.
- Open-source repository governance files: `LICENSE` (MIT), `CONTRIBUTING.md`, `CHANGELOG.md`, `.github/PULL_REQUEST_TEMPLATE.md`, and GitHub Actions CI workflow.
- Watchlist filter bar redesign with visual popovers and breadth bar.

### Changed
- Streamlined `README.md` into a concise entry point and archived Phase 0–4E verification records to `docs/verification/PHASE-HISTORY.md`.
- Startup now opens the first watchlist instrument automatically with aligned workbench padding.

### Fixed
- Made Anthropic ticker searchable in embedded US instrument seed data.

## [0.1.0] - 2026-12-01

Initial desktop workbench implementing `go-stock` non-AI core features across Phases 0–4E (detailed verification logs in [docs/verification/PHASE-HISTORY.md](docs/verification/PHASE-HISTORY.md)).

### Added
- **Multi-market quotes & watchlist (Phases 0, 2, 3A)**: Embedded CN/BJ/HK/US/index/ETF instrument index with `(market, kind, symbol)` composite keys, Tencent & Sina concurrent 5s batch quotes (including US extended hours & DST), SQLite persistence, system tray, and timezone-aware price alerts.
- **Multi-period K-lines, timeshare & ticks (Phases 1, 3B, 3C)**: 10 primary + 3 synthetic periods, physically isolated TDX MAC / MAC Ex / EastMoney / Sina / Tencent / Yahoo routing, 5-dimensional pagination compatibility guard, intraday/multi-day timeshare charts, tick transactions with 4-tier order flow, and 5-minute SQLite tick cache.
- **Fund workbench (Phase 3D)**: Fund search, open/exchange rankings, independent followed funds, three-track valuation/quote display, and direct EastMoney NAV fallback.
- **Market board (Phase 4A)**: CLS market snapshots with trading-day replay, EastMoney industry/concept fund flow with constituent drill-down, and Sina stock money flow.
- **Research & unusual activity (Phase 4B)**: CLS/Sina/Bloomberg news feeds, ministry policies, EastMoney announcements/reports, Dragon-Tiger list & hot-money seats, limit-up ladder, and dual EastMoney/TDX unusual trackers.
- **Chart studies & signal monitor (Phase 4C)**: Call auction panels, collapsible indicators, persistent chart drawings, and independent 50-instrument background signal monitor with tray/webhook delivery.
- **Scan & backtest (Phase 4D)**: EastMoney screener snapshots, market-wide buy/sell signal scan, MASS scan & 9-rule backtest with cancellation and Excel export.
- **Trading journal & plans (Phase 4E)**: Manual trade journal, FIFO P&L, broker import & Excel templates, multi-scenario intraday operation plans, and watchlist groups/concepts/positions (SQLite v8).
