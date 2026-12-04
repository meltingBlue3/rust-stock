# Market Data Routing & Protocol Invariants

Reference for all non-obvious routing rules, protocol quirks, unit/timezone conversions, and guardrails across quotes, K-lines, timeshare, ticks, auctions, and funds.

## 1. Instrument Identity & Display Rules

- **Composite key**: `(market, kind, symbol)` (`src-tauri/src/instrument.rs`). Always preserve leading zeros (`000001.SZ` Ping An Bank vs `000001.SH` SSE Index; `02202.HK` vs `002202.SZ`).
- **Markets**: `SH`, `SZ`, `BJ`, `HK`, `US`, `CSI`, `GLOBAL`.
- **Kinds**: `stock`, `index`, `etf` (funds use separate fund commands and `followed_funds`).
- **Display metadata (`instrument.rs`)**:
  - Currency: `SH/SZ/BJ → CNY`, `HK → HKD`, `US → USD`, `kind == "index" → ""` (points).
  - Decimals: `etf → 3`, `HK` dynamically 2 or 3 from quote payload, others `2`.
  - Volume unit: `HK/US → 股`, `GLOBAL → ""`, CN markets → `手` (note: K-line bars normalize volume to **股** internally where specified below).
  - Timezone: `SH/SZ/BJ/CSI → Asia/Shanghai`, `HK → Asia/Hong_Kong`, `US → America/New_York`, `GLOBAL` mapped per index (`100.HSI/HSTECH/HSCEI → Asia/Hong_Kong`, `100.DJIA/SPX/NDX/IXIC → America/New_York`, `100.N225 → Asia/Tokyo`, `100.KS11 → Asia/Seoul`, `100.FTSE → Europe/London`, `100.GDAXI → Europe/Berlin`, `100.FCHI → Europe/Paris`).

## 2. Real-Time Quotes & Trading Sessions

| Market Scope | Source & Protocol | Critical Parsing / Handling Rules |
| --- | --- | --- |
| CN A-shares, BJ, CN indices, CN ETFs, HK | Tencent `qt.gtimg.cn` (GB18030, batched 100/req) | Preserve input order; skip empty slots (`v_sz000001=""`). HK uses `r_hk*` prefix, has no 5-level order book, dynamically detects 2/3 decimals, and isolates the 52-week low field so it is never read as volume ratio. |
| US stocks | Sina `hq.sinajs.cn` (`gb_*`, GB18030) | Parses regular quote plus pre/post-market extended fields (`[21..24]`). Convert response Beijing time (`fields[3]`) to `America/New_York` via `chrono-tz` (automatic EST/EDT DST). |
| Global indices (`100.*`) | Tencent `qt.gtimg.cn` rich quote → `indexRankDetail2` fallback | Points only, no currency or order book. |
| CSI indices (`90.*`) | EastMoney snapshot | Fetched in an isolated concurrent branch. |

- **Concurrent fault isolation**: Background 5s refresh fetches sub-sources concurrently via `tokio::join!`; failure of one provider surfaces as `partial_error` without discarding quotes from healthy providers.
- **Alert session guardrails (`alerts.rs`)**:
  - CN (`SH/SZ/BJ`): blocks lunch break (`11:30–13:00` CST).
  - HK: `09:00–12:00` / `13:00–16:10` HKT (blocks lunch break).
  - US: `04:00–20:00` `America/New_York` (includes pre/post-market, DST-aware); extended-hours alerts evaluate extended quote price and time.
  - "Once per trading day" resets on the **exchange's local date**, not the user's machine date.
  - Quotes missing a source timestamp ("行情时间未知") or markets without session coverage ("交易时段未知") skip regular alerts.

## 3. K-Line Routing Matrix & Guards

Authoritative constants live in `src-tauri/src/kline_router.rs`.

### 3.1 Per-Market Fallback Chains

| Market Scope | Initial Page Chain | Paged (`before`) Chain | Notes |
| --- | --- | --- | --- |
| **CN (`SH/SZ/BJ`) stocks, indices, ETFs** | `tdx-mac → eastmoney → sina → tencent → tdx` | `tdx-mac → eastmoney → tdx` | Pruned per period: Sina covers `1m/5m/15m/30m/60m/day/week` only; Tencent covers `day/week/month` only; both reject `before` paging. |
| **HK / US stocks (with Yahoo eligible)** | `tdx-mac-ex → eastmoney → yahoo` | `tdx-mac-ex → eastmoney → yahoo` | Only when Yahoo 3-condition guard passes (see below). |
| **HK / US (Yahoo ineligible)** | `tdx-mac-ex → eastmoney` | `tdx-mac-ex → eastmoney` | Applies to intraday, non-day periods, or `qfq`/`hfq` requests. |
| **CSI indices** | `tdx-mac-ex → eastmoney` | `tdx-mac-ex → eastmoney` | Never uses Yahoo. |
| **Global indices (`100.*`)** | `eastmoney` | `eastmoney` | Never uses Yahoo or TDX. |

### 3.2 Hard Routing & Pagination Invariants

1. **Physical market isolation (TDX MAC vs MAC Ex)**: Route `SH/SZ/BJ` to `tdx-mac` and `HK/US/CSI` to `tdx-mac-ex` (`ExLogin 0x2454` + `ExKLine2 0x2489`, port `7727`). Never send HK/US/CSI/GLOBAL to `tdx-mac` main servers — MAC silently maps `00700.HK` to Shenzhen `000700.SZ` (see [ADR-0002](../adr/0002-isolate-tdx-mac-and-mac-ex-routing.md)).
2. **Yahoo strict 3-condition guard (`yahoo.rs::supports_yahoo_fallback`)**: Allow Yahoo only when **all three** hold:
   - `(market == "HK" || market == "US") && kind == "stock"`
   - `period == KlinePeriod::Day` (`"101"`)
   - `requested_adjust == Adjust::None`
