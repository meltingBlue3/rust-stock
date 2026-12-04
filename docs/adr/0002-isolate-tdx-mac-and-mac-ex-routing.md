---
status: accepted
---

# Physically Isolate TDX MAC and MAC Ex Routing

We enforce hard market isolation at the router layer: `SH/SZ/BJ` instruments route to `tdx_mac` (`0x122e` / `0x123e` / `0x122f`), while `HK/US/CSI` instruments route exclusively to `tdx_mac_ex` (`ExLogin 0x2454` + `0x2489` / `0x248b` / `0x248c` / `0x2412` on port `7727`), and `GLOBAL` indices never enter either TDX adapter.

Live packet captures confirmed that the TDX MAC main host silently mis-maps Hong Kong requests such as `00700.HK` (`MarketHK = 3`) onto Shenzhen A-share `000700.SZ` (模塑科技), returning valid-looking frames for the wrong security instead of an error. Relying on generic fallback chains across markets would corrupt charts, alerts, and backtests without surfacing a failure.

## Consequences

- `kline_router.rs`, `timeshare.rs`, and `ticks.rs` branch explicitly on `Market` before constructing candidate source chains.
- Regression tests verify that `HK/US/CSI/GLOBAL` instruments can never fall through to `tdx-mac`.
