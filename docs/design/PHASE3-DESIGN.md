# Phase 3 设计：多市场行情扩展、多周期 K 线、分时分笔与基金双轨体系

> 范围：Phase 3（行情扩展）——北交所、港股、美股、沪深/中证/海外指数、场内 ETF、场外基金、10 周期 K 线、当日/历史/多日分时图、全量分笔成交（5 分钟缓存）及跨市场时区监控。
> 基线：[重写 Spec](../GO-STOCK-REWRITE-SPEC.md)（`go-stock@b8535cbb0f876c51f8e2f0b5e24736357de4faef`）· 路线图：[PHASES.md](../PHASES.md) · 前序设计：[PHASE2-DESIGN.md](PHASE2-DESIGN.md) · 交互设计原型：[phase3-market-expansion.html](phase3-market-expansion.html)

---

## 1. 九类标的口径总表

所有标的均以复合身份 `(market, kind, symbol)` 唯一标识，保留前导零，并在适配层归一别名与执行市场守卫。

| 市场 / 品类 | 标准身份与别名归一 | 实时报价源 | 主 K 线首屏降级链 | 主 K 线分页降级链 | 复权默认与规则 | 分时 / 分笔协议 | 交易时段与时区 | 精度与量额单位 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **沪深 A 股** | `SH/SZ:stock:002241`<br>`.SS→.SH`、`sz002241` 归一 | 腾讯 `qt.gtimg.cn`（`sh/sz`，GB18030，含五档与量比 `[49]`） | `tdx-mac`(5s) → `eastmoney`(`1./0.`) → `sina`(固定 `qfq`) → `tencent`(固定 `qfq`) → `tdx` | `tdx-mac` → `eastmoney` → `tdx`（跳过 `sina`/`tencent`） | 默认 **`qfq`**；支持 `qfq/hfq/none`；分钟线隐藏复权传空 | 当日分时 `GetMinuteTimeData`；历史 `StockHistoryTickChart`；分笔 `StockFullTransaction` / `StockHistoryFullTransactionWithTrans` | `Asia/Shanghai`<br>09:15–11:30、13:00–15:00（午休 90m） | 价 2 位（`¥`）；量：**手**（100 股）/ 股；额：元 |
| **北交所** | `BJ:stock:830799`<br>首位 `4/8/92`，归一 `bj830799` | 腾讯 `qt.gtimg.cn`（`bj` 前缀，与沪深合批） | 同 A 股 5 级链；TDX `MarketBJ=2`，东财 `0.830799` | `tdx-mac` → `eastmoney` → `tdx` | 默认 **`qfq`**（30% 涨跌幅口径） | 同 A 股标准协议（`market=MarketBJ`） | `Asia/Shanghai`<br>09:15–11:30、13:00–15:00 | 价 2 位（`¥`）；量：**手**（100 股）；额：元 |
| **港股** | `HK:stock:00700`<br>5 位保留前导零，`hk00700`；**严禁落入 MAC 主站** | 腾讯 `qt.gtimg.cn`（`r_hk00700` 与沪深北合批；无 A 股五档） | `tdx-mac-ex`（`ExKLine2` 主板 `31` / 创业板 `08`→`48`）→ `eastmoney`（`128.00700`）→ `yahoo`（**仅日线+空/`none`**） | `tdx-mac-ex` → `eastmoney` → `yahoo`（仅日线+`none`）；不走 `sina`/`tencent`/`tdx` | 默认 **`none`**；保留切换按钮；`ExKLine2` 不支持复权，请求 `qfq/hfq` 时标差异或由东财同源加载 | 当日分时 `MACTickCharts`；历史 `ExTickChart`；分笔 `MACTransactions`（1000/页） / `ExHistoryTransaction` | `Asia/Hong_Kong`<br>09:00–12:00、13:00–16:10（午休 60m） | 价 2–3 位（`HK$`）；量：**股**；额：`HK$` |
| **美股** | `US:stock:AAPL`<br>归一 `AAPL.US` / `usAAPL` / `gb_aapl` | 新浪 `hq.sinajs.cn`（`gb_aapl`，GB18030，含常规价 `[1]`、昨收 `[26]` 与盘前盘后 `[21]/[22]`） | `tdx-mac-ex`（`ExKLine2` `cat=74`）→ `eastmoney`（`105/106/107.`）→ `yahoo`（**仅日线+空/`none`**） | `tdx-mac-ex` → `eastmoney` → `yahoo`（仅日线+`none`） | 默认 **`none`**；`ExKLine2` 无复权；Yahoo 仅允许不复权日线 | 同港股 MAC / MAC Ex 分时分笔协议；简版迷你图走腾讯 `UsMinute/query` | `America/New_York`（自动 EST/EDT 夏令时）<br>盘前 04:00–09:30、盘中 09:30–16:00、盘后 16:00–20:00 | 价 2 位（`$`）；量：**股**；额：`USD` |
| **沪深/北证指数** | `SH:index:000001`<br>与 `SZ:stock:000001` 以 `(market, kind, symbol)` 隔离 | 腾讯 `qt.gtimg.cn`（`sh000001` / `sz399006` / `bj899050`） | A 股主链（有沪深镜像代码如 `000300.SH` 走 `tdx-mac` 主站） | `tdx-mac` → `eastmoney` → `tdx` | 恒定 **`none`**，隐藏复权切换 | 标准协议当日/历史分时；无五档与逐笔方向 | `Asia/Shanghai`<br>09:30–11:30、13:00–15:00 | 点位 2 位（无币种）；量：手；额：元/亿 |
| **中证指数（`.CSI`）** | `CSI:index:930599`<br>无沪深镜像代码（`930XXX`） | 东财快照 / K 线最新条兜底 | `tdx-mac-ex`（`ExKLine2` `cat=62`）→ `eastmoney`（`90.930599`）；**无 Yahoo 兜底** | `tdx-mac-ex` → `eastmoney` | 默认 **`none`**；保留切换（东财支持） | `ExTickChart` / 东财 `trends2`；无逐笔 | `Asia/Shanghai`<br>09:30–11:30、13:00–15:00 | 点位 2 位；量：手；额：元 |
| **海外指数（`100.*`）** | `GLOBAL:index:100.NDX`<br>后缀纯字母（`DJIA/SPX/NDX/HSI`）；**跳过 MAC 主站** | 腾讯全球指数 `indexRankDetail2` / 东财 `trends2` | **直走东财**（`secid=100.NDX`），跳过 MAC/新浪/腾讯/TDX/Yahoo | 仅东财（`end` 日期游标） | 恒定 **`none`**，隐藏复权切换 | 东财 `trends2`（**`push2his → push2delay`** 粘性主备域）；无逐笔 | 按指数交易所当地时间（HSI=HKT、NDX/SPX=ET） | 点位 2 位 |
| **场内 ETF / LOF** | `SH/SZ:etf:510300`<br>沪 `50/51/52/53/56/58` 与 `551xxx`，深 `15/16` | 股票入口用腾讯 `sh510300`。基金页分别读取新浪场内行情和东财公布净值 | 股票入口走 A 股主 K 线链。基金页走 `sina(场内)` → `eastmoney(场内)` → `tencent(场内)` → 东财真实净值直读 | 股票入口走 `tdx-mac → eastmoney → tdx` | 股票入口默认 `none`，隐藏复权切换。基金页的东财场内兜底沿用旧版 `fqt=1`，展示来源的实际复权 | 同 A 股标准分时与全量分笔（含五档盘口） | `Asia/Shanghai`<br>09:15–11:30、13:00–15:00 | 价格 3 位小数（`¥`），成交量用手（100 份），成交额用元 |
| **场外开放式基金** | `CN:fund:110011`<br>6 位非场内前缀；搜索走 `FundSearchAPI.ashx` | 公布净值：`/f10/lsjz`；盘中估值 3 级链：**`fundgz → sina fu_ → fundmobapi`** | 东财 `/f10/lsjz` → `pingzhongdata/{code}.js`（支持日 / 周合成 / 月合成） | 按 `startDate/endDate` 或 `pageIndex` | 仅单位净值 / 累计净值序列，无股票复权 | 无撮合分时与分笔（仅盘中估值） | 交易日 15:00 截单，T 日晚间公布净值 | 净值 **4 位小数**；无成交量与成交额 |

