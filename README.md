# Rust Stock

基于 **Tauri 2 + React 19 + TypeScript + Lightweight Charts v5 + Rust** 构建的 Windows 桌面端多市场行情、研究与交易记录工作台（`go-stock` 非 AI 核心功能从零重写，已完成 Phase 0–4E）。

## 核心功能

- **多市场行情与看盘**：覆盖沪/深/北 A 股、港股、美股（含盘前/盘后及 EST/EDT 自动切换）、沪深北/中证/海外指数与场内 ETF；支持代码、别名、名称与拼音联想搜索、复合主键防碰撞、5 秒并发批量刷新与系统托盘跨时区价位预警。
- **多周期 K 线与分时分笔**：10 个主周期 + 3 个聚合周期、跨市场物理隔离路由与多级降级、5 维混源保护；支持当日/历史/3 日/5 日分时三联图、分笔成交、4 档大中小单净流入与 5 分钟 SQLite 缓存。
- **基金工作台**：开放式与场内基金搜索、双排行、独立基金关注、公布净值/盘中估值/场内成交价三轨展示、历史净值翻页与日/周/月趋势。
- **市场看板**：财联社市场快照与按交易日回放、东方财富行业/概念资金流排行与成分股下钻、新浪个股资金流。
- **资讯与异动**：财联社/新浪/彭博快讯、部委政策、东方财富公告与研报、龙虎榜与游资席位、自在复盘涨停梯队，以及东方财富 + 通达信三市双路异动追踪。
- **专业图表与信号监控**：集合竞价、可折叠技术指标与持久化画线；支持 50 只独立信号监控池、组合规则、收益统计、系统托盘持续扫描及通知回跳。
- **扫描回测与交易计划**：形态选股、全市场买卖点与 MASS 扫描/回测（支持后台取消与双表 Excel 导出）；手工交易日志、全量 FIFO 盈亏、券商成交导入、多情景盘中计划提醒及自选分组/持仓管理。

## 快速开始（Windows）

前置环境：Rust MSVC 工具链、Microsoft C++ Build Tools、WebView2 与 Node.js 24+（见 [Tauri Windows 前置条件](https://v2.tauri.app/start/prerequisites/#windows)）。

```powershell
npm ci
npm run tauri dev
```

打包 Windows x64 NSIS 安装包（输出至 `src-tauri/target/release/bundle/nsis/`）：

```powershell
npm run tauri build -- --bundles nsis
```

本地 SQLite 数据保存于 `%LOCALAPPDATA%\com.ruststock.desktop\stock.sqlite3`，首次启动自动初始化并按版本化迁移（v1–v8）无损升级，自选/预警/基金关注均保留软删除语义（`removed_at`）。

## 离线校验命令

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm test
npm run build
```

真实上游只读抽查与打包冒烟清单见 [TESTING-AND-VERIFICATION.md](docs/reference/TESTING-AND-VERIFICATION.md)。

## 文档导航（渐进式披露）

文档按读者与维护任务分层组织，避免单页堆砌：

| 类别 | 文档 | 适用场景 |
| --- | --- | --- |
| **AI 编码代理入口** | [AGENTS.md](AGENTS.md) | AI 编码助手常驻入口：验证命令、全局不变量与按需路由指针 |
| **系统架构** | [SYSTEM-OVERVIEW.md](docs/architecture/SYSTEM-OVERVIEW.md) | 进程分层、5 个后台任务、Tauri IPC/事件模型、托盘与 SQLite 持久化 |
| **数据源与协议不变量** | [MARKET-DATA-ROUTING.md](docs/reference/MARKET-DATA-ROUTING.md) | 多市场路由矩阵、TDX/东财/新浪/腾讯/Yahoo 协议陷阱、复权/时区/单位口径 |
| **测试与打包指南** | [TESTING-AND-VERIFICATION.md](docs/reference/TESTING-AND-VERIFICATION.md) | 离线 Fixture 规范、串行在线抽查、Windows NSIS 打包与实机验收清单 |
| **关键架构决策（ADR）** | [docs/adr/](docs/adr/README.md) | 复合主键、TDX 市场物理隔离、基金净值防重入兜底等核心权衡 |
| **重写基线与路线图** | [GO-STOCK-REWRITE-SPEC.md](docs/GO-STOCK-REWRITE-SPEC.md) · [PHASES.md](docs/PHASES.md) | `go-stock` 行为对照口径、分阶段交付顺序与 Phase 2–4E 设计稿（[docs/design/](docs/design/README.md)） |
| **历史验收归档** | [PHASE-HISTORY.md](docs/verification/PHASE-HISTORY.md) | Phase 0–4E 阶段回放记录、在线抽查结果与历史安装包 SHA-256 |

## 参与贡献与许可

- 开发流程与提交规范见 [CONTRIBUTING.md](CONTRIBUTING.md)，版本变更见 [CHANGELOG.md](CHANGELOG.md)。
- 本项目基于 [MIT License](LICENSE) 开源。
