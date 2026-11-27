# Phase 2 轻量设计：多股状态、切源规则与托盘预警

> 范围：Phase 2（沪深 A 股可用版）——沪深 A 股搜索、多只自选与定时报价刷新、主 K 线首屏/分页降级链、价位预警与系统托盘后台运行。
> 基线：[重写 Spec](../GO-STOCK-REWRITE-SPEC.md) · 路线图：[PHASES.md](../PHASES.md) · 基础布局原型：[workbench.html](workbench.html) · 预警与托盘链路原型：[phase2-alert-tray.html](phase2-alert-tray.html)

---

## 1. 多股与切源状态规则

### 1.1 状态分层（请求态与已加载口径严格分离）

```text
ActiveSelection { selectionSeq, instrument }
QuotesStore     { byKey: Map<InstrumentKey, QuoteEntry>, batchSeq, lastRefreshError }
KlineViewState  {
  requestedAdjust: "qfq" | "hfq" | "none",
  bars: DailyBar[],
  loaded: LoadedSeriesMeta | null,   // 仅在响应成功后写入，失败清空 bars 时同步置 null
  loadingInitial, loadingMore,
  initialError, pageError, pageErrorRequiresReload
}
```

- **单一归属原则**：主区当前标的的报价请求与 K 线请求共享 `selectionSeq`。
  - 任何异步结果回写前必须满足 `currentSelectionSeq === selectionId && currentReqSeq === reqId`。
  - 过期报价直接丢弃并返回 `false`，**严禁**触发新 K 线请求或覆写当前标的状态。

### 1.2 四类高频场景转换表

| 场景 | 触发动作 | 状态规则与 UI 反馈 |
| --- | --- | --- |
| **快速切股** | 连续搜索或连点自选 A → B → C | 每次切股递增 `selectionSeq`，立即切换主区标题为目标标的，若 `QuotesStore.byKey` 有缓存先展示并标示原行情时间；同时发起 B/C 的报价与首屏 K 线。慢返回的 A/B 响应因 `selectionSeq` 不匹配被丢弃，确保报价与图表始终归属同一标的。 |
| **过期报价** | 多只自选定时刷新（如 3–5 秒）或切回已缓存标的 | 批量报价走 `batchSeq` 按 `(market, kind, symbol)` 局部更新 `byKey`，仅当新报价 `(tradingDate, time)` 不早于缓存时覆盖。单次网络超时或 HTTP 异常**保留上次有效报价**，在报价来源区标注「上次更新 HH:MM:SS · 刷新失败（点击重试）」，不把现价清空或伪造为 `0.00`；真实 `0.00` 价（如集合竞价前）按旧版 `price → ask1 → bid1 → prevClose` 口径计算涨跌。 |
| **切源重载** | 首屏降级或翻页过程中主源失败切至备用源 | **首屏链**：`tdx-mac`（5s 超时）→ `eastmoney`（`fqt`: `qfq=1/hfq=2/none=0`）→ `sina`（固定前复权）→ `tencent`（固定前复权）→ `tdx`（标准协议）。<br>**分页链**：`tdx-mac` → `eastmoney` → `tdx`（跳过不支持 `before` 的新浪/腾讯）。<br>**合并硬约束**：仅当 `(code, period, source, actualAdjust)` 四项全一致时才追加历史页。若分页阶段切源（如首屏为 `tdx-mac`，翻页仅 `eastmoney` 有数据），**阻止混源拼接**，保留原图并弹出提示条提供「重新加载同口径序列（切至东方财富）」按钮，触发整段同源重拉。若首屏降级至固定前复权源而请求为 `hfq`/`none`，仅在响应成功后设置 `loaded.actualAdjust = "qfq"` 并展示复权差异条（图表可展示，后台预警/回测不消费不匹配口径）。 |
| **失败重试** | 区分无历史、翻页失败、同口径刷新失败、首屏/切复权失败 | 1. **无更早历史**：后端返回 `Ok(bars=[], hasMore=false)`，按钮置为禁用「暂无更早数据」，不报红错。<br>2. **翻页失败 / 切源阻塞**：保留当前图表，顶部显示非破坏性错误条，分别提供「重试加载更早」或「重新加载同口径」。<br>3. **同复权刷新失败**：保留当前匹配的 `bars` 与 `loaded`，展示非破坏性「刷新失败 · 重试刷新」条。<br>4. **首屏或切换复权失败**：清空 `bars` 与 `loaded = null`，消除旧来源/旧复权/旧截至日期，展示全区失败态与「重试加载 `<请求复权>` 日 K」。 |

---

## 2. 价位预警与系统托盘链路设计

交互链路详见原型：[phase2-alert-tray.html](phase2-alert-tray.html)（完整覆盖 **创建价位预警 → 隐藏至托盘 → 收到通知 → 回到标的**）。

