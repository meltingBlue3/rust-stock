# Rust Stock

go-stock 重写 Spec 的 Phase 0、Phase 1（1A/1B）与 Phase 2（沪深 A 股可用版）实现。Windows 桌面应用基于 Tauri 2 + React + TypeScript + Lightweight Charts v5 构建，现已支持：

- **全量沪深 A 股基础资料与联想搜索**：内嵌旧版 `build/stock_basic.json` 清洗出的 5,151 只沪深 A 股（保留前导零），支持代码（`002241.SZ` / `600519.SH` / `sz002241` / `600519`）、中文名称与拼音首字母（`gegf` / `gzmt` / `ndsd`）实时联想检索（`search_instruments`）。北交所、港美股、指数与 ETF/基金归属 Phase 3。
- **多只自选与 5 秒定时批量报价**：腾讯实时行情单股（`quote_stock`）与每批最多 100 只的批量接口（`quote_batch`），Rust 后台任务按 5 秒周期批量拉取「自选 ∪ 启用预警标的」并通过 `quotes-updated` / `quotes-refresh-error` 事件推送至前端；前端 `QuotesStore` 强制 `(tradingDate, time)` 不回退、网络异常时保留上次有效现价并展示「上次更新 HH:MM:SS · 刷新失败（点击重试）」，切股通过统一 `selectionSeq` 杜绝慢响应串股。
- **日 K 主链与 5 级/3 级降级路由**：
  - 首屏降级链：`tdx-mac`（5s 超时）→ `eastmoney`（`fqt`: `qfq=1/hfq=2/none=0`）→ `sina`（固定前复权）→ `tencent`（固定前复权）→ `tdx`（通达信标准协议）。
  - 向左翻历史分页链：`tdx-mac` → `eastmoney` → `tdx`（显式跳过不支持 `before` 的新浪/腾讯）。
  - 前端严格要求 `(code, period, source, actualAdjust)` 四项全一致才合并历史页；分页期间切源时拦截混源拼接并提供「重新加载同口径序列（切至 `<来源>`）」定源重载入口。
- **价位预警与系统托盘后台运行**：SQLite 自动迁移至 v2（`002_alerts.sql`：`price_alerts`、`alert_events`、`app_settings`，软删除保留历史），支持 `price_above` / `price_below` / `change_pct_up` / `change_pct_down` 四类规则、有效价口径（`price → ask1 → bid1`，不回落昨收）、A 股交易时段判定（`09:15–11:30`、`13:00–15:00` 北京时间，内置节假日缓存）、300 秒冷却或当日仅提醒一次（跨交易日恢复）去重、K 线图水平虚线预警线、盘外验证模式与测试通知、系统托盘图标与右键菜单（含最近触发标的快捷定位）、窗口关闭确认框（隐藏至托盘 vs 确认退出停止监控），以及 Windows 原生 Toast 通知（`tauri-plugin-notification`）点击唤醒并定位至目标标的。

## 项目文档

- [重写 Spec](docs/GO-STOCK-REWRITE-SPEC.md) 包含产品范围、数据源路由、技术栈和验收口径
- [分阶段路线图](docs/PHASES.md) 包含已完成进度及下一项工作
- [Phase 2 状态与切源设计](docs/design/PHASE2-DESIGN.md) 包含多股状态分层、降级切源规则与托盘预警设计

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

## Windows 安装版验收记录

- **Phase 0（2026-11-27）**：在本机 Windows x64 运行 NSIS 安装包，验证首次启动自选为空、查询歌尔股份报价与 SQLite 自选重启恢复及软删除。
- **Phase 2（待用户本机安装后手工确认桌面托盘与系统通知闭环）**：已重新打包包含全部 Review 修复的最新安装包 `src-tauri/target/release/bundle/nsis/Rust Stock_0.1.0_x64-setup.exe`，请运行安装后按以下路径实测：搜索沪深 A 股（如 `600519` / `gzmt` / `300750`）→ 加入多只自选（观察 5 秒批量刷新）→ 查看日 K 与向左翻历史 → 点击「🔔 价位预警」创建真实目标价规则（非盘中可勾选「盘外验证模式」或点击「发送测试通知」）→ 点击窗口 `×`（选择「隐藏至托盘」）或顶栏「▾ 隐藏至托盘」→ 收到 Windows 系统通知 → 在横幅显示期间点击通知（说明：当前 `tauri-plugin-notification` 2.8.1 在 Windows 仅在横幅弹出期回传点击；若横幅已移入系统通知中心，可右键托盘点击「⚡ ... · 定位」回到目标标的）→ 右键托盘「确认退出（停止监控）」验证进程彻底退出。
