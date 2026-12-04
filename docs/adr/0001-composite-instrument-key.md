---
status: accepted
---

# Composite `(market, kind, symbol)` Instrument Key

We identify every tracked security across SQLite tables, Rust routers, and frontend stores by the composite key `(market, kind, symbol)` (preserving leading zeros) instead of a bare ticker or `ts_code` string.

Across CN, HK, US, index, and ETF markets, bare codes and even market-prefixed codes collide (for example, `000001.SZ` Ping An Bank vs. `000001.SH` SSE Composite Index, and `02202.HK` China Vanke vs. `002202.SZ` Goldwind). Storing all three dimensions prevents silent cross-market overwrites in watchlists, alerts, tick caches, drawings, and trading journals.

## Consequences

- Every lookup, SQL `UNIQUE` constraint, and frontend store map must key on all three fields (`Instrument::from_key`).
- User-facing aliases (`sz002241`, `r_hk00700`, `gb_aapl`, `100.NDX`) normalize at the boundary in `src-tauri/src/instrument.rs` before hitting storage or routers.
