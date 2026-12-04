---
status: accepted
---

# Direct NAV Fallback for Exchange Fund K-Lines

When an exchange-traded fund K-line request in the Fund Workbench exhausts its three market sources (`sina → eastmoney → tencent`), `src-tauri/src/fund_kline.rs` falls back directly to EastMoney published NAV (`/f10/lsjz → pingzhongdata`) instead of delegating to a general fund-history entry point.

In the legacy `go-stock` baseline, calling `GetFundHistoryNetValue` for an exchange fund re-entered the exchange K-line router, creating a redundant re-entrant failure path whenever all three exchange feeds failed. Calling the NAV fetcher directly preserves the upstream provider and display semantics while guaranteeing a single bounded fallback call.

## Consequences

- Exchange-fund fallback behavior is verified via fault-injection tests confirming exactly one NAV fetch after triple-source failure.
- Exchange ETFs added inside the Stock Workbench remain on the stock K-line router (`kline_router.rs`), separate from Fund Workbench NAV fallbacks.
