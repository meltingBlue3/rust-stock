# Rust Stock

go-stock 重写 Spec 的开工步骤 1 和 2。Windows 桌面应用由官方 Tauri 2 React TypeScript 模板启动。当前可通过 `002241.SZ`、`sz002241`、`002241`、`歌尔股份` 或 `gegf` 查询歌尔股份的腾讯报价，加入和移除自选。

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

以 go-stock 提交 `b8535cbb0f876c51f8e2f0b5e24736357de4faef` 为基准。标的资料取自 `build/stock_basic.json`。请求路径、参数和请求头对应 `backend/data/stock_data_api.go` 的 `GetStockCodeRealTimeData`。适配器默认直连，单次请求最多等待 15 秒。

`src-tauri/tests/fixtures/tencent-sz002241.gb18030` 是由旧 `backend/data/stock_data_api_test.go` 中 `TestParseTxStockData` 实际使用的样本重编码得到的 GB18030 字节。两版回放得到 `sz002241`、歌尔股份、北京时间 `2025-05-09 09:42:09`、现价 21.92、昨收 22.27、今开 22.14、最高 22.16、最低 21.84、量比 2.57，以及相同的五档买卖盘。新解析器保留 `~` 之间的空字段，避免字段位置漂移。

```powershell
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo test --locked --manifest-path src-tauri/Cargo.toml live_tencent_quote -- --ignored --nocapture
```

第一条命令离线验证样本、错误状态和数据库重开。第二条使用应用的腾讯适配器发出只读 GET，输出上游实际返回的报价与行情时间。

## Windows 验收记录

2026-11-27 在本机 Windows x64 运行 NSIS 安装包。安装后的官方模板通过 `greet` 命令在 React 显示了 Rust 返回的文本。安装后的 Rust Stock 首次打开时自选为空，查询返回歌尔股份现价 21.61 元、涨跌幅 -0.962%，上游行情时间为北京时间 2026-11-26 16:14:18。

加入自选并重启后仍有 1 只。移除并再次重启后自选为空，SQLite 中保留该记录的软删除时间。
