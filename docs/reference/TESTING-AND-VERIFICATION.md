# Testing, Verification & Windows Packaging

Standard verification workflow for offline regression checks, live upstream spot-checks, fixture recording, and Windows NSIS builds.

## 1. Standard Offline Verification (Required Before Merge)

All commands run from the repository root with zero network access:

```powershell
# Rust formatting, lints (warnings as errors), and locked offline tests
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml

# Frontend pure-logic tests (Node 22.6+ / Node 24 native TS execution) & production bundle
npm test
npm run build

# Whitespace / conflict-marker sanity
git diff --check
```

To run a targeted Rust test or single frontend test file:

```powershell
cargo test --locked --manifest-path src-tauri/Cargo.toml kline_router
node --test tests/quotes.test.ts
```

## 2. Live Upstream Spot-Checks (`#[ignore]`)

Live network checks are annotated with `#[ignore]` so CI and offline runs stay deterministic. Run them **serially** (`--test-threads=1`) to avoid Yahoo Finance / TDX connection throttling:

```powershell
# Full live suite
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --ignored --nocapture --test-threads=1

# Targeted live suite (example: Phase 4B research sources)
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib live_phase4b -- --ignored --nocapture --test-threads=1
```

Known upstream caveat: `live_eastmoney_daily_kline` against `push2his.eastmoney.com` intermittently resets TLS/HTTP connections due to upstream WAF filtering. Parsing, multi-market `secid`, and failover behavior remain covered by offline fixtures.

## 3. Fixture Replay Conventions

Offline fixtures live under `src-tauri/tests/fixtures/` and follow source-based naming:

| Prefix | Upstream Protocol / Provider | Format |
| --- | --- | --- |
| `std-*` | TDX Standard TCP (`0x0523`, `0x0537`, `0x0feb`, `0x0fc5`, `0x0fc6`) | Raw `.frame.bin` |
| `mac-*` | TDX MAC TCP (`0x122e`, `0x122f`, `0x123e`) | Raw `.frame.bin`, `.json` |
| `ex-*` | TDX MAC Ex TCP (`0x2489`, `0x248b`, `0x248c`, `0x2412`) | Raw `.frame.bin` |
| `tencent-*` | Tencent quotes, K-line, minute, global indices | `.gb18030`, `.txt`, `.json` |
| `sina-*` | Sina US quotes, K-line, fund estimates | `.gb18030`, `.jsonp` |
| `eastmoney-*` | EastMoney K-line & `trends2` | `.json` |
| `yahoo-*` | Yahoo Finance `/v8/finance/chart` | `.json` |
| `fund-*` | EastMoney fund search, rankings, NAV, `pingzhongdata` | `.json`, `.txt`, `.js` |
| `phase4*-*` | CLS market board, EastMoney/Sina fund flow, LHB, unusual ticks | `.json` |

Rules when adding or updating an adapter:
1. Keep HTTP/TCP transport separate from pure byte/text parsers so every new parser replays a real recorded fixture offline.
2. Add fault-injection tests for empty responses, malformed encodings, wrong-market payloads, and timeout fallbacks.
3. For frontend changes touching pure stores (`quotes.ts`, `kline.ts`, `timeshare.ts`, `trading.ts`), add unit tests under `tests/`.

## 4. Windows NSIS Build & Desktop Smoke Checklist

Prerequisites on Windows: Rust MSVC toolchain, Microsoft C++ Build Tools, WebView2 Runtime, and Node.js 24+.

```powershell
npm ci
npm run tauri build -- --bundles nsis
```

Output installer path: `src-tauri/target/release/bundle/nsis/Rust Stock_<version>_x64-setup.exe`.

Manual smoke checklist for release validation on a clean Windows SQLite profile:
1. Launch with an empty local DB (`%LOCALAPPDATA%\com.ruststock.desktop\stock.sqlite3`): confirm instrument search works and watchlist/alerts/journal start empty.
2. Add multi-market instruments (`002241.SZ`, `00700.HK`, `AAPL.US`), verify 5s batch quote refresh, K-line backward paging, and timeshare/tick toggle.
3. Create a price alert (enable after-hours verification or use test notification), hide window to system tray, confirm Windows notification delivery, and jump back via toast click or tray menu.
4. Confirm clean exit via tray "确认退出" (process terminates completely) and restart to verify SQLite state restoration.

Historical Phase 0–4E verification records and installer hashes are archived in [../verification/PHASE-HISTORY.md](../verification/PHASE-HISTORY.md).
