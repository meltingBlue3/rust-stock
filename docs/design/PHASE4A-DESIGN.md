# Phase 4A 设计：市场看板、快照历史回放与资金流下钻

> 范围：Phase 4A（市场看板）——财联社市场快照与 SQLite 历史回放（首个交付）、东方财富行业/概念资金流排行与日内趋势、成分股下钻至股票看盘工作台、新浪个股资金流排行与趋势。
> 基线：[重写 Spec](../GO-STOCK-REWRITE-SPEC.md)（`go-stock@b8535cbb0f876c51f8e2f0b5e24736357de4faef`）· 路线图：[PHASES.md](../PHASES.md) · 现有工作台原型：[workbench.html](workbench.html) · 交互设计原型：[phase4a-market-board.html](phase4a-market-board.html)

---

## 1. 入口架构与 Phase 4 演进骨架

沿用现有 `48px` 深蓝顶栏（`#12243a`）与 `.workbench-mode` 分段切换器，确保 `1280×720` 与 `1440×900` 均不拥挤：

- **Phase 4A 顶栏模式切换**（3 项）：`股票 · ETF` | `基金` | `市场看板`
  - 切换至 `市场看板` 时，主工作区切换为看板视图，隐藏股票搜索框，保留全局状态与预警/托盘按钮，并通过 React `<Activity>` 保留股票与基金工作台已加载状态。
  - 看板内采用轻量二级分段导航：`市场快照`（首个交付，默认） | `行业资金流` | `概念资金流` | `个股资金流`。
  - 从板块/概念成分股或指数/个股资金榜点击「看盘 ↗」时，按精确复合身份 `(market, kind, symbol)` 切回 `股票 · ETF` 并选中目标标的，同时在主区顶部展示可一键返回的轻量面包屑条（`← 返回 市场看板 · 半导体成分股`），保留看板原日期与抽屉上下文。
- **Phase 4B–4E 导航演进预留**：
  - **4B（资讯与异动）**：在 `市场看板` 内扩展 `资讯·龙虎榜`、`盘中异动` 子标签（或升格顶栏为 `资讯·异动` 独立入口）。
  - **4C（图表与信号监控）**：在 `股票 · ETF` 图表工具栏扩展 `集合竞价 / 指标 / 画线`，顶栏 `🔔 预警` 升级为 `监控与信号`（含独立监控池与信号流水）。
  - **4D（扫描与回测）**：顶栏新增 `扫描·回测` 工作台模式（条件筛选 / 全市场买卖点 / MASS 扫描与规则回测）。
  - **4E（交易记录）**：顶栏新增 `交易记录` 工作台模式（手工交易日志 / FIFO 盈亏 / 每日操作计划），并在股票自选栏补齐分组、排序、概念标签与成本持仓。

---

## 2. 首个交付：财联社市场快照与 SQLite 历史回放

### 2.1 数据源与字段口径（严格对齐旧版 `market_statistic_api.go`）

- **上游接口**：`GET https://x-quote.cls.cn/quote/index/home?app=CailianpressWeb&os=web&sv=8.4.6`（`Referer: https://www.cls.cn/`）。
- **核心载荷**：
  - `data.index_quote[]`：`secu_code`（`sh000001`/`sz399001`/`sz399006`/`sh000688`）、`secu_name`、`last_px`、`change`（小数，展示乘 `100`）、`change_px`、沪深 `up_num` / `down_num` / `flat_num`。
  - `data.up_down_dis`：`rise_num`（上涨）、`fall_num`（下跌）、`flat_num`（平盘）、`suspend_num`（停牌）、`up_num`（涨停）、`down_num`（跌停）、`average_rise`（平均涨幅），以及 11 档分布 `down_10, down_8, down_6, down_4, down_2, flat_num, up_2, up_4, up_6, up_8, up_10`。
- **派生指标公式**：
  - `up_ratio = rise_num / (rise_num + fall_num) * 100`（分母为 0 时取 `0.0`）
  - `up_down_ratio = fall_num > 0 ? rise_num / fall_num : rise_num`
  - `limit_ratio = down_num > 0 ? up_num / down_num : up_num`
  - `sentiment_desc`（7 档）：`≥2` `普涨(极强)` · `≥1.5` `偏强` · `>1` `稍强` · `==1` `中性` · `>0.5` `稍弱` · `>0` `偏弱` · `else` `普跌(冰点)`

### 2.2 交易日口径、快照时间与重复采集规则

