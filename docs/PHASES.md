# Rust Stock 分阶段交付路线图

[重写 Spec](GO-STOCK-REWRITE-SPEC.md) 定义产品范围、旧版数据源与行为基准。本路线图记录交付顺序和通过条件。首个可用版本的目标是让用户在 Windows 安装版完成沪深 A 股看盘和后台价位预警。

## 当前进度

**Phase 0、Phase 1（1A/1B）与 Phase 2（代码、离线测试、真实上游抽查、UI 核验及 Windows x64 NSIS 安装包）已完成，待本机运行 Phase 2 安装包完成桌面托盘与系统通知人工验收后即可进入 Phase 3（行情扩展）。**

- **Phase 0**：已有 Windows x64 安装包、`002241.SZ` 的腾讯实时报价、同一份 GB18030 样本的新旧回放，以及 SQLite 自选添加、移除和重启恢复。
- **Phase 1A**：已在 Rust 实现通达信 MAC（`KMSG_MACSYMBOLBARS = 0x122e`）日 K 协议编码、响应头与 zlib 解压解析、按实际返回条数（699 根）推进 `start` 偏移分页及前复权 / 不复权支持。基于基准提交 `b8535cbb0f876c51f8e2f0b5e24736357de4faef` 与锁定 `gotdx v0.0.0-20261104115407-efb26be10d62`，已完成 `002241.SZ` 最近一页（800 根）与更早一页（400 根）共 1,200 根前复权日 K 的离线逐条对照与真实上游只读抽查。 [验收记录](../README.md#旧版回放和上游检查) · [MAC 日 K 实现](../src-tauri/src/tdx_mac.rs)
- **Phase 1B**：已通过 Tauri 命令 `daily_kline` 将通达信 MAC 日 K 与分页能力接入 React + Lightweight Charts v5 看盘工作台（报价置顶、五档盘口弹窗、可调宽自选栏、K 线与成交量双窗格）。 [日 K 图表组件](../src/components/DailyKlineChart.tsx) · [分页合并逻辑](../src/kline.ts)
- **Phase 2（沪深 A 股可用版）**：已落地全量 5,151 只沪深 A 股索引与代码/名称/拼音实时联想搜索（`search_instruments`）、腾讯批量实时报价（`quote_batch`）与 5 秒后台推送（`quotes-updated` / `quotes-refresh-error` + 前端 `QuotesStore` 时间戳不回退与断网保底）、主 K 线首屏 5 级（`tdx-mac → eastmoney → sina → tencent → tdx`）与分页 3 级（`tdx-mac → eastmoney → tdx`）降级路由及混源拦截/定源重载、SQLite v2 迁移（`002_alerts.sql`）与价位预警引擎（4 类规则、有效价回退、交易时段与午休拦截、300 秒冷却与当日仅一次跨日恢复、盘外验证与测试通知）、系统托盘与窗口关闭确认（隐藏至托盘 vs 确认退出停止监控）及 Windows 原生通知点击回跳。32 项 Rust 离线测试、9 项前端离线测试、`cargo fmt/clippy`、`git diff --check`、6/7 真实上游只读抽查（东财 WAF 断连已如实记录并由降级链覆盖）、`1280×820` 工作台 UI 核验及 Windows x64 NSIS 安装包均已通过。 [设计规则](design/PHASE2-DESIGN.md) · [K 线路由](../src-tauri/src/kline_router.rs) · [价位预警](../src-tauri/src/alerts.rs) · [后台监控](../src-tauri/src/monitor.rs) · [托盘与通知](../src-tauri/src/tray.rs) · [验收记录](../README.md#旧版回放和上游检查)

建议将各阶段的代码、依赖锁文件、样本和项目文档持续纳入 Git 基线，便于后续定位数据行为变化。

## 交付顺序

| Phase | 交付 | 通过条件 |
| --- | --- | --- |
| 0 样机 | Windows 安装、单只 A 股报价、SQLite 自选 | 腾讯样本的新旧解析一致，自选跨重启可恢复。 |
| 1 日 K 与分页 | 通达信 MAC 前复权日 K、向左翻历史、基础图表 | 同一标的和历史区间的新旧结果一致，向左翻页得到更早且无重复的记录，图表显示实际来源。 |
| 2 沪深 A 股可用版 | 沪深 A 股搜索、多只自选、报价刷新、日 K 降级、价位预警与托盘运行 | 在安装版完成搜索、加自选、看 K 线、隐藏至托盘、收到一次预警的完整链路。 |
| 3 行情扩展 | 北交所、港美股、指数、ETF、基金、多周期、分时与分笔 | 逐市场比对标的编码、实际来源、降级、复权、时区和量额单位。场内成交与场外净值分别核验。 |
| 4 研究与记录 | 市场看板、资金流、快讯与政策新闻、龙虎榜、异动、指标、扫描、规则回测、交易日志和操作计划 | 行情页面按入口校验来源，信号、回测、收益和流水用固定样本对照旧版。按看板、监控与记录分别交付。 |
| 5 合约与执行 | 币安、Bitget、OKX 公开合约行情，OKX 账户与规则执行 | 按交易所验收公开行情。账户与执行用模拟盘验证委托、撤单和重启恢复，再单独验收实盘环境。 |

## 阶段记录与下一项工作

### Phase 1A / 1B（已验收）

已完成 `002241.SZ` 通达信 MAC 日 K 取数对照（1,200 根）与 Lightweight Charts v5 看盘工作台图表接入，详情见 [README 验收记录](../README.md#旧版回放和上游检查)。

### Phase 2 沪深 A 股可用版（开发、测试与打包已完成，待本机安装版终验）

- **已完成**：
  - 标的索引与搜索：[instrument.rs](../src-tauri/src/instrument.rs)（内嵌 [cn_a_shares.tsv](../src-tauri/data/cn_a_shares.tsv) 5,151 只沪深 A 股）。
  - 多只自选与批量刷新：[tencent.rs](../src-tauri/src/tencent.rs)、[monitor.rs](../src-tauri/src/monitor.rs)、[quotes.ts](../src/quotes.ts)。
  - 日 K 降级链与切源重载：[eastmoney.rs](../src-tauri/src/eastmoney.rs)、[sina_kline.rs](../src-tauri/src/sina_kline.rs)、[tencent_kline.rs](../src-tauri/src/tencent_kline.rs)、[tdx_std.rs](../src-tauri/src/tdx_std.rs)、[kline_router.rs](../src-tauri/src/kline_router.rs)、[kline.ts](../src/kline.ts)。
  - 价位预警、托盘与通知：[002_alerts.sql](../src-tauri/migrations/002_alerts.sql)、[alerts.rs](../src-tauri/src/alerts.rs)、[tray.rs](../src-tauri/src/tray.rs)、[AlertModal.tsx](../src/components/AlertModal.tsx)、[CloseConfirmModal.tsx](../src/components/CloseConfirmModal.tsx)。
  - 交付安装包：`src-tauri/target/release/bundle/nsis/Rust Stock_0.1.0_x64-setup.exe`（2.94 MiB）。
- **人工安装版终验清单**：运行上述 NSIS 安装包完成「搜索沪深 A 股 → 加入多只自选 → 查看日 K 与向左翻历史 → 创建价位预警（或测试通知）→ 隐藏至托盘 → 收到 Windows 原生通知 → 点击通知/托盘定位回到目标标的 → 确认退出停止监控」。

### Phase 3 行情扩展（设计已完成，待 Phase 2 安装版终验后按 3A–3D 推进）

在 Phase 2 安装版终验通过后，按 [重写 Spec](GO-STOCK-REWRITE-SPEC.md) 与 [Phase 3 设计规则](design/PHASE3-DESIGN.md)（[交互原型与路由推演器](design/phase3-market-expansion.html)）分 3A–3D 四批扩展北交所、港股、美股、指数、ETF 与场外基金，补齐多周期 K 线（分钟/周/月/季/年）、分时图与全量分笔成交，并逐市场比对编码、数据源降级、复权、时区与量额单位。

阶段验收记录应给出运行命令、固定输入、实际数据源和通过结果。上游异常与离线测试结果分别记录，方便下次接续。
