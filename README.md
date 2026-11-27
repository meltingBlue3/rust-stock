# Rust Stock

go-stock 重写 Spec 的开工步骤 1 至 3（Phase 0、Phase 1A 与 Phase 1B）。Windows 桌面应用由官方 Tauri 2 React TypeScript 模板启动，已按看盘工作台布局接入 `002241.SZ`（歌尔股份）的腾讯实时报价、五档盘口弹窗、SQLite 自选持久化，以及基于通达信 MAC 与 Lightweight Charts v5 的日 K 线图表（支持前复权 / 后复权 / 不复权切换、向左拖拽或按钮翻历史分页、悬停 OHLCV 读数及数据来源与复权标识）。当前搜索覆盖 `002241.SZ`、`sz002241`、`002241`、`歌尔股份` 与 `gegf`。

## 项目文档

- [重写 Spec](docs/GO-STOCK-REWRITE-SPEC.md) 包含产品范围、数据源路由、技术栈和验收口径
- [分阶段路线图](docs/PHASES.md) 包含已完成进度及下一项工作

## 开发和打包

Windows 需要 Rust MSVC、Microsoft C++ Build Tools、WebView2 和 Node.js。见 [Tauri 前置条件](https://v2.tauri.app/start/prerequisites/#windows) 和 [Windows 安装包](https://v2.tauri.app/distribute/windows-installer/)。

```powershell
npm ci
npm run tauri dev
npm run tauri build
```

x64 NSIS 安装包输出到 `src-tauri/target/release/bundle/nsis`。应用首次启动会在 `%LOCALAPPDATA%\com.ruststock.desktop\stock.sqlite3` 初始化空自选，同一用户重启后恢复自选。移除自选记录保留软删除时间。

## 旧版回放和上游检查

以 go-stock 提交 `b8535cbb0f876c51f8e2f0b5e24736357de4faef` 为基准。

### 1. 腾讯实时报价（Phase 0）

标的资料取自 `build/stock_basic.json`。请求路径、参数和请求头对应 `backend/data/stock_data_api.go` 的 `GetStockCodeRealTimeData`。适配器默认直连，单次请求最多等待 15 秒。

`src-tauri/tests/fixtures/tencent-sz002241.gb18030` 是由旧 `backend/data/stock_data_api_test.go` 中 `TestParseTxStockData` 实际使用的样本重编码得到的 GB18030 字节。两版回放得到 `sz002241`、歌尔股份、北京时间 `2025-05-09 09:42:09`、现价 21.92、昨收 22.27、今开 22.14、最高 22.16、最低 21.84、量比 2.57，以及相同的五档买卖盘。新解析器保留 `~` 之间的空字段，避免字段位置漂移。

### 2. 通达信 MAC 前复权日 K 与分页（Phase 1A）

旧适配器对应 `backend/data/tdx_kline_api.go`（`GetMACKLineData`、`GetMACKLineDataBefore`、`macSymbolBarsPaged`）、分页诊断 `backend/data/kline_paging_diag_test.go`，以及 `go.mod` 锁定的 `github.com/bensema/gotdx v0.0.0-20261104115407-efb26be10d62`（`KMSG_MACSYMBOLBARS = 0x122e`，内置 MAC 主站 `121.36.248.138:7709`、`123.60.47.136:7709`、`121.37.207.165:7709`）。新实现位于 `src-tauri/src/tdx_mac.rs`，单次请求每页请求 700 根（线上 `Count = 701` 含 1 根昨收基准，服务端实回 699 根有效 K 线），按实际返回条数推进 `start` 偏移并在 `699` 边界无缝衔接，请求总超时 5 秒。

离线对照样本保存在 `src-tauri/tests/fixtures/`：

- `mac-sz002241-daily-qfq-start0.frame.bin` / `mac-sz002241-daily-qfq-start699.frame.bin` / `mac-sz002241-daily-none-start699.frame.bin`：从通达信 MAC 主站 `121.36.248.138:7709` 捕获的 `002241.SZ` 原始 TCP 响应帧（16 字节帧头 + 25,353 字节负载，各 699 根日 K）。
- `mac-sz002241-daily-qfq-expected.json`：未修改旧版 `go-stock` 对同标的、同区间的全量预期输出及 `gotdx` 原始请求字节十六进制（实际来源 `tdx-mac`）：
  - 固定输入：`002241.SZ`、日 K `101`、前复权 `qfq`；最近一页 `limit = 800`（`2023-08-08 ~ 2026-11-26`），更早一页 `before = 20230807`、`limit = 400`（`2021-12-14 ~ 2023-08-07`）。
  - 逐条对照：全部 1,200 根（第一页 800 根 + 第二页 400 根）的交易日、OHLCV、成交额、换手率、排序与无重复边界均与旧版一致；第二页最新日期 `2023-08-07` 严格早于第一页最早日期 `2023-08-08`，699 根分片边界（`2024-01-04` 收 `18.77` → `2024-01-05` 收 `18.88`）连续无缺漏。
  - 有意口径修正：旧版 `GetMACKLineData` 截取 800 根后再算涨跌导致第一页首根（`2023-08-08`）涨跌字段为空；新版保留已取到的前一日收盘基准（`2023-08-07` 收 `17.06`），首根输出 `-0.07 / -0.41% / 振幅 1.47%`，其余 1,199 根涨跌与振幅与旧版逐条一致（见 `replays_legacy_qfq_recent_and_earlier_pages_offline`）。
  - 前复权核验：固定历史日 `2023-08-08` 前复权收盘 `16.99`，同日不复权收盘 `17.89`；最新日 `2026-11-26` 两者同为 `21.61`。同时离线验证了 zlib 压缩帧（`zip_size != unzip_size`）、命令码错误、超限帧、坏压缩流、错市场/错代码/错周期/错偏移、整页重复异常、多字节非法日期、单主站超时预算切换与历史已取尽/空响应区分。

### 3. 日 K 图表与分页接入（Phase 1B）

- **Tauri 命令**：`src-tauri/src/commands.rs` 暴露 `daily_kline(input, adjust?, limit?, before?)`，复用 `tdx_mac::fetch_daily_kline` / `fetch_daily_kline_before`（默认 `qfq`，首屏默认 800 根，向前翻页默认 400 根），离线命令测试通过内存双工流回放 Phase 1A 捕获帧，校验别名查找、默认参数、`before` 翻页、上市前历史耗尽（`hasMore = false`、`bars = []`）及 camelCase JSON 契约。
- **前端图表与交互**：`src/components/DailyKlineChart.tsx`、`src/kline.ts` 与 `src/App.tsx` 使用 `lightweight-charts` v5.3.0 构建日 K 与成交量（股）双窗格，固定展示周期（`日 K`）、实际来源（`来源：通达信 MAC` 及主站地址）、复权选择与实际复权标识（`前复权` / `后复权` / `不复权`）、截至日期与历史区间。支持十字光标 OHLCV / 成交量 / 成交额 / 换手率读数、左拖接近边界自动翻页（保持可视蜡烛锚点不跳动）与「← 加载更早」按钮翻页（展示新增边界与左边缘反馈条），严格按交易日升序去重并区分「暂无更早数据」与上游失败重试。

### 4. 测试命令与验收结果

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm test
npm run build
npm run tauri build
cargo test --locked --manifest-path src-tauri/Cargo.toml live_tencent_quote -- --ignored --nocapture
cargo test --locked --manifest-path src-tauri/Cargo.toml live_tdx_mac_daily_kline_pages -- --ignored --nocapture
```

- **离线测试与打包（2026-11-27，Phase 1B）**：
  - Rust：`cargo fmt --check` 与 `cargo clippy --locked --all-targets -- -D warnings` 全部零警告通过；`cargo test --locked` 共 13 项离线测试全部通过（Phase 0 共 4 项 + Phase 1A 共 7 项 + Phase 1B 命令与参数校验 2 项），不触网、可重复执行。
  - 前端：`npm test`（`node --test tests/kline.test.ts`）5 项离线测试全部通过（覆盖 Phase 1A 800 + 400 根样本去重升序合并、请求态与已加载口径分离、分页合并 4 项口径一致校验、拖拽与按钮翻页视口锚点计算、零值/缺失值/股/元格式化）；`npm run build`（`tsc && vite build`）通过。
  - 界面交互核验（`1280×820`，基于 Phase 1A 固定捕获样本离线回放 `dist/`）：验证首屏渲染 800 根日 K 与成交量双窗格（`来源：通达信 MAC`、`实际：前复权`、`截至 2026-11-26`、`历史区间：2023-08-08 ~ 2026-11-26（共 800 根）`）、十字光标悬停更新 OHLCV 读数、五档盘口弹窗展开与关闭、点击「← 加载更早」追加 400 根至 `2021-12-14 ~ 2026-11-26（共 1200 根）`、再次点击进入「暂无更早数据」禁用态、切换「不复权」更新实际复权标识与区间、以及「+ 加入自选」更新左侧自选栏，全程零控制台报错。
  - Windows 打包：`npm run tauri build` 生成 release 可执行文件与 x64 NSIS 安装包 `src-tauri/target/release/bundle/nsis/Rust Stock_0.1.0_x64-setup.exe`（2.56 MiB）。
- **真实上游只读抽查（2026-11-27，Phase 1B 复验）**：`live_tdx_mac_daily_kline_pages` 直连通达信 MAC 主站（实际命中 `121.37.207.165:7709`，来源 `tdx-mac`，无上游异常），拉取 `002241.SZ`（歌尔股份）前复权日 K：第一页 800 根 `2023-08-09 ~ 2026-11-27`（末根开 `21.80`、收 `21.70`、高 `21.87`、低 `21.20`、量 `36355800`、换手 `1.15%`、涨跌 `+0.42%`），第二页 `before = 2023-08-08` 返回 400 根 `2021-12-15 ~ 2023-08-08`（首根 `2021-12-15` 收 `55.50`，末根 `2023-08-08` 收 `16.99`），1,200 根日期唯一且严格升序；同窗口不复权首日 `2023-08-09` 收 `17.59`（前复权 `16.69`）；上市前截止日 `2008-05-01` 返回 `bars = 0, has_more = false`。

## Windows 验收记录

2026-11-27 在本机 Windows x64 运行 NSIS 安装包。安装后的官方模板通过 `greet` 命令在 React 显示了 Rust 返回的文本。安装后的 Rust Stock 首次打开时自选为空，查询返回歌尔股份现价 21.61 元、涨跌幅 -0.962%，上游行情时间为北京时间 2026-11-26 16:14:18。

加入自选并重启后仍有 1 只。移除并再次重启后自选为空，SQLite 中保留该记录的软删除时间。
