# Rust Stock

go-stock 重写 Spec 的 Phase 0、1、2、3A–3D 与 4A–4E 已实现。Windows 桌面应用基于 Tauri 2 + React + TypeScript + Lightweight Charts v5 构建。

- **全量多市场基础资料与复合主键检索**：内嵌 **24,424** 条静态种子（沪深 A 股 5,151 + 北交所 267 + 港股 4,420 + 美股 14,501 + 沪深北/中证/海外指数与场内 ETF 85）并支持有效前缀动态兜底，采用 `(market, kind, symbol)` 复合主键彻底隔离同号碰撞（如 `000001.SZ` 平安银行 vs `000001.SH` 上证指数、`02202.HK` 万科企业 vs `002202.SZ` 金风科技），支持跨市场代码、别名（`bj830799` / `r_hk00700` / `gb_aapl` / `100.NDX`）、中文名称与拼音首字母联想搜索（`search_instruments`）。
- **多市场并发批量实时报价与 5 秒定时推送**：
  - 腾讯行情（`qt.gtimg.cn`）覆盖沪/深/北 A 股（五档盘口 + 2 位小数）、港股 `r_hk*`（无五档盘口、自动识别 2/3 位小数、隔离 52 周低点字段不误作量比）、沪深北指数（点位无币种）与场内 ETF（3 位小数 + 五档盘口），叠加腾讯全球指数（`qt.gtimg.cn` 富行情 + `indexRankDetail2` 兜底）；
  - 新浪美股（`hq.sinajs.cn` `gb_*`）覆盖美股常规报价 + 盘前/盘后扩展行情（`[21]/[22]/[23]/[24]`），自动将响应中的北京时间 `fields[3]` 经 `chrono-tz` 转换为 `America/New_York` 美东当地时间（自动适应 EST/EDT 夏令时）；
  - 东财中证指数快照（`90.*`）单独隔离并发拉取；Rust 后台任务每 5 秒通过 `tokio::join!` 并发刷新「自选 ∪ 启用预警标的」，按子源局部失败隔离并通过 `market-sessions-updated` 独立推送 `CN / HK / US` 实时交易时段状态。
- **多周期 K 线、通达信 MAC Ex / Yahoo 跨市场历史 K 线与 5 维混源保护**：
  - Tauri IPC 命令 `kline_page`（兼容保留 `daily_kline` 别名）支持 10 个主周期（`1m / 5m / 15m / 30m / 60m / 日 / 周 / 月 / 季 / 年`）与 3 个聚合周期（`10m = 1m×10`、`120m = 60m×2`、`半年 = 周×26`）。分钟游标采用 `YYYYMMDDHHmmss`，同时传递 `beforeTimezone`。聚合周期按最早聚合柱的第一根基础柱向前翻页。
  - 沪深北 A 股、指数与场内 ETF 支持按周期裁剪的多级降级链（`tdx-mac → eastmoney → sina → tencent → tdx`，其中新浪仅覆盖分钟/日/周、腾讯仅覆盖日/周/月）；
  - 港股（主板 `cat=31` / 创业板 `08*` `cat=48`）、美股（`cat=74`）与中证指数（`cat=62`）通过新增 `src-tauri/src/tdx_mac_ex.rs`（`ExLogin 0x2454` + `ExKLine2 0x2489`，port `7727`，699 根实返步长翻页）直连主链，并辅以东方财富跨市场 `secid`（`128.` / `105-107.` / `90.` / `100.`）与新增 `src-tauri/src/yahoo.rs`（严格 3 条件守卫：仅 `(HK | US) && kind == "stock" && period == Day && requested_adjust == None`，自动转换 `00700 → 0700.HK` 与交易所时区）；各市场路由继续物理隔离，前端实施 5 维分页兼容性校验（`instrumentKey/code, period, source, actualAdjust, synthetic`）、分钟/ETF/指数/中证/海外动态隐藏复权切换，并提供顶栏「大盘指数速览条」（上证/创业板/科创50/北证50）。