### 1.1 三项关键旧版防坑守卫

1. **场内基金兜底非重入修复（Spec §3 硬约束）**：旧版 `GetFundKLineWithFallback` 在场内源全败后调 `getOffExchangeFundKLine → GetFundHistoryNetValue`，后者因检测 `IsOnExchangeFund` 又跳回 `GetFundKLine` 形成重入死循环。Phase 3 拆分为独立的 `fetch_official_nav_direct()`（仅直读东财 `/f10/lsjz → pingzhongdata`，绝不回跳场内 K 线），并返回 `synthetic: true` 与 `source: "eastmoney-nav(净值合成)"`。
2. **港股与海外指数隔离 MAC 主站**：通达信 `MACSymbolBars` 会忽略港股 `market=3` 将 5 位 `02202.HK`（万科企业）错映射为 `002202.SZ`（金风科技），也会把 `100.DJIA` 落入默认 `MarketSH` 返回非空脏数据。Rust 侧通过强类型 `Market` 枚举在路由期物理隔离：`SH/SZ/BJ` 走 `MACSymbolBars`，`HK/US/CSI` 走 `ExKLine2`，`Global` 直连东财。
3. **Yahoo Finance 兜底三条件守卫**：`supports_yahoo_fallback()` 仅当 `(market ∈ {HK, US}) && (klt == "101") && (requested_adjust ∈ {"", "none"})` 才允许调用；港股代码按旧规则去前导零后补齐至少 4 位加 `.HK`（如 `00700` → `0700.HK`），严禁在用户请求 `qfq/hfq` 时静默替代。

