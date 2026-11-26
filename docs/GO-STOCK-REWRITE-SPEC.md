# go-stock 核心功能重写 Spec

在本项目从零实现 go-stock 的非 AI 核心功能。首个交付环境为 Windows 本地桌面端，沿用旧版核心数据源、路由及可观察行为。首次启动建立新库，自选、监控池和交易日志从空开始。

## 旧仓库基准

- 本机源码 `C:\Users\zhang\Desktop\Github\go-stock`
- 基准提交 `b8535cbb0f876c51f8e2f0b5e24736357de4faef`（原分支 `dev`）
- [上游仓库](https://github.com/ArvinLovegood/go-stock)

新会话可直接读取本文件和上面的源码目录。源码链接指向基准提交。当前阶段和实施顺序见[分阶段路线图](PHASES.md)。需要确认基准实现时，用 `git -C "C:\Users\zhang\Desktop\Github\go-stock" show b8535cbb0f876c51f8e2f0b5e24736357de4faef:backend/data/sina_kline_api.go`。新实现、构建和测试均在新项目目录进行。

## 1. 产品范围

| 阶段 | 用户可用功能 |
| --- | --- |
| 首批 | 股票与指数搜索，A 股含北交所、港股、美股及场内 ETF 自选，分组、概念标签、排序、成本与持仓，实时报价，K 线与复权、翻历史，分时和分笔成交，价格预警、后台监控，基金自选及排行。 |
| 核心功能补齐 | 集合竞价、K 线指标与画线、信号监控与信号流水、全市场买卖点扫描、MASS 扫描及规则回测、行情条件筛选、市场看板与历史回放、个股与板块资金流、龙虎榜与游资、快讯与政策新闻、两种异动及统计、手工交易日志与每日操作计划。 |
| 独立验收 | 币安、Bitget、OKX 公开合约行情及衍生指标保留各自交易所来源。OKX 账户、委托和规则自动交易有独立的模拟与实盘流程，公开行情验收可单独完成。 |

应用内 AI 助手、Agent、模型配置、模型驱动的资讯总结与选股、对话与视觉分析、MCP、技能、知识库、记忆、AI 复盘及盘前生成、提示词回测与 AI 推荐回测均在范围外。保留普通行情搜索、确定性选股与技术指标、MASS 回测、手工计划和交易日志。飞书与钉钉的单向预警推送仍属通知功能。 [旧导航](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/frontend/src/router/router.js#L22) · [功能手册](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/docs/go-stock%E4%BD%BF%E7%94%A8%E6%89%8B%E5%86%8C.md#L131) · [通知配置](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/settings_api.go#L36)

## 2. 数据源和路由

同一个业务入口以旧版实现中的供应商、协议或 HTTP 路径、请求参数口径、降级顺序为基准。行情页、信号和回测有不同的取数路径时按用途兼容。表中路径用于识别旧源，具体字段、解析规则、代理和请求头以对应旧函数为准。

### 证券行情与成交

| 用途 | 当前数据源及有效顺序 | 源码依据 |
| --- | --- | --- |
| 股票、指数基础资料与搜索 | 初始内嵌 A、港、美股票资料，保留已建立的本地标的索引。通达信对 A 股及港美股基础数据增量校准。按开关使用 Tushare 更新 A 股及指数资料。名称、代码、拼音简称搜索保留本地索引和已有市场映射。 | [启动种子](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/main.go#L54) · [通达信更新](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app.go#L1289) · [Tushare 和本地搜索](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L291) |
| A 股及港股实时价 | 腾讯 `qt.gtimg.cn`，沪、深、北交所走各自市场代码，港股请求使用 `r_hk`。批量响应按 GB18030 解码并解析各市场盘口格式。 | [实时行情路由](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L382) |
| 美股实时价 | 新浪 `hq.sinajs.cn`，美股转 `gb_` 代码，按 GB18030 解码。腾讯和新浪是按市场分流的两个入口。 | [美股实时行情](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L475) |
| 自选简版分时和迷你图 | 腾讯 `web.ifzq.gtimg.cn` 的 `minute/query` 或美股 `UsMinute/query`。 | [简版分时](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L1646) |
| A 股主 K 线首屏 | 通达信 MAC 主站 `MACSymbolBars` → 东方财富 `push2his.eastmoney.com/api/qt/stock/kline/get` → 新浪 → 腾讯 → 通达信标准协议。旧链中 MAC 请求超时为 5 秒。 | [降级实现](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/sina_kline_api.go#L583) · [东财 K 线请求](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/eastmoney_kline_api.go#L274) |
| A 股主 K 线向左翻页 | 通达信 MAC → 东方财富 → 通达信标准协议。游标指向更早记录，新浪和腾讯首屏接口跳过。返回时间升序，边界按时间键去重。MAC 页偏移按本页实际返回条数推进，避免服务端返回 699 条时提前结束。 | [分页分支](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/sina_kline_api.go#L638) · [MAC 分页](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/tdx_kline_api.go#L618) |
| 港股、美股与指数主 K 线 | 港美股、中证指数使用通达信 MAC Ex `ExKLine2` → 东方财富。港美股仅日线且请求为空或不复权时，可再用 Yahoo Finance `query1.finance.yahoo.com`，首屏和分页同样适用。海外指数 `100.*` 直接走东方财富。中证与海外指数均无 Yahoo 兜底。 | [通达信扩展行情路由](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/tdx_kline_api.go#L582) · [Yahoo 限定](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/yahoo_finance_api.go#L33) |
| 自选快捷日 K | 旧快捷入口与主 K 线有独立路由。港股先通达信 MAC Ex，失败后转腾讯日 K。其余走旧 `GetHK_KLineData` 对应腾讯路径。 | [自选快捷日 K](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app.go#L3176) · [腾讯日 K](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L1743) |
| 分时成交与分笔 | 当日分时 A 股走通达信标准，港美股走 MAC。历史分时 A 股用 `StockHistoryTickChart`，港美股用 `ExTickChart`。当日全量分笔 A 股走 `StockFullTransaction`，港美股走 MAC 分页。历史分笔 A 股走 `StockHistoryFullTransactionWithTrans`，港美股走 `ExHistoryTransaction`。普通读取使用 5 分钟缓存，强刷直取。 | [分时分笔业务入口](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app.go#L3197) · [分笔实现](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/tdx_kline_api.go#L2325) |
| 集合竞价 | 通达信 `GetCallAuctionAuto` 按市场路由，A 股用标准协议，港美股用 MAC。 | [竞价路由](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/tdx_kline_api.go#L439) |
| 股票和 ETF 监控、全市场扫描 | 自选图表和监控池以主 K 线降级链取数，监控池独立于自选并支持按标的设周期。全市场信号扫描、MASS 扫描和 MASS 回测使用通达信标准 `GetKLineData`，保留板块或概念筛选、进度、取消、Excel 导出和各自的复权及回看参数。 | [监控池取数](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/frontend/src/components/kline/signalMonitor.ts#L1082) · [全市场扫描](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_signal_scanner.go#L297) · [MASS 扫描](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/mass_zone_scanner.go#L272) · [MASS 回测](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/mass_backtest.go#L425) |

### 基金、市场和资讯

| 用途 | 当前数据源及有效顺序 | 源码依据 |
| --- | --- | --- |
| 基金搜索、排名、净值及估值 | 东方财富基金搜索 `FundSearchAPI.ashx`、排名 `rankhandler.aspx`、场外历史净值 `/f10/lsjz`。基金卡片区分场内行情、场外公布净值和盘中估值，沿用适用的新浪基金行情、东方财富估值与历史净值路径。 | [基金数据](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/fund_data_api.go#L676) · [估值与最新净值](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/fund_data_api.go#L996) · [基金排行](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/fund_data_api.go#L1855) |
| 基金页 K 线 | 场内基金页走新浪 → 东方财富 → 腾讯，净值兜底沿用东方财富的净值来源。作为股票加入自选的场内 ETF 走股票 K 线入口。场外基金页用东方财富历史净值 → `pingzhongdata`，支持日、周、月净值序列。 | [基金 K 线](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/fund_kline_api.go#L46) · [股票主图复权规则](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/frontend/src/components/StockLightweightKlineChart.vue#L103) |
| 全市场条件筛选与板块归属 | 旧版通过东方财富 `data.eastmoney.com/dataapi/xuangu/list` 同步 A 股全市场快照，用户入口从本地 `all_stock_info` 查代码、名称、市场、行业和概念。用于扫描的板块与概念映射沿用同一快照。 | [东财选股数据](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L2446) · [快照更新](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app.go#L1271) · [本地筛选](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L2614) |
| 全球指数与市场统计 | 全球指数排名走腾讯 `proxy.finance.qq.com/ifzqgtimg/appstock/app/rank/indexRankDetail2`，指数分时走东方财富 `trends2`，`push2his` 失败切 `push2delay`。市场涨跌家数等快照走财联社 `x-quote.cls.cn/quote/index/home` 并落库。 | [腾讯全球指数](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_news_api.go#L460) · [指数分时](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/eastmoney_kline_api.go#L574) · [市场统计](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_statistic_api.go#L62) |
| 板块／概念资金流 | 东方财富 `data.eastmoney.com/dataapi/bkzj/getbkzj`，行业和概念用各自查询参数，保留日期、流入／流出排名、趋势、成分股下钻、历史快照。盘中每 60 秒采集。成分股使用东财 `push2` 和 `push2delay`。 | [板块资金流](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/bk_fund_flow_api.go#L35) · [概念资金流](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/concept_fund_flow_api.go#L34) · [成分股](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/bk_constituents_api.go#L51) |
| 个股资金与筹码 | 自选「资金趋势」日序列走新浪 `MoneyFlow.ssl_qsfx_zjlrqs`，个股资金榜走新浪 `MoneyFlow.ssl_bkzj_ssggzj`，保留净流入、流出及主力／散户排序项。自选的 A 股股东户数、增减和筹码集中度走东方财富 F10 `RPT_F10_EH_HOLDERNUM`。 | [资金榜](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_news_api.go#L750) · [资金趋势](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_news_api.go#L766) · [东财股东户数](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L2391) |
| 龙虎榜、游资与涨停梯队 | 东方财富龙虎榜与席位明细，游资归属使用旧的本地席位映射。涨停梯队走 `api.zizizaizai.com/v3/open/review/uplimit/hot`，显式历史日查询按请求日，最近交易日视图可按旧逻辑向前回退。 | [龙虎榜](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_news_api.go#L782) · [席位映射](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/lhb_seat_api.go#L236) · [涨停梯队](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_news_api.go#L1665) |
| 资讯与公告 | 市场快讯取财联社电报和新浪直播快讯。彭博市场页读 Bloomberg Markets RSS，政策新闻沿用代码中的部委配置和来源页面。东方财富提供原有公司公告、个股及行业研报。保留原文链接、发布时间、来源和去重。 | [财联社](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_news_api.go#L135) · [新浪](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_news_api.go#L368) · [彭博 RSS](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/bloomberg_news_api.go#L17) · [部委政策](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/policy_news_api.go#L206) · [市场研报与公告](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/market_news_api.go#L850) |
| 东方财富异动 | 东财 `push2ex.eastmoney.com/getAllStockChanges`，沿用原分类、分页、自选或市场筛选、历史和统计。 | [东财异动](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_changes_api.go#L84) · [东财异动历史](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_change_history_api.go#L52) |
| 通达信异动 | 标准协议 `GetStockUnusual`，沪、深、北交所各自维护游标，盘中每 30 秒取增量。每市场每交易日首轮建立基线，不补发，分页失败保留各自游标以便续读。沿用应用内合并提醒、落库和统计面板。 | [异动采集](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app_tdx_unusual_monitor.go#L50) · [定时入口](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app.go#L1072) · [统计入口](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app_tdx_unusual_stats.go#L16) |
| 公开衍生品行情 | `bn:` 币安 USDT-M、`bt:` Bitget 美股永续、`ok:` OKX。各走对应交易所公开行情与指标，保留各自合约代码、交易所口径和独立代理配置。OKX 首屏走 `candles`，更早历史走 `history-candles`。 | [币安 K 线](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/binance_futures_api.go#L161) · [Bitget K 线](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/bitget_futures_api.go#L141) · [OKX K 线](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/okx_trade_api.go#L393) |

## 3. 数据口径与关键行为

- **标的与时间。** 标的身份包含市场、品类及代码，保留前导零，搜索与行情适配时将 `600519.SH` 与 `sh600519` 等别名归一。港股扩展代码查到同号 A 股也视为错误。保存交易所交易日和行情时间，处理 A 股及香港午休、美股夏令时和当前入口定义的盘前／盘后。A 股交易日沿用旧版工作日与节假日查询口径。 [代码转换](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/utils.go#L67) · [扩展市场路由](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/tdx_kline_api.go#L277) · [交易时段](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app.go#L1515)
- **复权与分页。** 记录请求复权、实际复权、实际周期、来源及最后一条行情时间。日线及更长周期沿用旧 UI 的默认档和选择项。东方财富 `fqt` 映射为前复权 1、后复权 2、不复权 0。保留新浪／腾讯固定前复权和 MAC Ex 复权不可用的旧数据源能力。兼容图表可展示存在差异的回退结果并明确标注，自动预警和回测只消费匹配其复权口径的序列。显式区分无历史、数据源失败、过期缓存与真实零值。 [复权映射与降级](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/sina_kline_api.go#L564) · [UI 请求口径](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/frontend/src/components/StockLightweightKlineChart.vue#L140)
- **分笔与净值。** 分笔原始顺序在适配层统一成由早到晚，保留买、卖、中性及原有数量、金额单位。以全量数据算分档与净流入，表格可倒序。公布净值、估值、场内成交价分别保留来源和有效时间。净值合成仅用于展示，输出实际周期与合成标识。 [分笔说明](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/docs/go-stock%E4%BD%BF%E7%94%A8%E6%89%8B%E5%86%8C.md#L359) · [净值合成](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/fund_kline_api.go#L126)
- **自选与资产。** 保留自选、排序、分组归属、概念多对多、自选股成本数量和提醒价。取消自选及删除记录保留旧软删除语义。基金关注、净值、涨跌和历史可独立查询。 [自选与交易模型](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L172) · [分组](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_group_api.go#L12) · [概念标签](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_concept_api.go#L16)
- **预警与技术信号。** 保留价位、涨跌幅、计划区间、止盈止损、买卖点、SMI 区域信号及 TEMA 等旧可用类型。监控周期、15 路组合、日 K 扩展路数、`score`／`any`／`all`、灵敏度、去重和通知设置沿用旧行为。技术信号默认扫描节拍为 60 秒，支持调整、立即扫描和大池轮询。同一标的、周期、K 线时间、信号类型共享图表与后台去重。最小化或隐藏到托盘后仍工作，确认退出后停止。通知渠道按功能原样对照，通达信异动专用应用内通知。 [信号监控手册](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/docs/%E5%90%8E%E5%8F%B0%E4%B9%B0%E5%8D%96%E7%82%B9%E4%BF%A1%E5%8F%B7%E7%9B%91%E6%8E%A7.md#L56) · [退出与隐藏](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app_windows.go#L189)
- **统计与流水。** 信号收益按旧版信号 K 线收盘价、同标的同周期买卖配对，标注为信号统计。保留 TEMA 不进买卖收益、未平仓单独计数、区间起点前最多回看 120 天。手工交易日志保留买卖、日期、成交价、数量、费用、理由、收盘快照、盈亏统计和 Excel 导入及模板下载。手工操作计划保留情景、价位、状态、通知渠道和盘中触发。 [信号统计口径](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/docs/%E5%90%8E%E5%8F%B0%E4%B9%B0%E5%8D%96%E7%82%B9%E4%BF%A1%E5%8F%B7%E7%9B%91%E6%8E%A7.md#L114) · [交易日志实现](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/stock_data_api.go#L2800) · [操作计划监控](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app_monitor_plan.go#L27)
- **交易所执行。** OKX 的模拟与实盘分别配置和验证持仓、委托、成交、密钥和自动交易。自动执行开关默认关闭。模拟盘用于检查下单、撤单、止盈止损、重启恢复和超时后的交易所状态查询。 [OKX 接口](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app_okx.go#L216) · [OKX 信号执行逻辑](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/okx_signal_trade.go)

为避免重现旧版故障，场内基金 K 线的净值兜底应直接从东方财富净值入口读取可用的真实净值。旧版的场内 `GetFundHistoryNetValue` 会再次进入基金 K 线路由，全部场内源失败时存在重入路径。这里保留供应商与展示用途，修正调用链。 [基金 K 线兜底](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/fund_kline_api.go#L109) · [场内历史取数](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/fund_data_api.go#L1311)

## 4. 实现技术栈与首次启动

| 层 | 选择与职责 |
| --- | --- |
| 桌面 | Tauri 2 稳定系列。用官方 React TypeScript 模板起步。Tauri 负责窗口、托盘和系统通知，Windows 首先用原生 MSVC 工具链和 WebView2 打包验证。 [建项目](https://v2.tauri.app/start/create-project/) · [Windows 前置条件](https://v2.tauri.app/start/prerequisites/) |
| 界面 | React、TypeScript、Vite。K 线使用 Lightweight Charts，界面通过少量 Tauri 命令读写状态，订阅行情与扫描进度。 [Tauri 前端配置](https://v2.tauri.app/start/frontend/) · [Tauri IPC](https://v2.tauri.app/concept/inter-process-communication/) |
| 核心 | Rust 实现行情适配、协议解析、指标、扫描、后台任务和持久化。使用 `reqwest`、`tokio` 和 `serde` 处理 HTTP、异步任务与序列化。请求发起、响应解析与 Tauri 命令分别实现，解析逻辑可以独立用 `cargo test` 回放。 |
| 本地存储 | SQLite 与 `rusqlite`。在应用本地数据目录初始化数据库和版本化 SQL，后台执行读写。首次启动的默认配置与自选、信号监控、交易日志从新库创建。 [rusqlite 文档](https://docs.rs/rusqlite/latest/rusqlite/) |

首次启动可加载旧仓库随应用发布的三份基础标的数据和游资席位文件。它们是用于搜索与识别的内置资料。行情、市场快照和资讯由原数据源填充。后续启动读取本应用保存的设置与记录。 [内置标的数据](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/main.go#L54) · [席位文件](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/data/hot_money_seats.json)

## 5. 开工顺序

1. 在新目录启动官方 Tauri 模板，打出可安装的 Windows 应用。先用一个 Tauri 命令让 React 展示 Rust 返回的结果，确认从构建到安装的链路。 [Windows 打包](https://v2.tauri.app/distribute/windows-installer/)
2. 先实现一只 A 股从腾讯取实时价的链路，用旧响应样本验证 GB18030、标的代码和报价字段，再对真实上游做只读检查。加入和移除自选后，重启核对新库持久化。
3. 早期验证通达信 MAC 日 K 线及历史分页。使用基准提交中的旧适配器、锁定的 `gotdx` 版本和样本核对请求、时间、前复权及翻页边界。主源失败时再切至所列备用源，验收记录保留实际来源。 [原适配器](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/tdx_kline_api.go#L582) · [锁定依赖](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/go.mod#L14)
4. 在安装后的应用验证隐藏至托盘仍可监控并收到系统通知。随后按产品范围补齐其他市场、周期、统计与日志。 [系统托盘](https://v2.tauri.app/learn/system-tray/) · [通知插件的 Windows 支持](https://v2.tauri.app/plugin/notification/#supported-platforms)

## 6. 验收

| 场景 | 通过条件 |
| --- | --- |
| 路由回放 | 从旧适配器收集可授权使用的原始响应样本与请求元数据，用同一输入回放两版。比对市场编码、请求参数、协议调用顺序和最终来源。覆盖 A 股、北交所、港股、美股、场内 ETF、场外基金、指数。动态时间戳或请求 ID 不计入差异。 |
| 降级与坏数据 | 注入空响应、限流、超时、解码失败和错误市场代码。验证首屏和分页的独立调用序列、Yahoo 适用范围、切源复权提示、分页无重复、基金兜底不重入、缓存与错误状态。 |
| 数据结果 | 样本比对交易日、时间、价格、OHLC、量额、单位、涨跌、买卖方向和复权。对聚合 K 线、技术信号、FIFO 盈亏、板块和概念排名等离线计算，用确定的输入与旧版输出比对。口径和有意修正的差异须能追溯到对应测试。 |
| 预警与回放 | 覆盖首次开启、午休、跨交易日、重复触发、游标分页失败和恢复、关闭到托盘与正常退出，以及监控池和全市场扫描取数各自符合路由。 |
| 首次启动与持久化 | 全新安装时标的可搜索，自选、监控池与交易日志为空。新建自选、分组及预警后重启，验证项目、顺序、关联和设置完整恢复。 |
| 真实环境 | 在干净 Windows 环境安装，完成新建自选 → 查真实行情 → 翻较早 K 线 → 隐藏至托盘后收到一次预警。对目标网络环境的真实上游做只读抽样，报告每个源的响应状态和实际覆盖。 |

旧仓库已有可复用的验收参照。Yahoo 覆盖范围和代码映射见 [Yahoo 测试](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/yahoo_finance_api_test.go#L15)，通达信异动的基线、分页失败恢复见 [异动测试](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/app_tdx_unusual_monitor_test.go#L13)，MAC 深分页参照 [分页诊断](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/kline_paging_diag_test.go)，指标与 SMI 参照 [组合指标测试](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/signal_algo_ext_test.go) 和 [SMI 测试](https://github.com/ArvinLovegood/go-stock/blob/b8535cbb0f876c51f8e2f0b5e24736357de4faef/backend/data/signal_algo_smi_test.go)。

每接入一个旧来源，先对照基准样本，再接入用户入口。接口和内部实现可以按 Rust 与 React 的习惯设计，验收口径以本 Spec 及对应基准代码为准。