- **当日 / 历史 / 多日分时图与分笔成交（5 分钟 SQLite 缓存）**：
  - Tauri IPC 命令 `timeshare_series` 覆盖全市场分时路由：沪深北 A 股/指数/3 位小数 ETF 主走通达信标准 `0x0537`（当日 240 槽）/`0x0feb`（历史）与通达信 MAC `MACTickCharts 0x123e`（3日/5日单次往返），港/美/中证指数严格物理隔离走通达信 MAC Ex `0x248b`/`0x248c`（避免 MAC 主站将 `00700.HK` 错映射至 `000700.SZ`），海外全局指数走东方财富 `trends2`（`push2his ↔ push2delay` 粘性切域）并具备腾讯分时/Yahoo 1m 兜底；多日模式自动跳过周末与节假日。
  - Tauri IPC 命令 `tick_transactions` 按分时实际交易日拉取分笔成交（上限 50,000 笔），统一为交易所本地时间并按时间升序排列：沪深北个股/ETF 走 `0x0fc5`/`0x0fc6`（600/页，手 × 100 算额）与 `MACTransactions 0x122f` 兜底，港美个股走 `ExGetHistoryTransaction 0x2412`（股口径，接口仅提供单批分笔，界面标记为样本），指数类标的干净返回 `supported = false`；后端基于已返回的分笔计算超大单（≥100万）/大单（20-100万）/中单（4-20万）/小单（<4万）统计与分钟对齐累计净流入曲线，通过 SQLite `tick_cache_meta`/`tick_cache_rows` 提供 5 分钟 TTL 缓存与「⚡ 强刷直取」（`skipCache = true`）原子覆盖。
  - 前端在 K 线周期栏最左侧集成「分时」切换按钮（不销毁已加载的 K 线状态），主区采用高分屏 Canvas 绘制「股价线 + VWAP 均价 + 昨收基准 + 午休/跨日分隔 + 成交量 + 4 档累计净流入」三联图，右侧提供可折叠分笔明细与大单筛选/倒序分页表，并支持当日模式盘中 10 秒增量自动刷新。
- **基金工作台**：顶部可切换股票与基金模式。基金模式提供代码、名称和拼音搜索、开放式与场内基金排行、独立基金关注、带日期游标的历史净值和日/周/月趋势。公布净值、盘中估值与场内成交价各自显示实际来源与时间。场内基金 K 线依次查询新浪、东方财富和腾讯，全部失败后直读东方财富公布净值。
- **市场看板**。顶部「市场看板」提供财联社市场快照、东方财富行业与概念资金流，以及新浪个股资金流。应用运行期间按北京时间盘中每分钟采集快照，SQLite v4 支持按交易日回放。可从指数、成分股及个股资金流跳到对应标的看盘，再返回原日期和详情。
- **资讯与异动**。顶部「资讯 · 异动」提供财联社、新浪和彭博快讯、部委政策、东方财富公告与研报、龙虎榜与席位动向、自在复盘涨停梯队。东方财富异动可筛选、存入历史及统计，通达信在盘中独立追踪沪、深、北三市并发送应用内合并提醒。看盘后可回到原筛选和详情。
- **图表与信号监控**。看盘提供集合竞价、可折叠技术指标栏和可恢复的专业画线。独立信号监控支持 50 只标的、组合规则、信号流水、收益统计和通知回跳，系统托盘隐藏期间继续扫描。
- **扫描与回测**。顶部「扫描 · 回测」提供东方财富形态选股、SQLite 沪深北行情快照、全市场买卖点扫描、MASS 预警扫描和 9 种 MASS 卖出规则回测。任务可在其他工作台使用期间继续运行，停止后可筛选已有结果、定位 K 线和导出 Excel。
- **交易与计划**。顶部「交易 · 计划」提供手工流水、全量 FIFO 盈亏、券商成交导入和双表 Excel 模板。多情景计划支持盘中四类提醒及 K 线回跳。自选支持分组和概念归属、手工排序、成本持仓及快捷价位预警。SQLite v8 保存上述数据。
- **多市场价位预警、SQLite v3 迁移与系统托盘运行**：SQLite 自动从 v1/v2 无损升级至 **v3**（`003_phase3_market_expansion.sql`：预建 `tick_cache_meta`、`tick_cache_rows`、`followed_funds`、`market_calendar_cache`），预警引擎基于 `chrono-tz` 分别判定沪深北（含午休 11:30–13:00 拦截）、港股（09:00–12:00 / 13:00–16:10 HKT，午休拦截）与美股（美东 04:00–20:00 含盘前盘后与夏令时自动切换）交易时段并按交易所本地日期重置「当日仅一次」额度，支持多币种（`¥` / `HK$` / `$` / `点`）通知与点击回跳定位。美股盘前盘后预警使用相应时段的有效报价和行情时间。缺少来源时间的行情显示「行情时间未知」，未覆盖的交易所显示「交易时段未知」，两类数据均跳过常规预警。