---

## 2. 多周期、分时分笔与基金前端状态规则

### 2.1 状态分层（延续 Phase 2 单一 `selectionSeq` 归属）

```text
ActiveSelection    { selectionSeq, instrument, chartView: "kline" | "timeshare" }
KlineViewState     { requestedPeriod, requestedAdjust, bars: KlineBar[], loaded: LoadedSeriesMeta | null, nextBeforeCursor, ... }
TimeshareViewState { mode: "today" | "history" | "multi3" | "multi5", tradeDate, points, summary, ticks, bucketStats, netInflowSeries, cacheMeta }
FundViewState      { followedFunds, activeFund, latestHistory, estimate, exchangeQuote, series, ranking }
```

- **10 周期全覆盖与客户端聚合**：支持 `1`、`5`、`15`、`30`、`60`（分钟）与 `101`（日）、`102`（周）、`103`（月）、`104`（季）、`106`（年）；同时保留 `10m`（`1m × 10`）、`120m`（`60m × 2`）、`105` 半年（`102 × 26`）聚合逻辑。
- **分页 5 维混源硬拦截**：只有 `(instrumentKey, period, source, actualAdjust, synthetic)` 五维一致才追加历史。聚合从当前窗口最新符合条件的基础柱向过去分组，翻页从最早一组的第一根基础柱向前取数。分钟游标为该边界减 1 分钟的 `YYYYMMDDHHmmss`，并随 `beforeTimezone` 传给后端，由路由按数据源时区换算。日及更长周期使用边界的上一日。分页路由沿用用户请求的复权，拼接检查使用实际复权。
- **分时与分笔分层**：
  - 切换 `分时` 不销毁已加载的 K 线状态；分时主区绘制股价线 + VWAP 均价线 + 午休压缩分隔（A 股 `11:30/13:00`、港股 `12:00/13:00`）+ 成交量 + 分笔净流入副图。
  - 适配层将通达信倒序分笔统一反转为**由早到晚升序**，基于已返回的分笔（上限 50,000 笔）计算大/中/小单分档与净流入。港美股扩展行情接口提供单批分笔，资金统计标为样本。分笔按分时的实际交易日查询，美股分时及分笔统一使用美东时间。UI 明细表按时间倒序分页呈现。
  - 普通查询优先命中 5 分钟 SQLite 缓存并标示 `缓存命中 · 5m TTL`；点击「强刷直取」传 `skipCache=true` 直连上游并原子覆盖缓存。
- **基金双轨与三口径隔离。** 顶部可在 `股票 · 指数 · ETF` 与 `基金` 之间切换。公布净值从历史净值第一页取最新记录，场内价单独加载。估值日期早于或等于最新公布净值时继续尝试下一来源，全部尝试后仍无新估值则将最近一项标为历史估值。每张卡独立标注来源和时间。场内 ETF 作为股票加入自选时走股票主图通道。
- **基金排行。** 开放式分类沿用东财 `rankhandler.aspx` 的 `ft` 参数。场内 ETF 和 LOF 分类从同一场内接口取完整结果，在分页前筛选，用类别内总数计算页码。上游未提供该类别时显示空结果。`551xxx` 债券 ETF 归入沪市场内基金。

---

## 3. SQLite 迁移 `003_phase3_market_expansion.sql` 与跨时区监控

Phase 0/2 的 `watchlist` 与 `price_alerts` 已采用复合键 `(market, kind, symbol)`，扩展北交所/港美股/指数/ETF 无需改动旧表结构。迁移 v3 仅增量建表：

1. **`tick_cache_meta` + `tick_cache_rows`**：按 `(instrument_key, trade_date)` 存储已获取的升序分笔及 `fetched_at`（Unix 秒，`now - fetched_at < 300` 命中缓存）。
2. **`followed_funds`**：独立于股票自选的基金关注表（`code`、`name`、`fund_type`、`is_on_exchange`、`sort_order`、`added_at`、`removed_at` 软删除）。
3. **`market_calendar_cache`**：按 `(market, trade_date)` 缓存 CN（`timor.tech`）、HK（`100.HSI` 探针）与 US 交易日判定结果，减少网络开销。