### 2.1 数据模型与持久化（SQLite 迁移 `002_alerts.sql`）

- **`price_alerts`**：`id`、`market`、`kind`、`symbol`、`name`、`rule_type`（`price_above` / `price_below` / `change_pct_up` / `change_pct_down`）、`threshold`、`cooldown_seconds`（默认 `300`，对齐旧版 5 分钟 TTL）、`once_per_day`（bool）、`enabled`、`last_triggered_at`、`last_triggered_date`、`created_at`、`removed_at`（软删除）。
- **`alert_events`**：`id`、`alert_id`、`market`、`kind`、`symbol`、`trigger_price`、`change_percent`、`quote_time`、`source`、`triggered_at`、`acknowledged_at`（用于托盘菜单回看与点击回跳）。

### 2.2 后台评估、去重与时段规则

1. **评估入口**：Rust 后台定时任务（默认盘中每 5 秒批量拉取「自选 ∪ 启用预警标的」的腾讯实时报价，并通过 Tauri event 推送给前端更新自选列表与当前报价，避免前后端重复轮询）。
2. **有效价口径**：沿用旧版 `effective_price = price > 0 ? price : ask1 > 0 ? ask1 : bid1`；有效价缺失、网络失败或字段异常时跳过评估，不误触也不清空冷却态。
3. **交易时段与验收开关**：默认仅在 A 股交易日 `09:15–11:30`、`13:00–15:00`（北京时间）触发常规预警；提供设置项或「单次盘外验证模式 / 测试通知」以便非盘中在干净 Windows 安装版验收托盘通知链路。
4. **去重语义**：同一 `alert_id` 触发后写入 `last_triggered_at` 与 `last_triggered_date`；冷却期内或已满足当日仅一次时不再重复推送，跨交易日自动恢复。

### 2.3 窗口关闭、托盘与通知回跳

| 节点 | 行为规范 |
| --- | --- |
| **创建预警** | 在个股报价栏点击「价位预警」打开轻量面板；保存入 SQLite 后，自选行显示预警数量角标，K 线主图绘制水平虚线参考线（`预警 ≥ 22.00`）。 |
| **隐藏至托盘** | 顶部工具栏提供「隐藏至托盘」快捷按钮；点击窗口关闭（`×`）时弹出确认框（可选「最小化到托盘继续监控」或「退出 Rust Stock」）。隐藏后窗口不可见，托盘图标常驻并更新 tooltip（如 `Rust Stock · 监控 2 条预警`），后台任务持续运行。 |
| **收到通知** | 命中阈值后通过 Windows 原生通知（`tauri-plugin-notification`）推送标题与摘要（标的、现价、涨跌幅、命中规则、行情时间），同步记录 `alert_events` 并刷新托盘最近触发项。 |
| **回到标的** | 点击通知或在托盘右键菜单点击触发记录 → 唤醒并取消最小化主窗口（`show` + `unminimize` + `set_focus`）→ 向前端发送 `focus-alert-instrument` 事件 → 前端递增 `selectionSeq` 切换至目标标的、高亮已触发预警线并展示触发详情条。 |
| **确认退出** | 从托盘菜单「退出」或关闭对话框选「确认退出」→ 停止后台监控循环、释放托盘句柄并正常退出进程（不再发送任何通知）。 |

---

## 3. Phase 2 实施边界与通过条件

- **新增 Rust 模块与命令**：
  - 标的索引与搜索：内嵌旧仓库 A 股基础资料（保留前导零），支持代码 / 名称 / 拼音简称检索（`search_instruments`）。
  - 批量报价：`quote_batch`（腾讯单次批量查询多只沪深 A 股）+ 后台推送事件 `quotes-updated`。
  - K 线降级链：新增 `eastmoney.rs`、`sina_kline.rs`、`tencent_kline.rs`、`tdx_std.rs` 与统一路由器 `kline_router.rs`（每个新增源先做旧样本回放测试再接入）。
  - 预警与托盘：`alerts.rs`（SQLite CRUD + 评估 + 去重测试）+ Tauri `tray-icon` 与 `notification` 插件集成。
- **Phase 2 验收通过条件**（对照 [PHASES.md](../PHASES.md)）：
  1. 离线测试覆盖多股搜索、批量腾讯报价回放、首屏 5 级与分页 3 级降级链、切源复权提示与混源拦截、预警首次/午休/跨交易日/冷却去重。
  2. 在干净 Windows x64 安装版完成端到端链路：**搜索沪深 A 股 → 加入多只自选 → 查看日 K 与翻历史 → 创建价位预警 → 隐藏至托盘 → 收到一次 Windows 系统通知 → 点击回到目标标的 → 确认退出后监控停止**。