1. **交易日口径（统一使用 `Asia/Shanghai` 北京时间，而非本机系统时区）**：
   - 复用 Phase 3A `alerts.rs` / `market_calendar_cache` 的 A 股交易日与时段判定。
   - **「实时」模式**：
     - 若当前为 A 股交易日且已过 `09:15`：请求财联社实时快照，归属交易日为当日 `YYYY-MM-DD`，盘中（`09:25–11:31`、`13:00–15:01`）每 60 秒自动采集落库；收盘后允许手动刷新获取当日收盘终值并更新该日最后采样点。
     - 若当前为非交易日（周末/节假日）或当日开盘前（`< 09:15`）：**严禁把休市日写成新的交易日脏记录**。实时视图优先读取 SQLite 中最近一个有快照的交易日（显式标注「非交易日 · 展示最近记录 `YYYY-MM-DD HH:MM`」）；若本机库完全为空且用户主动触发实时拉取，可展示上游最新截面并标注「财联社最新截面 · 休市只读（未新建休市日记录）」，直到下一交易日开盘后正常建档。
   - **「历史回放」模式**：用户显式选择某日期 `YYYY-MM-DD` 后，**仅查询 SQLite 该日记录，严禁静默回退到其他日期**。若该日无记录，必须呈现明确的「无记录」空状态并区分「休市日」与「该交易日无本地采集快照」，仅提供手动点击跳转至最近有记录交易日的按钮。
2. **快照时间口径**：
   - 每条快照同时保存 `trade_date`（`YYYY-MM-DD`）、`snap_minute`（`HH:MM`，用于折线时间轴与幂等主键）与 `fetched_at`（Unix 秒 + `HH:MM:SS` 用于精确展示最近采集时间）。
   - 界面溯源条统一展示：`状态标签（实时 / 历史回放 / 休市回退 / 刷新失败）` + `实际来源（财联社 x-quote / SQLite 本地回放）` + `交易日与快照时间（YYYY-MM-DD HH:MM CST）`。
3. **重复采集处理（幂等 UPSERT）**：
   - SQLite 以 `PRIMARY KEY (trade_date, snap_minute)` 约束市场快照表。
   - 同一分钟内多次触发采集（如定时采集与手动点击刷新撞车），执行 `INSERT ... ON CONFLICT(trade_date, snap_minute) DO UPDATE`，原地刷新数值与 `fetched_at`，不产生重复时间点；前端时间轴严格按 `snap_minute ASC` 升序渲染。

### 2.3 六种界面状态规范

| 状态 | 触发条件 | 界面表现与操作约束 |
| --- | --- | --- |
| **首次加载** | 首次进入看板且尚无任何缓存 | 展示骨架占位与「正在加载财联社市场快照…」提示，不渲染假零值。 |
| **实时正常** | 交易日实时拉取成功并落库 | 绿点溯源条（`实时 · 财联社 x-quote · YYYY-MM-DD HH:MM`），支持点击/拖动日内时间轴检视任意历史分钟点并一键「恢复最新」。 |
| **历史回放** | 用户选中历史日期且 SQLite 有数据 | 顶栏切换为石板蓝/琥珀「历史回放 · SQLite 只读」徽章，禁用自动轮询，隐藏「刷新」改为「回到实时」，支持时间轴回放该日全天演变。 |
| **日期无记录** | 所选历史日无 SQLite 快照 | 清空主图避免串日误读，居中空态卡明确区分「非交易日（休市）」与「交易日未采集」，列出最近 3 个已有本地快照的交易日快捷跳转 +「回到实时」。 |
| **刷新失败（保缓存）** | 实时模式已有当前快照，但本轮上游请求失败 | **保留当前有效画面与原快照时间**，在控制栏下方弹出非破坏性琥珀警告条（含失败原因、原快照时间与「立即重试」按钮），绝不将家数清空或置零。 |
| **首屏失败（无缓存）** | 实时模式尚无当日或可回退缓存且上游失败 | 展示错误态卡片（展示请求目标 `x-quote.cls.cn/quote/index/home` 与错误详情），提供「重试采集」及「查看最近历史快照（若有）」入口。 |

---

## 3. 资金流排行、日内趋势与成分股下钻（4A 后半段）

### 3.1 行业与概念资金流（东财 `bkzj/getbkzj`）

- **上游与参数**：
  - 行业板块：`https://data.eastmoney.com/dataapi/bkzj/getbkzj?key=f62&code=m%3A90%2Bs%3A4`
  - 概念板块：`https://data.eastmoney.com/dataapi/bkzj/getbkzj?key=f62&code=m%3A90%2Bt%3A3`
  - 字段：`f12`（东财 `BKxxxx` 代码）、`f14`（名称）、`f62`（主力净流入，单位**元**，展示为 `亿元`，保留 2 位小数）。
- **视图与交互**：
  - 默认展示 **发散条形排名图（流入 Top 10 向右红柱 / 流出 Top 10 向左绿柱）** + 下方 **流入 Top 20 / 流出 Top 20 双栏表**。
  - 支持切换至 **日内趋势对比图**（多板块折线 + 点击聚焦单一板块高亮 + 播放/暂停/倍速时间轴回放 + 下拉临时添加其他板块），并沿用与市场快照一致的实时/历史日期切换与 SQLite 持久化（盘中每 60s 采集，`9:29` 前采样丢弃）。

### 3.2 成分股下钻与股票工作台跳转（东财 `push2 → push2delay`）

