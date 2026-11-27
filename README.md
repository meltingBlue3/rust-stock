# Rust Stock

go-stock 重写 Spec 的 Phase 0、Phase 1（1A/1B）、Phase 2（沪深 A 股可用版）、Phase 3A（多市场标的体系、北/港/美/指数/ETF 实时行情与跨时区预警）与 **Phase 3B（10 周期多周期 K 线与港/美/中证/海外跨市场历史 K 线）** 实现。Windows 桌面应用基于 Tauri 2 + React + TypeScript + Lightweight Charts v5 构建，现已支持：

- **全量多市场基础资料与复合主键检索**：内嵌自旧版基线提取的 **24,423** 条静态种子（沪深 A 股 5,151 + 北交所 267 + 港股 4,420 + 美股 14,500 + 沪深北/中证/海外指数与场内 ETF 85）并支持有效前缀动态兜底，采用 `(market, kind, symbol)` 复合主键彻底隔离同号碰撞（如 `000001.SZ` 平安银行 vs `000001.SH` 上证指数、`02202.HK` 万科企业 vs `002202.SZ` 金风科技），支持跨市场代码、别名（`bj830799` / `r_hk00700` / `gb_aapl` / `100.NDX`）、中文名称与拼音首字母联想搜索（`search_instruments`）。
- **多市场并发批量实时报价与 5 秒定时推送**：
  - 腾讯行情（`qt.gtimg.cn`）覆盖沪/深/北 A 股（五档盘口 + 2 位小数）、港股 `r_hk*`（无五档盘口、自动识别 2/3 位小数、隔离 52 周低点字段不误作量比）、沪深北指数（点位无币种）与场内 ETF（3 位小数 + 五档盘口），叠加腾讯全球指数（`qt.gtimg.cn` 富行情 + `indexRankDetail2` 兜底）；
  - 新浪美股（`hq.sinajs.cn` `gb_*`）覆盖美股常规报价 + 盘前/盘后扩展行情（`[21]/[22]/[23]/[24]`），自动将响应中的北京时间 `fields[3]` 经 `chrono-tz` 转换为 `America/New_York` 美东当地时间（自动适应 EST/EDT 夏令时）；
  - 东财中证指数快照（`90.*`）单独隔离并发拉取；Rust 后台任务每 5 秒通过 `tokio::join!` 并发刷新「自选 ∪ 启用预警标的」，按子源局部失败隔离并通过 `market-sessions-updated` 独立推送 `CN / HK / US` 实时交易时段状态。
- **多周期 K 线、通达信 MAC Ex / Yahoo 跨市场历史 K 线与 5 维混源保护**：
  - 全链路新增 Tauri IPC 命令 `kline_page`（兼容保留 `daily_kline` 别名），支持 10 个主周期（`1m / 5m / 15m / 30m / 60m / 日 / 周 / 月 / 季 / 年`）与 3 个聚合周期（`10m = 1m×10`、`120m = 60m×2`、`半年 = 周×26`），分钟 K 统一采用 `YYYY-MM-DD HH:MM` 时间戳与 `YYYYMMDDHHmmss`（`oldest - 1 min`）游标翻页；
  - 沪深北 A 股、指数与场内 ETF 支持按周期裁剪的多级降级链（`tdx-mac → eastmoney → sina → tencent → tdx`，其中新浪仅覆盖分钟/日/周、腾讯仅覆盖日/周/月）；
  - 港股（主板 `cat=31` / 创业板 `08*` `cat=48`）、美股（`cat=74`）与中证指数（`cat=62`）通过新增 `src-tauri/src/tdx_mac_ex.rs`（`ExLogin 0x2454` + `ExKLine2 0x2489`，port `7727`，699 根实返步长翻页）直连主链，并辅以东方财富跨市场 `secid`（`128.` / `105-107.` / `90.` / `100.`）与新增 `src-tauri/src/yahoo.rs`（严格 3 条件守卫：仅 `(HK | US) && kind == "stock" && period == Day && requested_adjust == None`，自动转换 `00700 → 0700.HK` 与交易所时区）；各市场路由继续物理隔离，前端实施 5 维分页兼容性校验（`instrumentKey/code, period, source, actualAdjust, synthetic`）、分钟/ETF/指数/中证/海外动态隐藏复权切换，并提供顶栏「大盘指数速览条」（上证/创业板/科创50/北证50）。