## 项目文档

- [重写 Spec](docs/GO-STOCK-REWRITE-SPEC.md) 包含产品范围、数据源路由、技术栈和验收口径
- [分阶段路线图](docs/PHASES.md) 包含已完成进度及下一项工作
- [Phase 2 状态与切源设计](docs/design/PHASE2-DESIGN.md) 包含多股状态分层、降级切源规则与托盘预警设计
- [Phase 3 多市场扩展设计](docs/design/PHASE3-DESIGN.md) 包含 3A–3D 编码规则、多市场路由矩阵、时区与节假日缓存设计（[交互原型](docs/design/phase3-market-expansion.html)）
- [Phase 4A 市场看板设计](docs/design/PHASE4A-DESIGN.md) 包含来源、采集时段和回放细则（[交互原型](docs/design/phase4a-market-board.html)）
- [Phase 4B 资讯与异动设计](docs/design/PHASE4B-DESIGN.md) 包含资讯来源、龙虎榜和双路异动交互（[交互原型](docs/design/phase4b-news-unusual.html)）
- [Phase 4C 图表与信号监控设计](docs/design/PHASE4C-DESIGN.md) 包含集合竞价、指标、画线、独立监控池和托盘（[交互原型](docs/design/phase4c-chart-signal-monitor.html)）
- [Phase 4D 扫描与回测设计](docs/design/PHASE4D-DESIGN.md) 包含四个视图、任务进度、回测矩阵和图表回跳（[交互原型](docs/design/phase4d-scan-backtest.html)）
- [Phase 4E 交易与计划设计](docs/design/PHASE4E-DESIGN.md) 包含 FIFO 账本、多情景计划提醒和自选持仓（[交互原型](docs/design/phase4e-trading-journal.html)）

## 开发和打包