- **上游与降级**：按旧版 `bk_constituents_api.go` 顺序尝试 `push2.eastmoney.com` → `push2delay.eastmoney.com`，分页参数 `pn`/`pz=100`/`fid=f62`/`fs=b:{bkCode}`，请求完整 13 项行情与主力净流入字段；停牌或缺失字段（`"-"`）在 Rust 层保留 `Option<f64>`，界面渲染为 `—` 而非伪造 `0.00`。
- **切域透明性**：若 `push2` 发生 EOF/WAF 断连并回退至 `push2delay`，抽屉头部溯源条以琥珀标签明示 `来源：东财 push2delay（主域降级）`。
- **复合身份映射（`f13 + f12` → `(market, kind, symbol)`）**：
  - `f13 == 1` → `SH:stock:{f12}`（如 `600519` / `688981`）
  - `f13 == 0` 且 `f12` 以 `4`/`8`/`92` 开头 → `BJ:stock:{f12}`（北交所防误判为深市）
  - `f13 == 0` 其余 → `SZ:stock:{f12}`（如 `002241` / `300750`，严格保留前导零）
  - 点击成分股行或「看盘 ↗」→ 调用现有 `selectInstrument` 路径切至 `股票 · ETF`，加载该股实时报价、主 K 线或分时，并附带「← 返回市场看板」面包屑条。

### 3.3 个股资金流（新浪 `MoneyFlow`）

- **个股资金榜**：`vip.stock.finance.sina.com.cn/quotes_service/api/json_v2.php/MoneyFlow.ssl_bkzj_ssggzj`（`page=1&num=20&sort={sort}&asc=0`），支持全部 9 档排序（总资金 `netamount/outamount/ratioamount`、主力 `r0_net/r0_out/r0_ratio`、散户 `r3_net/r3_out/r3_ratio`）。
- **单位换算**：资金额除以 `10,000` 展示为 `万元`；`changeratio`/`ratioamount`/`r0_ratio`/`r3_ratio` 乘 `100` 展示 `%`；`turnover` 除以 `100` 展示 `%`。
- **口径诚实标示**：明确标注「新浪实时排行（不支持按历史日回放）」，避免与左侧 SQLite 历史回放语义混淆。
- **日级资金趋势预览**：点击个股行在侧栏/抽屉加载新浪 `MoneyFlow.ssl_qsfx_zjlrqs` 近 20 日净流入趋势，并提供「在看盘工作台打开 ↗」。

---

## 4. SQLite v4 迁移草案与 Rust / IPC 边界

- **迁移文件**：`src-tauri/migrations/004_phase4a_market_board.sql`（`PRAGMA user_version = 4`）：
  1. `market_snapshots`：`PRIMARY KEY (trade_date, snap_minute)`，存涨跌家数、涨跌停、比率、情绪文案、平均涨幅、沪深分市家数、11 档分布（`dist_json`）、核心指数快照（`indices_json`）、`source`、`fetched_at`。
  2. `sector_fund_flow_snapshots`：统一承载行业（`board_type = 'industry'`）与概念（`board_type = 'concept'`），`PRIMARY KEY (board_type, trade_date, snap_minute, bk_code)`，存 `bk_name`、`net_inflow_yuan`、`fetched_at`，并建 `(board_type, trade_date, snap_minute)` 与 `(board_type, bk_code, trade_date)` 索引，保留按天分批清理策略。
- **新增 Rust 模块**：`market_board.rs`（财联社解析与落库、回放查询）、`fund_flow.rs`（东财板块/概念/成分股与新浪个股资金流）。
- **新增 Tauri IPC 命令**：
  - M1：`market_snapshot_refresh`、`market_snapshot_by_date`、`market_snapshot_dates`（返回已有本地快照的交易日清单，驱动日历高亮与无记录快捷跳转）。
  - M2：`sector_fund_flow_refresh`、`sector_fund_flow_rank`、`sector_fund_flow_trend`、`sector_constituents`。
  - M3：`stock_money_rank`、`stock_money_trend`。

---

## 5. Phase 4A 三步交付与验收清单

1. **4A-1（首个交付 · 财联社市场快照闭环）**：离线回放同一份 `x-quote.cls.cn/quote/index/home` 原始 JSON 对照旧版解析；验证同分钟重复采集 UPSERT、重启后按交易日回放、非交易日不写入脏日、日期无记录空态与上游失败保缓存/错误态；完成真实上游只读抽查。
2. **4A-2（东财行业/概念资金流与成分股下钻）**：离线样本回放行业/概念排行与 `push2 → push2delay` 成分股（含停牌 `"-"` 与北交所 `f13=0` 识别）；验证发散排名、趋势回放、成分股下钻并正确以 `(market, kind, symbol)` 打开股票工作台。
3. **4A-3（新浪个股资金流补齐）**：离线样本对照新浪 9 档排序、万元/百分比/换手率口径及日级资金趋势，完成跳转看盘与整批回归测试。