3. **Clean exhaustion vs. upstream failure**: An empty page with `has_more = false` (e.g., before listing date) terminates routing cleanly without falling through to lower-priority sources.
4. **Periods & cursors (`kline.rs`, `src/kline.ts`)**:
   - 10 primary periods (`1/5/15/30/60/101/102/103/104/106`) + 3 synthetic aggregated periods (`10 = 1m×10`, `120 = 60m×2`, `105 = week×26`).
   - Intraday pagination cursors use `YYYYMMDDHHmmss` paired with `beforeTimezone`; aggregated periods page backward from the earliest constituent base bar.
5. **Frontend 5-dimensional compatibility guard (`src/kline.ts`)**: When prepending older pages, verify compatibility across `(instrumentKey/code, period, source, actualAdjust, synthetic)`. If a fallback switches `source` or `actualAdjust` mid-pagination, trigger a same-source reload with `computeSourceSwitchReloadLimit` instead of splicing mismatched bars.

## 4. Upstream Protocol Quirks

- **TDX Standard (`tdx_std.rs`)**:
  - `STD_PAGE_SIZE = 799` (NOT `800`): requesting `800` hits an upstream `+1 = 801` off-by-one that causes 2-byte frame truncation; `799` yields 800 bars cleanly.
  - Exchange-traded funds require `base_unit = 1000.0` for 3-decimal minute prices.
  - Market-wide scans (`tdx_std/scan.rs`): daily bars report shares while weekly bars report lots — convert consistently before computing turnover.
- **TDX MAC & MAC Ex (`tdx_mac.rs`, `tdx_mac_ex.rs`)**:
  - Advance `start` offset by the **actual returned bar count** (typically `699`), never by the requested limit, or pagination terminates prematurely.
  - `tdx_mac_ex` categories: HK Main Board `cat=31`, HK GEM (`08*`) `cat=48`, US `cat=74`, CSI `cat=62`; HK volume converts lots × 100 → shares.
- **EastMoney (`eastmoney.rs`)**:
  - `fqt` mapping: `qfq = 1`, `hfq = 2`, `none = 0`; `lmt = limit + 1`; `f56` volume converts lots × 100 → shares.
  - `push2his ↔ push2delay` uses sticky `AtomicUsize` host failover; `push2his` stock K-line frequently drops connections due to upstream WAF, so keep timeouts short for fast fallback.
- **Sina K-line (`sina_kline.rs`)**: JSONP response, volume in shares, fixed `actualAdjust = qfq`, rejects `before`, and attempts intraday today-bar completion via `hq.sinajs.cn` after `09:30` CST.
- **Tencent K-line (`tencent_kline.rs`)**: Fixed `actualAdjust = qfq`, volume lots × 100 → shares, rejects `before`, and tolerates an optional 7th JSON dividend object on ex-dividend rows.

## 5. Timeshare, Ticks, Auction & Funds

- **Timeshare (`timeshare.rs`)**:
  - `SH/SZ/BJ` today/history: `tdx_std` (`0x0537` / `0x0feb`); 3d/5d multi-day: `tdx_mac` (`MACTickCharts 0x123e`, single round-trip, skips weekends/holidays).
  - `HK/US/CSI`: isolated on `tdx_mac_ex` (`0x248b` / `0x248c`), carrying forward previous non-zero price on zero closing ticks.
  - `GLOBAL` indices: `eastmoney` `trends2` (sticky `push2his ↔ push2delay`) → `tencent` minute (`minute/query`, `UsMinute/query`) → `yahoo` 1m fallback.
- **Ticks (`ticks.rs`)**:
  - `SH/SZ/BJ` stocks/ETFs: `tdx_std` (`0x0fc5`/`0x0fc6`, 600/page, lots × 100 amount) → `tdx_mac` (`MACTransactions 0x122f`).
  - `HK/US` stocks: `tdx_mac_ex` (`ExGetHistoryTransaction 0x2412`, share unit, single batch — UI labels as sample).
  - Indices: cleanly return `supported = false`.
  - Normalized to exchange local time in ascending order (cap 50,000 rows), computing 4-tier order flow (`≥1M / 200k–1M / 40k–200k / <40k`) and minute-aligned cumulative net inflow; cached 5 min in SQLite (`tick_cache_meta`/`tick_cache_rows`) with atomic overwrite on `skipCache = true`.
- **Call Auction (`auction.rs`)**: `SH/SZ/BJ` uses `tdx_std` `0x056a`; `HK/US` uses `tdx_mac` `0x123d`. Upstream frames carry time-of-day only (no trading date); associate dates via active exchange session state and avoid showing stale previous-session batches before market open.
- **Funds (`fund.rs`, `fund_kline.rs`)**:
  - Valuation chain: `fundgz → sina fu_ → fundmobapi`, keeping published NAV, intraday estimate, and exchange trade price separate with their own source & timestamp.
  - Exchange fund K-line: `sina → eastmoney → tencent → direct EastMoney NAV` (never re-enter fund K-line routing; see [ADR-0003](../adr/0003-direct-nav-fallback-for-exchange-funds.md)).
  - OTC fund trend & history: `/f10/lsjz → pingzhongdata`; weekly (ISO week) and monthly series are synthesized and tagged `synthetic = true`.