Windows 需要 Rust MSVC、Microsoft C++ Build Tools、WebView2 和 Node.js。见 [Tauri 前置条件](https://v2.tauri.app/start/prerequisites/#windows) 和 [Windows 安装包](https://v2.tauri.app/distribute/windows-installer/)。

```powershell
npm ci
npm run tauri dev
npm run tauri build
```

x64 NSIS 安装包输出到 `src-tauri/target/release/bundle/nsis`。应用首次启动会在 `%LOCALAPPDATA%\com.ruststock.desktop\stock.sqlite3` 初始化数据库，已有 v1–v6 数据库逐级升级至 v7。重启后可恢复自选、预警、设置、市场与选股快照、异动历史、画线、监控池和信号流水。移除自选和删除预警均保留软删除时间 `removed_at`。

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

### 6. Phase 3C 分时图与分笔成交验收（2026-11-27）

- **新增模块、协议扩展与真实离线回放样本（25 份）**：
  - 新增 `src-tauri/src/timeshare.rs`（多市场分时路由、非交易日自动跳过、当日/历史/3日/5日组装与盘中增量合并）、`src-tauri/src/ticks.rs`（分笔升序归一、4 档大中小单与分钟对齐累计净流入、`tick_cache_meta`/`tick_cache_rows` 5 分钟 SQLite 缓存与原子覆盖、指数无分笔保护）、前端 `src/timeshare.ts` 与 `src/components/TimesharePanel.tsx`（高分屏三联 Canvas 与右侧可折叠分笔面板）。
  - 扩展 `tdx_std.rs`（`0x0537` / `0x0feb` / `0x0fc5` / `0x0fc6`，按场内基金前缀设 `base_unit = 1000.0`）、`tdx_mac.rs`（仅限 `SH/SZ/BJ` 的 `MACTickCharts 0x123e` 与 `MACTransactions 0x122f`，经实机抓包确认 MAC 主站同样会将 `00700.HK` 错映射至 `000700.SZ 模塑科技`，已通过强类型 `Market` 物理隔离）、`tdx_mac_ex.rs`（`0x248b`/`0x248c`/`0x2412`，港/美/中证分时与港美分笔，含收盘零价前值延续）、`eastmoney.rs`（`trends2` + `AtomicUsize` 粘性 `push2his ↔ push2delay` 切域）、`tencent.rs`（`minute/query` & `UsMinute/query`）与 `yahoo.rs`（海外全局指数 1m 兜底）。
  - 新增离线样本（`src-tauri/tests/fixtures/`）：
    - 通达信标准（8 份）：`std-sz002241-minute.frame.bin`、`std-sh510300-minute.frame.bin`、`std-sh000001-minute.frame.bin`、`std-sz002241-hist-minute.frame.bin`、`std-sz002241-tx-start0.frame.bin`、`std-sz002241-tx-start600.frame.bin`、`std-sz002241-hist-tx-trans-start0.frame.bin`、`std-sz002241-hist-tx-trans-start600.frame.bin`；
    - 通达信 MAC（2 份）：`mac-sz002241-tickcharts-3d.frame.bin`、`mac-sz002241-tx-start0.frame.bin`；
    - 通达信 MAC Ex（8 份）：`ex-hk00700-tickchart.frame.bin`、`ex-us-aapl-tickchart.frame.bin`、`ex-csi-930599-tickchart.frame.bin`、`ex-hk00700-hist-tickchart.frame.bin`、`ex-us-aapl-hist-tickchart.frame.bin`、`ex-csi-930599-hist-tickchart.frame.bin`、`ex-hk00700-hist-tx.frame.bin`、`ex-us-aapl-hist-tx.frame.bin`；
    - HTTP 样本（7 份）：`eastmoney-trends2-ndx.json`、`tencent-minute-sz002241.json`、`tencent-minute-hk00700.json`、`tencent-usminute-aapl.json`、`tencent-minute-hsi.json`、`tencent-usminute-ixic.json`、`yahoo-minute-ndx.json`。
- **离线验证结果**：
  - Rust：`cargo fmt --check` 与 `cargo clippy --locked --all-targets -- -D warnings` 零警告通过；`cargo test --locked` 共 **70 项离线测试全部通过**（覆盖上述全部实帧/JSON 样本回放、多页分笔严格升序组装、东财 `push2his → push2delay` 粘性切域、周末/节假日跳过与盘中增量合并、4 档超大/大/中/小单及净流入逐笔公式验证、SQLite 300s 缓存命中/过期/强刷原子覆盖与过期清理）。
  - 前端：`npm test`（`tests/kline.test.ts` + `tests/quotes.test.ts` + `tests/timeshare.test.ts`）共 **20 项离线测试全部通过**；`npm run build`（`tsc && vite build`）与 `git diff --check` 零报错通过。
- **真实上游只读抽查（2026-11-27 22:45 北京时间，Phase 3C，2/2 跨市场套件全部通过）**：
  - `live_timeshare_multimarket_spot_check`：**通过** — `002241.SZ` 当日（`tdx` 240 点 `preClose=21.61 close=23.18`）与 3 日（`tdx-mac` 720 点 `2026-11-25..27`）、`510300.SH` 3 位小数 ETF（`tdx` 240 点 `3.959 → 4.162`）、`000001.SH`（`tdx` 240 点 `3606.48`）、`920799.BJ`（`tdx` 240 点 `29.51`）、`00700.HK`（`tdx-mac-ex` 330 点 `341 → 352.0`）、`AAPL.US`（`tdx-mac-ex` 美股盘中实时 `355.58 → 357.69`）、`930599.CSI`（`tdx-mac-ex` 240 点 `7002.4`）、`100.NDX` 与 `100.HSI`（东财 WAF 断连时自动降级至 `tencent-minute`，分别返回美股实时 17 点 `26294.82` 与恒指 332 点 `22694.77`）。
  - `live_ticks_multimarket_spot_check`：**通过** — `002241.SZ` 当日 `tdx` 4,777 笔（总成交额 `23.88 亿` 与腾讯分时累计额吻合，主力净流入 `+1.21 亿`，二次查询命中 5 分钟 SQLite 缓存）、`510300.SH` 4,899 笔（总成交额 `123.78 亿`，主力净流入 `+7.53 亿`）、`00700.HK`（`2026-11-26` `tdx-mac-ex` 1,800 笔）、`AAPL.US`（`2026-11-25` `tdx-mac-ex` 1,800 笔）、`000001.SH` 干净返回 `supported = false`。

### 7. Phase 3D 基金工作台与 Phase 3 上游验收（2026-11-28）

- `cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked`、`npm test`、`npm run build` 与 `git diff --check` 通过。Rust 83 项离线测试，前端 21 项测试。基金回放覆盖东财搜索、双排行、净值与新浪 GB18030 行情。另用故障注入验证估值链、场内三源全败后单次净值调用、ISO 跨年周分组和基金关注软删除。
- 在 `src-tauri` 运行 `cargo test --locked --lib -- --ignored --nocapture`。两项基金在线套件通过，`110011` 返回 20 根周净值和 12 根月净值，均标记为合成。历史净值第一页为 `2026-11-27..2026-11-09`，第二页为 `2026-11-06..2026-10-19`，无重复。开放式排行第一页和场内排行第二页各返回 5 条。
- 开放式排行使用日涨幅，场内排行提供近 1 周涨幅及对应排序。两种响应分别解析近 3 月、近 1 年和今年来字段。 [东方财富开放式排行](https://fund.eastmoney.com/data/fundranking.html) · [东方财富场内排行](https://fund.eastmoney.com/data/fbsfundranking.html)

| 标的类别 | 样本 | 实际响应与口径 |
| --- | --- | --- |
| 沪深 A 股 | `002241.SZ` | 腾讯报价 ¥23.18。通达信 MAC 前复权日 K 连续两页 800 / 400 根，分时 240 点，标准分笔 4,777 笔。 |
| 北交所 | `920799.BJ` | 腾讯报价 ¥29.51。通达信 MAC 分时 240 点，上海时区。 |
| 港股 | `00700.HK` | 腾讯报价 HK$352.00。通达信 MAC Ex 日 K 与 5 分钟 K 各 30 根，分时 330 点，历史分笔样本 1,800 笔，香港时区。 |
| 美股 | `AAPL.US` | 新浪常规报价与扩展时段字段。通达信 MAC Ex 日 K 30 根，历史分笔样本 1,800 笔，美东时区、股口径。 |
| 沪深北指数 | `000001.SH` | 腾讯点位，通达信 MAC 分时 240 点。分笔接口返回 `supported=false`。 |
| 中证指数 | `930599.CSI` | 通达信 MAC Ex 日 K 30 根、分时 240 点。东方财富快照返回 `data:null`。 |
| 海外指数 | `100.NDX` / `100.HSI` | 腾讯报价与分时，分别使用美东和香港时间。东方财富 `push2his` 日 K 请求断开。 |
| 场内 ETF | `510300.SH` | 股票入口腾讯 ¥4.162、通达信分时和 4,899 笔分笔。基金入口新浪场内日 K 20 根，东方财富公布净值 4.1397、新浪估值 4.1392、场内成交价 ¥4.162。 |
| 场外基金 | `110011` | 东方财富公布净值 4.0020，新浪估值 4.0034，场内价为空。fundgz 返回 HTML 错误页后降级到新浪。 |

15 项在线检查串行重跑 14 项通过。东方财富 `push2his` 股票日 K 连接中断。Yahoo 港美日 K 并行抽查曾超时，单独重跑与串行重跑均通过。直接请求 fundmobapi 返回业务错误，三级估值解析与调用顺序由离线测试覆盖。

#### Phase 3D Review 复验（2026-11-28）

- 86 项 Rust 离线测试、21 项前端测试、Clippy 和前端构建通过。浏览器回放验证场内价和公布净值可在估值等待时先显示、历史净值首页复用、切回股票后恢复图表范围和盘中刷新，以及排行筛选后的页码重置。
- 15 项在线检查通过 14 项，东财股票日 K 仍断连。两项基金测试通过。`110011` 的 11 月 26 日估值已标为过期。东财场内榜本次返回 1,717 只 ETF（含 `551xxx` 债券 ETF），LOF 筛选显示暂无数据。场内基金的东财 K 线兜底沿用旧版 `fqt=1`，已做离线回放。

### 8. Phase 4A 市场看板验收（2026-11-28）

- **财联社**。用 `phase4a-cls-home.json` 回放旧版 Go 基准和 Rust 解析，核对 5,025 家上涨、181 家下跌、422 家涨停、0 家跌停，以及涨跌比、沪深分市家数和四个核心指数。SQLite 测试覆盖 v3 → v4 迁移、同分钟覆盖、重开数据库后回放、周末回退和指定日期无记录。休市时空库手动拉取实测返回只读截面，快照日期列表仍为空。
- **东方财富**。回放行业与概念排行样本，核对主力净流入原值和亿元显示。模拟主域失败并验证从 `push2delay` 分页恢复、停牌缺失值与北交所复合键。在线行业与概念榜均返回数据，半导体 `BK1036` 通过 `push2` 返回 188 只成分股。行业和概念快照沿用旧版按日期清理方式，保留当前日及前三个自然日的数据。
- **新浪**。九档排序在线均返回 20 条，贵州茅台日级趋势在线检查通过。离线样本核对万元、百分比、换手率和排序结果中的 ETF、B 股、北交所及新上市标的。
- **界面与回归**。使用模拟 Tauri IPC 在 1280×720 和 1440×900 验证时间轴、精确日期空态、首屏失败重试、刷新失败保留快照、资金流趋势、成分股降级来源和看盘后返回。`cargo test --locked --all-targets` 通过 92 项离线测试，`cargo test --locked live_phase4a -- --ignored --nocapture` 通过 2 项在线检查，`npm test` 通过 21 项测试。Clippy 和前端构建通过。采集时段以固定北京时间回放验证，在线抽查在周末运行。

### 9. Phase 4B 资讯与异动验收（2026-11-30）

- 财联社、新浪和彭博在线回放核对发布时间与原文链接。浏览器模拟 IPC 验证跨源去重、彭博刷新失败后继续显示上次结果、政策正文、公告 PDF、看盘后返回原席位抽屉，以及两种桌面尺寸的工作台滚动。政策历史检索覆盖本机已收录条目及本次能够读取的官网列表。
- 使用 `2026-11-27` 固定样本核对东方财富 `002148.SZ` 龙虎榜净额 ¥21,859,823.72、买卖席位去重与自在复盘 `603030.SH` 的 7 连板。在线核对榜单和席位，指定 `2026-11-29` 返回对应空态。涨停梯队的榜单使用所选交易日，现价与涨跌幅显示腾讯最新报价。
- 东方财富异动样本核对北京时间、类型、价格、金额和手数。东方财富接口未提供交易日期字段，运行时按北京时间交易时段与可用日历推定。在线抽查将 9,914 条异动及可用的行业和概念写入临时库，重开后核对条数。SQLite 测试覆盖重复存入、重开数据库、历史筛选和统计。通达信在线抽查三市 `0x0563` 响应。旧版与 Rust 都通过首轮静默建基线及分页中断续读测试，应用内合并浮窗通过浏览器回放。在线抽查在非交易时段运行。
- `cargo test --locked --all-targets` 通过 100 项离线测试，`cargo test --locked live_phase4b -- --ignored --nocapture --test-threads=1` 通过 4 项在线检查，`npm test` 通过 21 项测试。Clippy 和前端构建通过。Rust 命令在 `src-tauri` 运行，npm 命令在项目根目录运行。

### 10. Phase 4C 图表与信号监控验收

- A 股集合竞价使用通达信标准协议 `0x056a`，港美股使用 MAC 主行情 `0x123d`。沪深北及港股图表显示开盘竞价区间，美股依据主站返回的时间绘制。协议只提供时刻，交易日以当前交易所会话管理，历史记录的交易日无法从竞价响应确认。
- `cargo test --locked live_phase4c_auction_routes -- --ignored --nocapture` 在线抽查中，`002241.SZ` 返回 87 条原始记录，含开盘与收盘竞价。通达信 MAC 主站对 `00700.HK` 与 `AAPL.US` 返回合法空响应。两种响应布局另有离线记录样本。
- 图表和后台共用 Rust 信号计算。380 根固定分钟 K 线与 380 根固定日 K 对照 Go 基准，买卖点位置与分数一致。SQLite 测试覆盖画线与监控池重开恢复、复权不匹配拒收、静默建基线、图表与后台共享去重，以及按标的和周期的先进先出配对。
- 测量框内的红绿成交量以 K 线方向估算。获利盘比例使用随已观察价格区间变化的因果分箱，处理换手率数据时可能与旧版使用全样本价格范围的分箱结果不同。
- 在 1280×720 和 1440×900 通过浏览器模拟 IPC 验证画线、竞价切换、独立监控池、信号筛选及回跳、收益统计、本地测试入口和窗口关闭提示。实机 Windows 通知点击及飞书、钉钉实群推送待验。
- `cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings` 和 `cargo test --locked --all-targets` 通过，覆盖 109 项 Rust 离线测试。`npm test` 通过 22 项测试，`npm run build` 通过。
- Review 修复后，后台监控至少使用 300 根 K 线，图表观察继续共享去重并仅触发提示音。系统通知和群推送按每批最多 8 条发送，流水按所属批次记录各渠道结果。涨跌停线在 A 股分钟 K 和日 K 中以上一交易日收盘价为基准，主板沿用旧版 ST 推断。
- 浏览器 IPC 回放覆盖连续信号跳转、关闭后忽略迟到响应、行情更新后保留手动移动的图表视窗、日 K 涨跌停线以及慢请求下的竞价刷新。竞价页开盘前不显示主站上一批记录，进入竞价时段后提示上游记录日期未确认。

### 11. Phase 4D 扫描与回测验收（2026-12-01）

- 东方财富 `xuangu/list` 在线返回形态选股和全市场快照。Windows 开发版将 5,519 条返回记录完整同步到 SQLite。接口报告的总数以最终实际入库记录校正。离线测试覆盖字符串和数组概念字段、数值范围、取消后保留已写入页面以及同步完成后的快照更新。
- 全市场任务使用单连接通达信标准行情，按沪深北市场和板块筛选 A 股个股。日 K 和周 K 买卖点共用 19 路信号算法。标准日 K 的成交股数与周 K 的成交手数分别转换后计算换手率。1 分钟扫描在缺少 09:30 K 线时使用通达信首笔成交重建，当日和历史逐笔沿用旧版协议。1 分钟和 5 分钟的回看选项按固定取数窗口限制。
- 固定 300 根样本对照 Go 版 MASS 扫描和回测，核对预警开始、P90、五路趋势分、4 次入场、36 笔策略配对和 45 个统计单元格。回测以任务启动时已收盘的日 K 为准。统计包含末根估算，逐笔表与 Excel 单独标记未平仓及估算收益。
- Windows 开发版在 1280×720 验证后台进度、手动停止、部分样本统计、回测到 K 线的 MASS 标注与 MA20/MA60、返回后恢复视图，以及导出可读取的双工作表 `.xlsx`。测试导出含 9,000 笔策略明细与 45 个统计单元格。
- 北京市场在线抽查中，两种扫描均完成 358 只标的的取数，买卖点命中 80 条，MASS 预警命中 8 只。测试命令为 `cargo test --locked`、`cargo test --locked live_phase4d_sources -- --ignored`、`npm test` 和 `npm run build`。

### 12. Phase 4E 交易与计划验收

- 固定流水覆盖部分卖出、超仓截断、买卖费用和当日及累计收益率。盈亏按币种汇总。流水以北京时间录入。沪深北、港股和美股缺失的历史快照按对应交易所交易日向腾讯 fqkline 获取，优先采用 day，缺失时采用 qfqday。腾讯无目标日期时，美股仍可用原有不复权日线路由补齐。已记录的收盘快照继续保留。
- SQLite 测试覆盖 Excel 模板回读、GBK 券商文本、手续费合计、成交编号去重和跨重启恢复。四类计划提醒通过固定价格序列核对止损优先级、冷却、区间重入和当日一次规则。
- Windows 开发版在 1280×720 和 1440×900 核对布局。独立数据库验收了流水、计划、自选持仓与标签重启恢复、历史收盘快照、K 线回跳，以及隐藏到托盘后用美股实时行情触发止损并从应用横幅进入计划详情。Windows 原生通知点击及飞书、钉钉实群送达待验。
- Rust 测试通过 128 项，23 项在线测试按默认设置跳过。前端测试通过 25 项，生产前端构建通过。

## Windows 安装版验收记录

- **Phase 4C Review 修复版（2026-12-01）**。运行 `npm run tauri build -- --bundles nsis` 生成 [Windows x64 NSIS 安装包](src-tauri/target/release/bundle/nsis/Rust%20Stock_0.1.0_x64-setup.exe)。安装包为 4,830,780 字节，未签名。SHA-256 为 `94F58A6D91C7BC5577CCF19CAFD37960EC0B6FDD2C663EB02B3834C767EA67DA`。已核对安装包和哈希，交互验收使用生产前端的浏览器 IPC 回放。Rust 离线测试通过 112 项，前端测试通过 23 项。
- **Phase 4B（2026-11-30）**。运行 `npm run tauri build -- --bundles nsis` 构建 [Windows x64 NSIS 安装包](src-tauri/target/release/bundle/nsis/Rust%20Stock_0.1.0_x64-setup.exe)。安装包为 4,589,864 字节，未签名。SHA-256 为 `819D0E87508FB2C7A3C52FFA338AC87A647B64CFB624D23A448C51C1319A1845`。本轮核对了构建产物和哈希，交互验收使用浏览器回放。
- **Phase 4A（2026-11-28）**。运行 `npm run tauri build` 生成 [Windows x64 NSIS 安装包](src-tauri/target/release/bundle/nsis/Rust%20Stock_0.1.0_x64-setup.exe)，3,777,403 字节，未签名。SHA-256 为 `5CB85AE81C68DA5DDC1BA6240C564B8B48E25C1240F4799A51A8593038ED71F8`。本轮验收覆盖安装包构建和文件哈希。
- **Phase 3D Review 修复版（2026-11-28）**。当时生成的 NSIS 安装包为 3,651,316 字节，未签名。SHA-256 为 `B72DF503265C98B436E2E84AE6ACBA08AFEA6B472C2843DFA33304290A8DBA44`。本轮验证了构建与文件哈希，安装和通知横幅回跳待验。
- **Phase 3D 初验（`ce4bc73`，2026-11-28）**。当时生成的 NSIS 安装包为 3,651,460 字节，SHA-256 为 `7E029AE46A934F3DEB1DCFE44EADC55667601F8128C82718332D15F275B6161F`。
  - 在本机用 `/S /NS` 重装并启动。在独立的空 SQLite 数据库中验证股票自选初始为空、歌尔股份真实报价及前复权日 K 从 800 根翻至 1,200 根。验证股票关注与两只基金关注独立保存并跨重启恢复。
  - 在安装版搜索 `110011` 和 `510300`，核对三张报价卡、场内日 K、周/月合成标签、历史净值分页及开放式和场内排行榜。场内榜当前年度前三项为 47.55%、47.14%、46.82%，与响应排序一致。
  - 隐藏到托盘后，在独立数据库写入允许盘外验证的 `002241.SZ ≥ ¥23.00` 规则。后台以腾讯报价 ¥23.18 触发一次预警，Windows 通知历史记录收到该通知。已验证退出流程。通知横幅点击回跳和全新 Windows 环境安装仍待验。
  - 测试结束后恢复原 SQLite 文件并重启安装版。核对 v2 → v3 迁移后原股票自选、预警、事件与设置与迁移前一致。
- **Phase 0（2026-11-27）**：在本机 Windows x64 运行 NSIS 安装包，验证首次启动自选为空、查询歌尔股份报价与 SQLite 自选重启恢复及软删除。
- **Phase 2（待用户本机安装后手工确认桌面托盘与系统通知闭环）**：已重新打包包含全部 Review 修复的最新安装包 `src-tauri/target/release/bundle/nsis/Rust Stock_0.1.0_x64-setup.exe`，请运行安装后按以下路径实测：搜索沪深 A 股（如 `600519` / `gzmt` / `300750`）→ 加入多只自选（观察 5 秒批量刷新）→ 查看日 K 与向左翻历史 → 点击「🔔 价位预警」创建真实目标价规则（非盘中可勾选「盘外验证模式」或点击「发送测试通知」）→ 点击窗口 `×`（选择「隐藏至托盘」）或顶栏「▾ 隐藏至托盘」→ 收到 Windows 系统通知 → 在横幅显示期间点击通知（说明：当前 `tauri-plugin-notification` 2.8.1 在 Windows 仅在横幅弹出期回传点击；若横幅已移入系统通知中心，可右键托盘点击「⚡ ... · 定位」回到目标标的）→ 右键托盘「确认退出（停止监控）」验证进程彻底退出。