- **多市场价位预警、SQLite v3 迁移与系统托盘运行**：SQLite 自动从 v1/v2 无损升级至 **v3**（`003_phase3_market_expansion.sql`：预建 `tick_cache_meta`、`tick_cache_rows`、`followed_funds`、`market_calendar_cache`），预警引擎基于 `chrono-tz` 分别判定沪深北（含午休 11:30–13:00 拦截）、港股（09:00–12:00 / 13:00–16:10 HKT，午休拦截）与美股（美东 04:00–20:00 含盘前盘后与夏令时自动切换）交易时段并按交易所本地日期重置「当日仅一次」额度，支持多币种（`¥` / `HK$` / `$` / `点`）通知与点击回跳定位。美股盘前盘后预警使用相应时段的有效报价和行情时间。缺少来源时间的行情显示「行情时间未知」，未覆盖的交易所显示「交易时段未知」，两类数据均跳过常规预警。

## 项目文档

- [重写 Spec](docs/GO-STOCK-REWRITE-SPEC.md) 包含产品范围、数据源路由、技术栈和验收口径
- [分阶段路线图](docs/PHASES.md) 包含已完成进度及下一项工作
- [Phase 2 状态与切源设计](docs/design/PHASE2-DESIGN.md) 包含多股状态分层、降级切源规则与托盘预警设计
- [Phase 3 多市场扩展设计](docs/design/PHASE3-DESIGN.md) 包含 3A–3D 编码规则、多市场路由矩阵、时区与节假日缓存设计（[交互原型](docs/design/phase3-market-expansion.html)）

## 开发和打包

