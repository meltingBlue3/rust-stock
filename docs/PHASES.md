# Rust Stock 分阶段交付路线图

[重写 Spec](GO-STOCK-REWRITE-SPEC.md) 定义产品范围、旧版数据源与行为基准。本路线图记录交付顺序和通过条件。首个可用版本的目标是让用户在 Windows 安装版完成沪深 A 股看盘和后台价位预警。

## 当前进度

**Phase 0、Phase 1、Phase 2、Phase 3A–3D 和 Phase 4A–4E 已实现。** [Phase 4A 验收记录](verification/PHASE-HISTORY.md#8-phase-4a-市场看板验收2026-11-28) · [Phase 4B 验收记录](verification/PHASE-HISTORY.md#9-phase-4b-资讯与异动验收2026-11-30) · [Phase 4C 验收记录](verification/PHASE-HISTORY.md#10-phase-4c-图表与信号监控验收) · [Phase 4D 验收记录](verification/PHASE-HISTORY.md#11-phase-4d-扫描与回测验收2026-12-01) · [Phase 4E 验收记录](verification/PHASE-HISTORY.md#12-phase-4e-交易与计划验收)

- **Phase 0**：已有 Windows x64 安装包、`002241.SZ` 的腾讯实时报价、同一份 GB18030 样本的新旧回放，以及 SQLite 自选添加、移除和重启恢复。
- **Phase 1A**：已在 Rust 实现通达信 MAC（`KMSG_MACSYMBOLBARS = 0x122e`）日 K 协议编码、响应头与 zlib 解压解析、按实际返回条数（699 根）推进 `start` 偏移分页及前复权 / 不复权支持。基于基准提交 `b8535cbb0f876c51f8e2f0b5e24736357de4faef` 与锁定 `gotdx v0.0.0-20261104115407-efb26be10d62`，已完成 `002241.SZ` 最近一页（800 根）与更早一页（400 根）共 1,200 根前复权日 K 的离线逐条对照与真实上游只读抽查。 [验收记录](verification/PHASE-HISTORY.md#旧版回放和上游检查) · [MAC 日 K 实现](../src-tauri/src/tdx_mac.rs)
- **Phase 1B**：已通过 Tauri 命令 `daily_kline` 将通达信 MAC 日 K 与分页能力接入 React + Lightweight Charts v5 看盘工作台（报价置顶、五档盘口弹窗、可调宽自选栏、K 线与成交量双窗格）。 [日 K 图表组件](../src/components/DailyKlineChart.tsx) · [分页合并逻辑](../src/kline.ts)
- **Phase 2（沪深 A 股可用版）**：已落地全量 5,151 只沪深 A 股索引与代码/名称/拼音实时联想搜索（`search_instruments`）、腾讯批量实时报价（`quote_batch`）与 5 秒后台推送、主 K 线首屏 5 级与分页 3 级降级路由、SQLite v2 迁移（`002_alerts.sql`）与价位预警引擎、系统托盘与窗口关闭确认及 Windows 原生通知点击回跳，并产出 Windows x64 NSIS 安装包。 [设计规则](design/PHASE2-DESIGN.md) · [K 线路由](../src-tauri/src/kline_router.rs) · [价位预警](../src-tauri/src/alerts.rs) · [后台监控](../src-tauri/src/monitor.rs) · [托盘与通知](../src-tauri/src/tray.rs)
- **Phase 3A（多市场标的体系、北/港/美/指数/ETF 实时行情与跨时区预警）**：已从旧版基线 `b8535cbb0f876c51f8e2f0b5e24736357de4faef` 提取并内嵌 24,423 条多市场静态种子（沪深 5,151 + 北交所 267 + 港股 4,420 + 美股 14,500 + 沪深北/中证/海外指数与场内 ETF 85，含有效前缀动态兜底与 `(market, kind, symbol)` 复合主键防碰撞）、扩展腾讯 `bj*` / `r_hk*` / 指数 / 3 位小数 ETF 与全球指数适配器、新增新浪美股 `gb_*` 含盘前/盘后与美东夏令时转换适配器、完成并发多市场批量路由器与物理 K 线市场隔离守卫（严禁港/美/中证/海外落入 TDX MAC 主链）、新增 SQLite v3 迁移（`003_phase3_market_expansion.sql`）与 `chrono-tz` 跨时区交易时段/节假日缓存，并升级前端多市场筛选栏、徽章、币种精度、美股盘前盘后条、盘口降级与实时交易状态指示灯。44 项 Rust 离线测试、13 项前端离线测试、`cargo fmt/clippy`、`npm run build`、`git diff --check` 及 8/9 真实上游只读抽查（含 `live_sina_us_batch_quote` 与 8 市场并发 `live_multimarket_batch_quote`，仅东财 WAF 断连为已知上游限制）全部通过。 [设计规则](design/PHASE3-DESIGN.md) · [新浪美股适配器](../src-tauri/src/sina_quote.rs) · [多市场索引](../src-tauri/src/instrument.rs) · [验收记录](verification/PHASE-HISTORY.md#4-phase-3a-多市场标的与实时行情验收2026-11-27)
- **Phase 3B（10 周期多周期 K 线与跨市场历史 K 线）**：已落地统一周期模型（10 主周期 `1m/5m/15m/30m/60m/day/week/month/quarter/year` + 3 聚合周期 `10m/120m/半年`）与 `kline_page` 命令（保留 `daily_kline` 兼容别名），新增通达信 MAC Ex（`ExLogin 0x2454` + `ExKLine2 0x2489`，port `7727`，699 步长翻页，覆盖港股主板/创业板、美股与中证指数）与 Yahoo Finance 日 K 兜底（严格 3 条件守卫：`HK/US` 个股 + 日 K + 不复权），扩展通达信 MAC / 通达信标准 / 东财 / 新浪 / 腾讯多周期与跨市场能力，升级前端 10 周期选择栏、大盘指数速览条（上证/创业板/科创50/北证50）、Lightweight Charts v5 UTC 墙钟分钟渲染、分钟 `YYYYMMDDHHmmss` 游标翻页、动态复权显隐与 5 维混源保护（`instrumentKey/code, period, source, actualAdjust, synthetic`）。54 项 Rust 离线测试（含 13 份实帧/真实 JSON 样本回放）、15 项前端离线测试、`cargo fmt/clippy`、`npm run build`、`git diff --check` 及 10/11 真实上游只读抽查（含 `live_tdx_mac_ex_hk_us_csi_kline` 与 `live_yahoo_hk_and_us_daily_kline`，仅东财 WAF 断连为已知上游限制）全部通过。 [周期模型](../src-tauri/src/kline.rs) · [通达信 MAC Ex](../src-tauri/src/tdx_mac_ex.rs) · [Yahoo 兜底](../src-tauri/src/yahoo.rs) · [K 线路由](../src-tauri/src/kline_router.rs) · [验收记录](verification/PHASE-HISTORY.md#5-phase-3b-多周期与跨市场历史-k-线验收2026-11-27)
- **Phase 3C（当日/历史/多日分时图与分笔成交）**：已新增 `timeshare.rs`（当日 / 历史日期 / 3 日 / 5 日分时路由与非交易日自动跳过）与 `ticks.rs`（分笔升序归一、上限 50,000 笔、4 档超大/大/中/小单与分钟对齐累计净流入、SQLite `tick_cache_meta`/`tick_cache_rows` 5 分钟 TTL 缓存与 `skipCache` 原子覆盖），扩展 `tdx_std.rs`（`0x0537`/`0x0feb`/`0x0fc5`/`0x0fc6`，含 3 位小数 ETF `base_unit=1000`）、`tdx_mac.rs`（`MACTickCharts 0x123e` 与 `MACTransactions 0x122f` 并物理隔离于 `SH/SZ/BJ`，实测验证 MAC 对 `MarketHK=3` 存在错映射至深市 `000700.SZ` 问题）、`tdx_mac_ex.rs`（`0x248b`/`0x248c`/`0x2412` 覆盖港/美/中证分时与港美分笔，含收盘零价前值延续、美股交易所时区归一与港美股分笔样本标识）、`eastmoney.rs`（`trends2` + `push2his ↔ push2delay` 粘性主备切域）、`tencent.rs`（`minute/query` & `UsMinute/query`）与 `yahoo.rs`（海外全局指数 1m 兜底），并通过 `timeshare_series` / `tick_transactions` Tauri 命令接入前端 `TimesharePanel.tsx`（切至「分时」不销毁已加载 K 线、高分屏 Canvas 价格/VWAP/昨收/午休分隔/成交量/4 档净流入三联图、可折叠右侧分笔明细与缓存/强刷直取控制）。70 项 Rust 离线测试（新增 25 份实帧/JSON 样本回放与缓存/分档/切域测试）、20 项前端离线测试、`cargo fmt/clippy`、`npm run build`、`git diff --check` 及 Phase 3C 跨市场真实上游只读抽查（`002241.SZ` 1d/3d + 4,777 笔分笔与 5m 缓存命中、`510300.SH` 3 位小数 ETF + 4,899 笔、`920799.BJ`、`000001.SH` 指数无分笔保护、`00700.HK`、`AAPL.US`、`930599.CSI`、`100.NDX`、`100.HSI`）全部通过。 [分时路由](../src-tauri/src/timeshare.rs) · [分笔与缓存](../src-tauri/src/ticks.rs) · [分时前端组件](../src/components/TimesharePanel.tsx) · [验收记录](verification/PHASE-HISTORY.md#6-phase-3c-分时图与分笔成交验收2026-11-27)

建议将各阶段的代码、依赖锁文件、样本和项目文档持续纳入 Git 基线，便于后续定位数据行为变化。

## 交付顺序

| Phase | 交付 | 通过条件 |
| --- | --- | --- |
| 0 样机 | Windows 安装、单只 A 股报价、SQLite 自选 | 腾讯样本的新旧解析一致，自选跨重启可恢复。 |
| 1 日 K 与分页 | 通达信 MAC 前复权日 K、向左翻历史、基础图表 | 同一标的和历史区间的新旧结果一致，向左翻页得到更早且无重复的记录，图表显示实际来源。 |
| 2 沪深 A 股可用版 | 沪深 A 股搜索、多只自选、报价刷新、日 K 降级、价位预警与托盘运行 | 在安装版完成搜索、加自选、看 K 线、隐藏至托盘、收到一次预警的完整链路。 |
| 3 行情扩展 | 北交所、港美股、指数、ETF、基金、多周期、分时与分笔 | 逐市场比对标的编码、实际来源、降级、复权、时区和量额单位。场内成交与场外净值分别核验。 |
| 4 研究与记录 | 分 4A–4E 交付市场看板、资讯与异动、图表与监控、扫描与回测、交易记录与操作计划 | 各批独立验收。行情页面按入口核对旧版数据源与请求口径，信号、回测、收益和流水用固定样本对照旧版。 |
| 5 合约与执行 | 币安、Bitget、OKX 公开合约行情，OKX 账户与规则执行 | 按交易所验收公开行情。账户与执行用模拟盘验证委托、撤单和重启恢复，再单独验收实盘环境。 |

## 阶段记录与下一项工作

### Phase 1A / 1B（已验收）

已完成 `002241.SZ` 通达信 MAC 日 K 取数对照（1,200 根）与 Lightweight Charts v5 看盘工作台图表接入，详情见 [README 验收记录](verification/PHASE-HISTORY.md#旧版回放和上游检查)。

### Phase 2 沪深 A 股可用版（开发、测试与打包已完成，待本机安装版终验）

- **已完成**：
  - 标的索引与搜索：[instrument.rs](../src-tauri/src/instrument.rs)（内嵌 [cn_a_shares.tsv](../src-tauri/data/cn_a_shares.tsv) 5,151 只沪深 A 股）。
  - 多只自选与批量刷新：[tencent.rs](../src-tauri/src/tencent.rs)、[monitor.rs](../src-tauri/src/monitor.rs)、[quotes.ts](../src/quotes.ts)。
  - 日 K 降级链与切源重载：[eastmoney.rs](../src-tauri/src/eastmoney.rs)、[sina_kline.rs](../src-tauri/src/sina_kline.rs)、[tencent_kline.rs](../src-tauri/src/tencent_kline.rs)、[tdx_std.rs](../src-tauri/src/tdx_std.rs)、[kline_router.rs](../src-tauri/src/kline_router.rs)、[kline.ts](../src/kline.ts)。
  - 价位预警、托盘与通知：[002_alerts.sql](../src-tauri/migrations/002_alerts.sql)、[alerts.rs](../src-tauri/src/alerts.rs)、[tray.rs](../src-tauri/src/tray.rs)、[AlertModal.tsx](../src/components/AlertModal.tsx)、[CloseConfirmModal.tsx](../src/components/CloseConfirmModal.tsx)。
  - 交付安装包：`src-tauri/target/release/bundle/nsis/Rust Stock_0.1.0_x64-setup.exe`（2.94 MiB）。
- **人工安装版终验清单**：运行上述 NSIS 安装包完成「搜索沪深 A 股 → 加入多只自选 → 查看日 K 与向左翻历史 → 创建价位预警（或测试通知）→ 隐藏至托盘 → 收到 Windows 原生通知 → 点击通知/托盘定位回到目标标的 → 确认退出停止监控」。

### Phase 3 行情扩展（3A–3D）

按 [重写 Spec](GO-STOCK-REWRITE-SPEC.md) 与 [Phase 3 设计规则](design/PHASE3-DESIGN.md)（[交互原型与路由推演器](design/phase3-market-expansion.html)）分 3A–3D 四批推进：

- **Phase 3A（已完成验收）**：
  - 静态种子数据与复合主键索引：[instrument.rs](../src-tauri/src/instrument.rs)，内嵌 [cn_a_shares.tsv](../src-tauri/data/cn_a_shares.tsv)（5,151）、[bj_stocks.tsv](../src-tauri/data/bj_stocks.tsv)（267）、[hk_stocks.tsv](../src-tauri/data/hk_stocks.tsv)（4,420）、[us_stocks.tsv](../src-tauri/data/us_stocks.tsv)（14,500）、[indices_etfs.tsv](../src-tauri/data/indices_etfs.tsv)（85），支持 `000001.SZ` 与 `000001.SH`、`02202.HK` 与 `002202.SZ` 无碰撞共存。
  - 多市场实时报价路由：[tencent.rs](../src-tauri/src/tencent.rs)（沪/深/北/港/指数/ETF 及全球指数）、[sina_quote.rs](../src-tauri/src/sina_quote.rs)（美股 `gb_*` 常规 + 盘前/盘后 + CST→美东夏令时转换），单轮 `tokio::join!` 并发聚合与局部失败隔离。
  - SQLite v3 与跨时区预警：[003_phase3_market_expansion.sql](../src-tauri/migrations/003_phase3_market_expansion.sql)、[watchlist.rs](../src-tauri/src/watchlist.rs)、[alerts.rs](../src-tauri/src/alerts.rs)（`chrono-tz` 沪深北/港/美时段、午休拦截、EST/EDT 自动切换、交易所本地日期跨日重置与节假日缓存）。
  - 物理 K 线隔离与多市场前端：[kline_router.rs](../src-tauri/src/kline_router.rs)（严禁 HK/US/CSI/GLOBAL 落入 TDX MAC 主链）、[quotes.ts](../src/quotes.ts)、[App.tsx](../src/App.tsx)、[DailyKlineChart.tsx](../src/components/DailyKlineChart.tsx)、[AlertModal.tsx](../src/components/AlertModal.tsx)。
  - 验收详情见 [README Phase 3A 验收记录](verification/PHASE-HISTORY.md#4-phase-3a-多市场标的与实时行情验收2026-11-27)。
- **Phase 3B（已完成验收）**：
  - 多周期模型与统一路由：[kline.rs](../src-tauri/src/kline.rs)、[kline_router.rs](../src-tauri/src/kline_router.rs)、[commands.rs](../src-tauri/src/commands.rs)（`kline_page` + 兼容 `daily_kline`），覆盖 10 主周期（`1m/5m/15m/30m/60m/day/week/month/quarter/year`）+ 3 聚合周期（`10m/120m/半年`）与分钟游标 `YYYYMMDDHHmmss`。
  - 跨市场历史 K 线适配器：[tdx_mac_ex.rs](../src-tauri/src/tdx_mac_ex.rs)（`ExLogin 0x2454` + `ExKLine2 0x2489`，港股主板 `31` / 创业板 `48`、美股 `74`、中证指数 `62`）、[yahoo.rs](../src-tauri/src/yahoo.rs)（3 条件守卫日 K 兜底），以及 [tdx_mac.rs](../src-tauri/src/tdx_mac.rs)、[tdx_std.rs](../src-tauri/src/tdx_std.rs)、[eastmoney.rs](../src-tauri/src/eastmoney.rs)、[sina_kline.rs](../src-tauri/src/sina_kline.rs)、[tencent_kline.rs](../src-tauri/src/tencent_kline.rs) 的多周期/跨市场扩展。
  - 前端多周期与混源保护：[kline.ts](../src/kline.ts)、[DailyKlineChart.tsx](../src/components/DailyKlineChart.tsx)、[App.tsx](../src/App.tsx)、[quotes.ts](../src/quotes.ts)（10 周期选择栏、大盘指数速览条、UTC 墙钟分钟渲染、动态复权显隐、`tdx-mac-ex` 复权降级提示条与 5 维混源保护）。
  - 验收详情见 [README Phase 3B 验收记录](verification/PHASE-HISTORY.md#5-phase-3b-多周期与跨市场历史-k-线验收2026-11-27)。
- **Phase 3C（已完成验收）**：
  - 分时与分笔协议扩展：[tdx_std.rs](../src-tauri/src/tdx_std.rs)（`0x0537` 当日分时、`0x0feb` 历史分时、`0x0fc5`/`0x0fc6` 600 笔/页全量分笔）、[tdx_mac.rs](../src-tauri/src/tdx_mac.rs)（仅限 `SH/SZ/BJ` 的 `MACTickCharts 0x123e` 多日分时与 `MACTransactions 0x122f` 秒级分笔）、[tdx_mac_ex.rs](../src-tauri/src/tdx_mac_ex.rs)（港/美/中证 `0x248b`/`0x248c` 分时与 `0x2412` 港美分笔）、[eastmoney.rs](../src-tauri/src/eastmoney.rs)（`trends2` + `push2his ↔ push2delay` 粘性切域）、[tencent.rs](../src-tauri/src/tencent.rs)（`minute/query` & `UsMinute/query`）与 [yahoo.rs](../src-tauri/src/yahoo.rs)（海外指数 1m 兜底）。
  - 领域路由、资金分档与 SQLite 5 分钟缓存：[timeshare.rs](../src-tauri/src/timeshare.rs)、[ticks.rs](../src-tauri/src/ticks.rs)、[commands.rs](../src-tauri/src/commands.rs)（`timeshare_series` & `tick_transactions`），支持超大/大/中/小单 4 档统计、分钟对齐累计净流入、50,000 笔上限、5 分钟 SQLite 缓存与「⚡ 强刷直取」原子覆盖。
  - 前端分时分笔工作台：[timeshare.ts](../src/timeshare.ts)、[TimesharePanel.tsx](../src/components/TimesharePanel.tsx)、[DailyKlineChart.tsx](../src/components/DailyKlineChart.tsx)、[App.tsx](../src/App.tsx)（切换「分时」保留已加载 K 线状态、当日/历史/3日/5日模式、高分屏 Canvas 三联图含午休与跨日分隔、右侧可折叠分笔与大单筛选表、盘中 10s 自动增量刷新与指数无分笔提示）。
  - 验收详情见 [README Phase 3C 验收记录](verification/PHASE-HISTORY.md#6-phase-3c-分时图与分笔成交验收2026-11-27)。
- **Phase 3D（基金双轨与终验打包）**：
  - [基金搜索与报价](../src-tauri/src/fund.rs)接入东方财富基金搜索、开放式与场内排行、`fundgz → sina fu_ → fundmobapi` 估值链和 `followed_funds` 软删除持久化。
  - [基金趋势路由](../src-tauri/src/fund_kline.rs)依次尝试新浪、东方财富和腾讯场内行情，全部失败后直读公布净值。场外趋势与基金历史净值直读 `/f10/lsjz → pingzhongdata`，按交易日期生成日、ISO 周与月序列。
  - [基金工作台](../src/components/FundWorkbench.tsx)提供三种报价的来源与有效时间、基金关注、排行榜、单位与累计净值、历史翻页及合成标识。九类标的抽查结果与 Windows 安装记录见 [README](verification/PHASE-HISTORY.md#7-phase-3d-基金工作台与-phase-3-上游验收2026-11-28)。

### Phase 4 研究与记录

以 [重写 Spec](GO-STOCK-REWRITE-SPEC.md) 和其中固定的旧版提交为准。每批交付前用同一份样本核对旧版的请求参数、字段、时间和计算结果，另行记录实际使用的数据源及在线抽查结果。

| 批次 | 交付 | 通过条件 |
| --- | --- | --- |
| **4A 市场看板（已实现）** | 财联社市场快照及历史回放，个股资金流、行业与概念资金流排行、趋势和成分股下钻 | 对照同一份上游样本的交易日、涨跌家数、金额单位和排序。重启后能按交易日回放已有快照。成分股能按正确市场和代码打开现有股票工作台。 |
| **4B 市场资讯与异动（已实现）** | 快讯、政策新闻、公告与研报，龙虎榜、游资席位与涨停梯队，东方财富和通达信两路异动及统计 | 核对资讯的来源、原文、发布时间和去重。用固定交易日对照龙虎榜和异动统计，验证通达信各市场首轮基线及分页失败后的续读。 |
| **4C 图表与信号监控（已实现）** | 集合竞价、K 线指标与画线、独立监控池、信号流水、收益统计、托盘与通知 | 集合竞价按市场核对旧路由。同一批 K 线在图表和后台产生相同的信号，重跑时去重。重启后恢复画线和监控配置，隐藏至托盘后继续监控。 [UI 设计](design/PHASE4C-DESIGN.md) |
| **4D 扫描与回测（已实现）** | 行情条件筛选、全市场买卖点扫描、MASS 扫描与规则回测，保留进度、取消和结果导出 | 按旧版入口核对行情来源、板块与概念映射、复权和回看区间。用固定样本比对命中、买卖配对、收益和未平仓结果，验证扫描可取消。 [UI 设计](design/PHASE4D-DESIGN.md) |
| **4E 交易记录（已实现）** | 手工交易日志、盈亏统计、Excel 导入与模板、操作计划和盘中提醒，补齐自选分组、排序、概念标签、成本与持仓 | 用包含部分卖出和费用的固定流水对照 FIFO 盈亏。重启后恢复自选分组及持仓、交易记录和计划状态。验证计划按旧规则触发提醒。 [UI 设计](design/PHASE4E-DESIGN.md) |

#### 4A 首个交付

1. 按旧版请求财联社市场快照（x-quote.cls.cn/quote/index/home），从涨跌家数开始，完成看板展示、SQLite 持久化和按交易日回放。实现前在技术设计中明确交易日口径、快照时间、重复采集处理和样本来源。
2. 用同一份原始响应对照新旧解析，验证重复采集、重启恢复、日期无记录和上游失败。界面显示实际来源与快照时间，可区分实时、历史、无记录和刷新失败。
3. 首条链路验收后接入东方财富行业与概念资金流及成分股下钻，再补齐个股资金流。各入口沿用 Spec 中对应的供应商和请求参数。

首版 UI 设计沿用[现有工作台原型](design/workbench.html)。重点画清股票、基金与市场看板的入口、实时与历史切换、数据时间与来源、空状态和刷新失败，以及从板块进入成分股再打开股票的路径。

阶段验收记录应给出运行命令、固定输入、实际数据源和通过结果。上游异常与离线测试结果分别记录，方便下次接续。