### 3.1 后台批量报价分流与多市场预警时钟

- **并发分流（`monitor.rs`）**：每 5 秒将 `自选 ∪ 启用预警标的` 拆分为 **腾讯批取组**（`sh/sz/bj/r_hk`）、**新浪批取组**（美股 `gb_*`）与 **全球指数按需组** 并发拉取；单组失败仅上报 `partialError`，保留其余市场有效报价。
- **时区与夏令时（`alerts.rs` + `chrono-tz`）**：按标的所属市场判定交易时段、午休拦截及跨日冷却重置（以标的交易所交易日为准，而非本机日期）；美股自动识别 `America/New_York` 的 EST/EDT 切换，并明确区分常规盘（09:30–16:00）与盘前/盘后（04:00–09:30、16:00–20:00）。

---

## 4. Rust 模块架构与 Tauri IPC 契约

- **新增 Rust 模块（6 组）**：
  - `tdx_mac_ex.rs`：`ExKLine2`（`cat=31/48/74/62`）、`ExTickChart` 历史分时、`ExHistoryTransaction`。
  - `sina_quote.rs`：新浪美股 `gb_*` 批量实时报价（含 `[21]/[22]` 盘前盘后）与基金估值 `fu_*`。
  - `yahoo.rs`：Yahoo Finance `/v8/finance/chart` 港美不复权日线兜底。
  - `timeshare.rs` & `ticks.rs`：当日/历史/多日分时路由、分笔升序归一、分档与净流入计算、SQLite 5 分钟缓存。
  - `fund.rs` & `fund_kline.rs`：基金搜索、排行榜、3 级盘中估值链、非重入净值直读兜底及周/月净值合成。
- **扩展既有模块（7 个）**：`instrument.rs`、`tencent.rs`、`tdx_mac.rs`、`tdx_std.rs`、`eastmoney.rs`、`kline_router.rs`、`monitor.rs`/`alerts.rs`。
- **新增 / 扩展 Tauri IPC 命令**：
  - 扩展：`search_instruments`（多市场 + ETF 补充）、`quote_batch`（返回 `currency`、`volumeUnit`、`timezone`、`extendedQuote?`）。
  - 新增命令包括 `kline_page`（保留 `daily_kline` 兼容别名）、`timeshare_series`、`tick_transactions`、`search_funds`、`fund_ranking`、`fund_estimated_nav`、`fund_exchange_quote`、`fund_kline`、`fund_history_nav`、`follow_fund` 与 `unfollow_fund`。

---

## 5. 分批交付顺序与验收基线

按「先离线样本回放对齐旧版，再接入用户入口」拆为 4 个独立可回归子阶段：

| 子阶段 | 交付范围 | 核心验证点 |
| --- | --- | --- |
| **Phase 3A** | 全市场标的索引（BJ/HK/US/指数/ETF）、腾讯 `bj`/`r_hk` + 新浪 `gb_` 批量报价、CN/HK/US 时区与夏令时会话、前端市场过滤与美股盘前盘后条 | `000001.SZ` vs `000001.SH` 与 `02202.HK` vs `002202.SZ` 冲突测试；GB18030 多市场样本回放；美股 EST/EDT 与港股午休单测。 |
| **Phase 3B** | 10 周期 K 线、`tdx_mac_ex.rs`、`yahoo.rs`、客户端 10m/120m/半年聚合、分钟线时间戳游标与 5 维混源拦截、快捷指数条与动态复权规则 | HK/US/CSI `ExKLine2`、Global `100.*` 跳过 MAC、Yahoo 三条件守卫拦截、分钟线无重复分页回放。 |
| **Phase 3C** | 当日/历史/多日分时图（TDX 标准 / MAC / ExTickChart / 东财 `trends2` 粘性切域）、分笔升序归一、大中小单与净流入计算、SQLite 5 分钟缓存与强刷直取 | A 股 240 槽位时间轴、港美分时分笔回放、分档与净流入逐笔对照旧版、`push2his→push2delay` 切域与缓存 TTL/强刷单测。 |
| **Phase 3D** | 场内/场外基金搜索、自选持久化、排行榜、3 级估值链、场内非重入净值兜底、周/月净值合成与基金模式 UI；Phase 3 全市场真实上游抽查与 Windows 安装包终验 | 公布净值/估值/场内价三栏隔离、场内全失败无重入回归测试、周/月合成标识与 9 类标的真实上游覆盖报告。 |