Windows 需要 Rust MSVC、Microsoft C++ Build Tools、WebView2 和 Node.js。见 [Tauri 前置条件](https://v2.tauri.app/start/prerequisites/#windows) 和 [Windows 安装包](https://v2.tauri.app/distribute/windows-installer/)。

```powershell
npm ci
npm run tauri dev
npm run tauri build
```

x64 NSIS 安装包输出到 `src-tauri/target/release/bundle/nsis`。应用首次启动会在 `%LOCALAPPDATA%\com.ruststock.desktop\stock.sqlite3` 初始化数据库（旧 Phase 0/1 的 v1 库自动无损升级至 v2），同一用户重启后恢复自选、预警规则与设置；移除自选和删除预警均保留软删除时间 `removed_at`。

## 旧版回放和上游检查

以 go-stock 提交 `b8535cbb0f876c51f8e2f0b5e24736357de4faef` 为基准。

### 1. 沪深 A 股索引与腾讯单股/批量报价（Phase 0 / Phase 2）

- 标的资料提取自旧仓库 `build/stock_basic.json`（5,418 条原始记录中筛出 5,151 只沪深 A 股，剔除 267 只北交所标的），以制表符文件 `src-tauri/data/cn_a_shares.tsv` 内嵌编译，保留前导零（如 `000001.SZ`、`002241.SZ`）。
- 请求路径、参数与请求头对应 `backend/data/stock_data_api.go` 的 `GetStockCodeRealTimeData`。适配器默认直连，单次超时 15 秒；批量接口按每批 100 只分段拼接 `q=sz002241,sh600519,...`。
- 离线样本：
  - `src-tauri/tests/fixtures/tencent-sz002241.gb18030`：旧版 `TestParseTxStockData` 样本（`2025-05-09 09:42:09`、现价 `21.92`、昨收 `22.27`、量比 `2.57` 与五档盘口完全一致）。
  - `src-tauri/tests/fixtures/tencent-batch-sz002241-sh600519.gb18030`：真实多股 GB18030 批量响应回放（顺序保持、跳过空槽位 `v_sz000001=""`）。

### 2. 通达信 MAC 与 5 级日 K 降级源（Phase 1A / Phase 2）

- **通达信 MAC（`src-tauri/src/tdx_mac.rs`）**：对应旧 `GetMACKLineData` / `GetMACKLineDataBefore` / `macSymbolBarsPaged` 及锁定 `gotdx v0.0.0-20261104115407-efb26be10d62`（`0x122e`，699 根分片边界衔接，5 秒总超时）。离线对照 `mac-sz002241-daily-qfq-expected.json`（第一页 800 根 `2023-08-08 ~ 2026-11-26` + 第二页 400 根 `2021-12-14 ~ 2023-08-07`，1,200 根逐条一致；前复权 `2023-08-08` 收 `16.99` vs 不复权 `17.89`）。
- **东方财富（`src-tauri/src/eastmoney.rs`）**：对齐旧 `backend/data/eastmoney_kline_api.go`（`fqt`: `qfq=1/hfq=2/none=0`、`end` 截止分页、`lmt = limit + 1`、`f56` 手数 × 100 换算为股、错代码/HTML/非零 `rc` 拦截、短超时快速降级）。离线样本 `eastmoney-sz002241-sample.json`。
- **新浪财经（`src-tauri/src/sina_kline.rs`）**：对齐旧 `backend/data/sina_kline_api.go` JSONP 响应（`actualAdjust = qfq`、成交量单位为股、`hasMore = false`、显式拒绝 `before` 分页），并在盘中（交易日 09:30 后）按旧版逻辑通过 `hq.sinajs.cn` 尽力补齐当日 K 线（成交量统一保持为股）。离线样本 `sina-sz002241-daily-recent.jsonp`（真实捕获 `002241.SZ` 30 根，2026-11-26 成交量 `55,013,560` 股与通达信 MAC 一致）。
- **腾讯财经日 K（`src-tauri/src/tencent_kline.rs`）**：对齐旧 `web.ifzq.gtimg.cn/appstock/app/fqkline/get`（`actualAdjust = qfq`、成交量手数 × 100 换算为股、兼容除权日第 7 项分红 JSON 对象、`hasMore = false`、显式拒绝 `before` 分页）。离线样本 `tencent-kline-sz002241-qfq-recent.txt`（真实捕获 31 根，含 `2026-11-04` 分红对象行）。
- **通达信标准协议（`src-tauri/src/tdx_std.rs`）**：实现 `Hello1 (0x000d)` 握手 + `KMSG_SECURITYBARS (0x0523)` 变长整数解码与 zlib 解压，支持 `qfq`/`hfq`/`none` 与 `before` 深翻页。实测并修复了旧版 `count = 800` 线上 `+1 = 801` 触发主站 2 字节截断的问题（单页调整为 `799`，线上正好 `800` 根，成交量单位确认为股）。
- **统一路由器（`src-tauri/src/kline_router.rs`）**：严格按首屏 5 级与分页 3 级顺序降级，区分干净耗尽（`bars=[], hasMore=false` 不穿透后续源）与上游失败，支持前端触发定源同口径重载（`source` 参数）。

### 3. 测试命令与验收结果（Phase 2）

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm test
npm run build
npm run tauri build
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --ignored --nocapture --test-threads=1
```

- **离线测试与打包（2026-11-27，Phase 2 Review 修复后）**：
  - Rust：`cargo fmt --check` 与 `cargo clippy --locked --all-targets -- -D warnings` 全部零警告通过；`cargo test --locked` 共 **32 项离线测试全部通过**（覆盖 5,151 只沪深 A 股索引与拼音/代码/名称排序搜索、腾讯单股/批量 GB18030 回放与部分遗漏检测、通达信 MAC/东方财富（含坏响应不阻断降级）/新浪（含盘中当日 K 线补齐）/腾讯日 K/通达信标准协议编解码与样本回放、首屏 5 级与分页 3 级路由链及定源重载、SQLite v1→v2 无损升级与软删除、价位预警交易时段/午休拦截/盘中旧日期报价不消耗当日额度/停用与删除原子竞态防护/300s 冷却/当日仅一次跨日恢复/零价有效价回退），不触网、可重复执行。
  - 前端：`npm test`（`node --test tests/kline.test.ts tests/quotes.test.ts`）共 **9 项离线测试全部通过**（覆盖 Phase 1A 800 + 400 根合并、请求态与已加载口径分离、跨股失败不保留旧图、混源/混复权拦截与定源重载保留已浏览历史深度、拖拽与按钮锚点、`QuotesStore` 时间戳不回退、网络失败与批量部分遗漏保留上次有效报价并标旧）；`npm run build`（`tsc && vite build`）与 `git diff --check` 零告警通过。
  - 界面交互核验（`1280×820`，基于 built `dist/` 与 Phase 1A/2 真实样本离线回放）：验证多只自选实时价格渲染（`歌尔股份 22.46 +3.93%`、`贵州茅台 1,471.27 +0.15%`）、顶部输入 `300750` 弹出联想列表（`深 · 宁德时代 · 300750.SZ · 电气设备 · ndsd`）并切股加入自选（增至 3 只）、切回歌尔股份通过「🔔 价位预警」创建 `≥ 23.00 元` 规则并同步点亮自选角标（`🔔 1`）/顶栏状态（`🔔 预警：1 条运行中`）/图表标签（`🔔 预警监控中 (1)`）与虚线预警线、发送测试通知弹出触发定位条并用「知道了」确认、点击「← 加载更早」将历史从 800 根扩至 1,200 根并置为禁用「暂无更早数据」，全程零控制台报错与零失败请求。
  - Windows 打包：`npm run tauri build` 生成 release 可执行文件与 x64 NSIS 安装包 `src-tauri/target/release/bundle/nsis/Rust Stock_0.1.0_x64-setup.exe`（**2.94 MiB**）。
- **真实上游只读抽查（2026-11-27 13:11 北京时间，Phase 2）**：
  - `live_tencent_quote`（`002241.SZ`）：**通过** — 歌尔股份 `22.46` 元（`+0.85` / `+3.933%`，量比 `1.19`，`2026-11-27 13:11:57`）。
  - `live_tencent_batch_quote`（`002241.SZ, 600519.SH, 300750.SZ`）：**通过** — 单次批量请求按序返回 3 只（歌尔股份 `22.46 +3.933%`、贵州茅台 `1471.27 +0.155%`、宁德时代 `211.50 +3.565%`）。
  - `live_tdx_mac_daily_kline_pages`（`002241.SZ`）：**通过** — 命中 `121.37.207.165:7709`，第一页 800 根 `2023-08-09 ~ 2026-11-27`（末根收 `22.42`、量 `51,754,588` 股），第二页 `before = 2023-08-08` 400 根 `2021-12-15 ~ 2023-08-08`，不复权 `2023-08-09` 收 `17.59` vs 前复权 `16.69`，上市前 `2008-05-01` 返回 `bars = 0, has_more = false`。
  - `live_tdx_std_daily_kline`（`002241.SZ`）：**通过** — 命中 `123.60.70.228:7709`，前复权近期 800 根 `2023-08-09 ~ 2026-11-27`（末根 `22.46`、量 `51,866,372` 股）、更早 400 根 `2021-12-15 ~ 2023-08-08`、后复权末根 `528.84`。
  - `live_sina_daily_kline`（`002241.SZ`）：**通过** — 返回 15 根固定前复权日 K（最新 `2026-11-27`，已自动通过 `hq.sinajs.cn` 补齐盘中当日 K 线）。
  - `live_tencent_daily_kline`（`002241.SZ`）：**通过** — 返回 15 根固定前复权日 K（最新 `2026-11-27`）。
  - `live_eastmoney_daily_kline`（`002241.SZ`）：**上游 WAF 连接中断** — `push2his.eastmoney.com` 在 TLS/HTTP 请求阶段主动断开连接（与旧版 `eastmoney_kline_api.go` 已知反爬封锁一致）；适配器已设短超时并由路由器自动降级至新浪/腾讯/通达信标准源，全部解析与分页逻辑通过离线样本 `eastmoney-sz002241-sample.json` 覆盖验证。

### 4. Phase 3A 多市场标的与实时行情验收（2026-11-27）

- **静态种子与离线样本**：
  - `src-tauri/data/` 内嵌 `cn_a_shares.tsv`（5,151）、`bj_stocks.tsv`（267）、`hk_stocks.tsv`（4,420）、`us_stocks.tsv`（14,500）与 `indices_etfs.tsv`（85：沪深北指数 19 + 中证指数 8 + 海外指数 12 + 场内 ETF 46），全部提取自基准提交 `b8535cbb0f876c51f8e2f0b5e24736357de4faef`。
  - 真实离线回放样本：`tencent-multimarket-batch.gb18030`（含深 A / 北交所 `bj920799` / 港股 `r_hk00700` & 3 位小数 `r_hk02202` / 沪深北指数 / 3 位小数 ETF）、`sina-us-batch.gb18030`（真实美股盘前 `gb_aapl,gb_nvda,gb_tsla,gb_baba`）、`tencent-global-indices.json`（`indexRankDetail2`）。
- **离线验证结果**：
  - Rust：`cargo fmt --check` 与 `cargo clippy --locked --all-targets -- -D warnings` 零警告通过；`cargo test --locked` 共 **44 项离线测试全部通过**（覆盖多市场主键与防碰撞、多市场过滤搜索、腾讯北/港/指数/ETF 与全球/中证样本回放、新浪美股 CST→美东夏令时与盘前盘后解析、SQLite v1/v2→v3 无损升级、跨时区 CN/HK/US 交易时段与跨零点美股预警评估、以及 `kline_router` 对 HK/US/CSI/GLOBAL 的物理隔离守卫）。
  - 前端：`npm test` 共 **13 项离线测试全部通过**（覆盖 `000001.SZ` vs `000001.SH` 复合键、市场筛选器、多币种/小数精度/五档盘口能力与复权显隐、美股盘前盘后摘要及交易所时段映射）；`npm run build`（`tsc && vite build`）与 `git diff --check` 零报错通过。
- **Phase 3A Review 回归**：验证 `USB`、`USM`、`USPH` 优先匹配完整代码，盘前及盘后规则使用对应报价，旧日期和无时间戳报价不能触发常规预警，ETF 降级日 K 与港股阈值保留三位精度。生产前端使用模拟 Tauri IPC 验证空自选和报价失败时交易状态仍可更新。真实上游复测 8/9 通过，东方财富仍连接失败。
- **真实上游只读抽查（2026-11-27 18:30 北京时间，Phase 3A，8/9 通过）**：
  - `live_sina_us_batch_quote`（`AAPL.US, NVDA.US`）：**通过** — 新浪美股 `AAPL.US` 常规 `355.58` USD（`+0.43%`），盘前 `358.94 +0.94% · Nov 27 05:30AM EST`、`NVDA.US` 常规 `149.30` USD（`-3.91%`，盘前 `155.50 +4.15% · Nov 27 05:30AM EST`）。
  - `live_multimarket_batch_quote`（8 市场并发批量）：**通过**（`missing_keys = []`, `partial_error = None`）— 单次并发请求按序返回 `002241.SZ`（`23.18 CNY`, 2 dec, 盘口）、`920799.BJ`（艾融软件 `29.51 CNY +30.00%`, 盘口）、`00700.HK`（腾讯控股 `352.00 HKD +3.226%`, 无盘口）、`AAPL.US`（`355.58 USD` + 盘前 `358.94`）、`000001.SH`（上证指数 `3606.49 点 +3.728%`, 无盘口）、`510300.SH`（沪深300ETF `4.162 CNY`, 3 dec, 盘口）、`100.NDX`（纳斯达克100 `26046.90 点`）、`100.HSI`（恒生指数 `22694.77 点`）。
  - 既有 Phase 1/2 在线抽查：`live_tencent_quote`、`live_tencent_batch_quote`、`live_tdx_mac_daily_kline_pages`、`live_tdx_std_daily_kline`、`live_sina_daily_kline`、`live_tencent_daily_kline` 全部**通过**；`live_eastmoney_daily_kline` 仍为已知东财 WAF 断连。

### 5. Phase 3B 多周期与跨市场历史 K 线验收（2026-11-27）

- **新增模块与真实离线回放样本（13 份）**：
  - 新增 `src-tauri/src/kline.rs`（10 主周期 + 3 聚合周期元数据、分钟/日游标与等步聚合）、`src-tauri/src/tdx_mac_ex.rs`（`ExHosts` port `7727`、`ExLogin 0x2454` + `ExKLine2 0x2489`、699 根实返步长翻页、港股手→股 × 100 换算与美股分钟北京时间标注）、`src-tauri/src/yahoo.rs`（`/v8/finance/chart` 严格 3 条件守卫、港股 4/5 位代码映射与 `chrono-tz` 交易所日期对齐），并扩展 `tdx_mac.rs`、`tdx_std.rs`、`eastmoney.rs`、`sina_kline.rs`、`tencent_kline.rs`、`kline_router.rs` 与前端 `kline.ts` / `DailyKlineChart.tsx` / `App.tsx`。
  - 真实离线回放样本（`src-tauri/tests/fixtures/`）：
    - 通达信 MAC Ex：`ex-hk00700-daily-start0.frame.bin`、`ex-hk00700-daily-start700.frame.bin`、`ex-hk00700-5m.frame.bin`、`ex-us-aapl-daily.frame.bin`、`ex-us-aapl-60m.frame.bin`、`ex-csi-930599-daily.frame.bin`；
    - 通达信 MAC 多周期：`mac-sz002241-1m-none.frame.bin`、`mac-sz002241-5m-none.frame.bin`、`mac-sz002241-week-qfq.frame.bin`、`mac-sz002241-quarter-qfq.frame.bin`、`mac-sz002241-year-qfq.frame.bin`；
    - Yahoo Finance：`yahoo-0700.HK.json`、`yahoo-AAPL.json`。
- **离线验证结果**：
  - Rust：`cargo fmt --check` 与 `cargo clippy --locked --all-targets -- -D warnings` 零警告通过；`cargo test --locked` 共 **54 项离线测试全部通过**（新增通达信 MAC Ex 港/美/中证协议编解码、699 步长翻页衔接与 5m/60m 解析，通达信 MAC `1m/5m/week/quarter/year` 实帧回放，Yahoo 3 条件守卫/代码规范化/样本解析，东财多市场 `secid` 与分钟游标，新浪/腾讯周期边界裁剪，以及 `kline_router` 物理市场隔离与 Yahoo 守卫拦截）。
  - 前端：`npm test` 共 **15 项离线测试全部通过**（覆盖 10 主周期 + 3 聚合周期配置、聚合算法、`YYYYMMDDHHmmss` 分钟游标、Lightweight Charts v5 UTC 墙钟时间往返转换、5 维分页兼容性守卫、按标的与周期动态隐藏复权以及大盘指数速览条配置）；`npm run build`（`tsc && vite build`）与 `git diff --check` 零报错通过。
- **真实上游只读抽查（2026-11-27 21:42 北京时间，Phase 3B，10/11 通过）**：
  - `live_tdx_mac_ex_hk_us_csi_kline`：**通过**（命中 `112.74.214.43:7727`）— `00700.HK` 日 K 30 根（最新 `2026-11-27`，`next=2026-10-15`）、`00700.HK` 5 分钟 30 根（最新 `2026-11-27 16:00`，`next=20261127133400`）、`AAPL.US` 日 K 30 根（最新 `2026-11-27`，`next=2026-10-15`）、`930599.CSI` 日 K 30 根（最新 `2026-11-27`，`next=2026-10-18`）。
  - `live_yahoo_hk_and_us_daily_kline`：**通过** — `AAPL.US` 日 K 5 根（最新 `2026-11-25`）、`00700.HK` 日 K 5 根（最新 `2026-11-27`）。
  - 既有 8 项在线抽查（`live_tdx_mac_daily_kline_pages`、`live_tdx_std_daily_kline`、`live_sina_daily_kline`、`live_tencent_daily_kline`、`live_sina_us_batch_quote`、`live_multimarket_batch_quote`、`live_tencent_batch_quote`、`live_tencent_quote`）全部**通过**；`live_eastmoney_daily_kline` 仍为已知东财 WAF 连接中断（全部东财解析/多市场/分钟/分页逻辑已由离线测试覆盖）。

## Windows 安装版验收记录

- **Phase 0（2026-11-27）**：在本机 Windows x64 运行 NSIS 安装包，验证首次启动自选为空、查询歌尔股份报价与 SQLite 自选重启恢复及软删除。
- **Phase 2（待用户本机安装后手工确认桌面托盘与系统通知闭环）**：已重新打包包含全部 Review 修复的最新安装包 `src-tauri/target/release/bundle/nsis/Rust Stock_0.1.0_x64-setup.exe`，请运行安装后按以下路径实测：搜索沪深 A 股（如 `600519` / `gzmt` / `300750`）→ 加入多只自选（观察 5 秒批量刷新）→ 查看日 K 与向左翻历史 → 点击「🔔 价位预警」创建真实目标价规则（非盘中可勾选「盘外验证模式」或点击「发送测试通知」）→ 点击窗口 `×`（选择「隐藏至托盘」）或顶栏「▾ 隐藏至托盘」→ 收到 Windows 系统通知 → 在横幅显示期间点击通知（说明：当前 `tauri-plugin-notification` 2.8.1 在 Windows 仅在横幅弹出期回传点击；若横幅已移入系统通知中心，可右键托盘点击「⚡ ... · 定位」回到目标标的）→ 右键托盘「确认退出（停止监控）」验证进程彻底退出。
