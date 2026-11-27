use std::{future::Future, pin::Pin};

use chrono::NaiveDate;

use crate::{
    eastmoney,
    instrument::Instrument,
    sina_kline,
    tdx_mac::{self, Adjust, DailyKLinePage, MacClientConfig, Market},
    tdx_std::{self, TdxStdConfig},
    tencent_kline,
};

pub const INITIAL_CHAIN_ORDER: &[&str] = &[
    tdx_mac::SOURCE_ID,
    eastmoney::SOURCE_ID,
    sina_kline::SOURCE_ID,
    tencent_kline::SOURCE_ID,
    tdx_std::SOURCE_ID,
];

pub const PAGED_CHAIN_ORDER: &[&str] =
    &[tdx_mac::SOURCE_ID, eastmoney::SOURCE_ID, tdx_std::SOURCE_ID];

pub type SourceFuture<'a> =
    Pin<Box<dyn Future<Output = Result<DailyKLinePage, String>> + Send + 'a>>;

pub trait DailyKlineSource: Send + Sync {
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        adjust: Adjust,
        limit: usize,
        before: Option<NaiveDate>,
    ) -> SourceFuture<'a>;
}

pub struct TdxMacSource {
    pub config: MacClientConfig,
}

impl DailyKlineSource for TdxMacSource {
    fn id(&self) -> &'static str {
        tdx_mac::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        tdx_mac::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        adjust: Adjust,
        limit: usize,
        before: Option<NaiveDate>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            let market =
                Market::from_code(instrument.market.as_ref()).map_err(|e| e.to_string())?;
            let mut page = match before {
                Some(cutoff) => {
                    let cutoff_str = cutoff.format("%Y-%m-%d").to_string();
                    tdx_mac::fetch_daily_kline_before(
                        market,
                        instrument.symbol.as_ref(),
                        limit,
                        &cutoff_str,
                        adjust,
                        &self.config,
                    )
                    .await
                    .map_err(|e| e.to_string())?
                }
                None => tdx_mac::fetch_daily_kline(
                    market,
                    instrument.symbol.as_ref(),
                    limit,
                    adjust,
                    &self.config,
                )
                .await
                .map_err(|e| e.to_string())?,
            };
            if page.name.is_empty() {
                page.name = instrument.name.to_string();
            }
            Ok(page)
        })
    }
}

pub struct EastMoneySource {
    pub client: reqwest::Client,
}

impl DailyKlineSource for EastMoneySource {
    fn id(&self) -> &'static str {
        eastmoney::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        eastmoney::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        adjust: Adjust,
        limit: usize,
        before: Option<NaiveDate>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            eastmoney::fetch_daily_kline(&self.client, instrument, limit, before, adjust)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct SinaKlineSource {
    pub client: reqwest::Client,
}

impl DailyKlineSource for SinaKlineSource {
    fn id(&self) -> &'static str {
        sina_kline::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        sina_kline::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        adjust: Adjust,
        limit: usize,
        before: Option<NaiveDate>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            sina_kline::fetch_daily_kline(&self.client, instrument, limit, before, adjust)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct TencentKlineSource {
    pub client: reqwest::Client,
}

impl DailyKlineSource for TencentKlineSource {
    fn id(&self) -> &'static str {
        tencent_kline::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        tencent_kline::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        adjust: Adjust,
        limit: usize,
        before: Option<NaiveDate>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            tencent_kline::fetch_daily_kline(&self.client, instrument, limit, before, adjust)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct TdxStdSource {
    pub config: TdxStdConfig,
}

impl DailyKlineSource for TdxStdSource {
    fn id(&self) -> &'static str {
        tdx_std::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        tdx_std::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        adjust: Adjust,
        limit: usize,
        before: Option<NaiveDate>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            let market =
                Market::from_code(instrument.market.as_ref()).map_err(|e| e.to_string())?;
            tdx_std::fetch_daily_kline(
                market,
                instrument.symbol.as_ref(),
                instrument.name.as_ref(),
                limit,
                before,
                adjust,
                &self.config,
            )
            .await
            .map_err(|e| e.to_string())
        })
    }
}

pub struct KlineRouter {
    sources: Vec<Box<dyn DailyKlineSource>>,
}

impl KlineRouter {
    pub fn new(sources: Vec<Box<dyn DailyKlineSource>>) -> Self {
        Self { sources }
    }

    pub fn live(
        mac_config: MacClientConfig,
        tdx_std_config: TdxStdConfig,
        eastmoney_client: reqwest::Client,
        sina_client: reqwest::Client,
        tencent_kline_client: reqwest::Client,
    ) -> Self {
        Self::new(vec![
            Box::new(TdxMacSource { config: mac_config }),
            Box::new(EastMoneySource {
                client: eastmoney_client,
            }),
            Box::new(SinaKlineSource {
                client: sina_client,
            }),
            Box::new(TencentKlineSource {
                client: tencent_kline_client,
            }),
            Box::new(TdxStdSource {
                config: tdx_std_config,
            }),
        ])
    }

    fn find_source(&self, id: &str) -> Option<&dyn DailyKlineSource> {
        self.sources
            .iter()
            .find(|src| src.id().eq_ignore_ascii_case(id))
            .map(|src| src.as_ref())
    }

    /// Routes a daily K-line request with strict market isolation:
    /// - `SH / SZ / BJ` (stocks, indices, ETFs):
    ///   - Initial (`before = None`): `tdx-mac -> eastmoney -> sina -> tencent -> tdx`
    ///   - Paged (`before = Some(...)`): `tdx-mac -> eastmoney -> tdx` (skipping `sina` & `tencent`)
    /// - `HK / US / CSI / GLOBAL`: PHYSICALLY BLOCKED from ever entering the A-share MAC main /
    ///   Sina / Tencent / TDX-std chain (preventing 02202.HK -> 002202.SZ and 100.DJIA -> MarketSH
    ///   dirty data); their MAC Ex (`ExKLine2`) / EastMoney / Yahoo chains land in Phase 3B.
    pub async fn fetch(
        &self,
        instrument: &Instrument,
        adjust: Adjust,
        limit: usize,
        before: Option<NaiveDate>,
        pinned_source: Option<&str>,
    ) -> Result<DailyKLinePage, String> {
        if limit == 0 {
            return Err("请求条数必须大于 0。".to_string());
        }

        // Physical market guard (Phase 3 Design §1.1 #2): never let HK / US / CSI / GLOBAL enter MAC main.
        if !instrument.supports_a_share_kline() {
            return Err(format!(
                "「{} ({})」已隔离通达信 A 股主站防止跨市场串码；港美股、中证与海外指数的跨市场 K 线（MAC Ex / 东财 / Yahoo 兜底）将在 Phase 3B 接入，当前可正常查看实时报价与价位预警。",
                instrument.name,
                instrument.ts_code()
            ));
        }

        if let Some(pin) = pinned_source.map(str::trim).filter(|s| !s.is_empty()) {
            let Some(source) = self.find_source(pin) else {
                return Err(format!("未知的 K 线数据源「{pin}」。"));
            };
            if before.is_some() && !PAGED_CHAIN_ORDER.contains(&source.id()) {
                return Err(format!(
                    "数据源「{}」不支持向左分页加载更早历史。",
                    source.label()
                ));
            }
            return source.fetch(instrument, adjust, limit, before).await;
        }

        let order = if before.is_some() {
            PAGED_CHAIN_ORDER
        } else {
            INITIAL_CHAIN_ORDER
        };

        let mut errors = Vec::new();
        for &source_id in order {
            let Some(source) = self.find_source(source_id) else {
                continue;
            };
            match source.fetch(instrument, adjust, limit, before).await {
                Ok(page) => {
                    if before.is_some() && page.bars.is_empty() && !page.has_more {
                        return Ok(page);
                    }
                    if !page.bars.is_empty() {
                        return Ok(page);
                    }
                    errors.push(format!("{}：未返回有效 K 线", source.label()));
                }
                Err(err) => {
                    errors.push(format!("{}：{err}", source.label()));
                }
            }
        }

        Err(format!(
            "全部日 K 数据源均不可用（{}）。",
            errors.join("；")
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{
        instrument::SAMPLE,
        tdx_mac::{DAILY_PERIOD_CODE, DailyBar},
    };

    struct MockSource {
        id: &'static str,
        label: &'static str,
        calls: Arc<Mutex<Vec<&'static str>>>,
        outcome: Result<DailyKLinePage, String>,
    }

    impl DailyKlineSource for MockSource {
        fn id(&self) -> &'static str {
            self.id
        }

        fn label(&self) -> &'static str {
            self.label
        }

        fn fetch<'a>(
            &'a self,
            _instrument: &'a Instrument,
            _adjust: Adjust,
            _limit: usize,
            _before: Option<NaiveDate>,
        ) -> SourceFuture<'a> {
            self.calls.lock().unwrap().push(self.id);
            let res = self.outcome.clone();
            Box::pin(async move { res })
        }
    }

    fn sample_page(
        source: &str,
        label: &str,
        requested: Adjust,
        actual: Adjust,
        bars: Vec<DailyBar>,
        has_more: bool,
    ) -> DailyKLinePage {
        DailyKLinePage {
            code: "002241.SZ".into(),
            name: "歌尔股份".into(),
            source: source.into(),
            source_label: label.into(),
            host: None,
            period: DAILY_PERIOD_CODE.into(),
            requested_adjust: requested,
            actual_adjust: actual,
            latest_trading_date: bars.last().map(|b| b.trading_date.clone()),
            oldest_trading_date: bars.first().map(|b| b.trading_date.clone()),
            next_before_date: None,
            has_more,
            bars,
        }
    }

    fn one_bar(date: &str) -> DailyBar {
        DailyBar {
            trading_date: date.into(),
            open: 21.8,
            high: 22.1,
            low: 21.3,
            close: 21.61,
            volume: 55_013_560.0,
            amount: 1_194_571_392.0,
            turnover_rate: Some(1.74),
            change_value: Some(-0.21),
            change_percent: Some(-0.96),
            amplitude: Some(3.53),
            volume_ratio: None,
        }
    }

    #[test]
    fn http_fallback_candles_preserve_etf_price_precision() {
        let etf = Instrument::lookup("510300.SH").unwrap();
        let east = r#"{"rc":0,"data":{"code":"510300","market":1,"klines":["2026-11-27,4.161,4.162,4.173,4.151,100,1000,0.22,0.01,0.001,0.1"]}}"#;
        let sina = r#"[{"day":"2026-11-27","open":"4.161","close":"4.162","high":"4.173","low":"4.151","volume":"100"}]"#;
        let tx = r#"{"code":0,"data":{"sh510300":{"qfqday":[["2026-11-27","4.161","4.162","4.173","4.151","100"]]}}}"#;
        let pages = [
            eastmoney::parse_response(east.as_bytes(), &etf, Adjust::None, 1, None).unwrap(),
            sina_kline::parse_jsonp(sina, &etf, Adjust::None, 1).unwrap(),
            tencent_kline::parse_response(tx, &etf, Adjust::None, 1).unwrap(),
        ];
        for page in pages {
            let bar = &page.bars[0];
            assert_eq!(
                (bar.open, bar.close, bar.high, bar.low),
                (4.161, 4.162, 4.173, 4.151)
            );
        }
    }

    #[tokio::test]
    async fn follows_five_tier_initial_fallback_chain_in_exact_order() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let router = KlineRouter::new(vec![
            Box::new(MockSource {
                id: "tdx-mac",
                label: "通达信 MAC",
                calls: Arc::clone(&calls),
                outcome: Err("超时".into()),
            }),
            Box::new(MockSource {
                id: "eastmoney",
                label: "东方财富",
                calls: Arc::clone(&calls),
                outcome: Err("HTTP 403".into()),
            }),
            Box::new(MockSource {
                id: "sina",
                label: "新浪财经",
                calls: Arc::clone(&calls),
                outcome: Err("空响应".into()),
            }),
            Box::new(MockSource {
                id: "tencent",
                label: "腾讯财经",
                calls: Arc::clone(&calls),
                outcome: Err("解析失败".into()),
            }),
            Box::new(MockSource {
                id: "tdx",
                label: "通达信标准",
                calls: Arc::clone(&calls),
                outcome: Ok(sample_page(
                    "tdx",
                    "通达信标准",
                    Adjust::Hfq,
                    Adjust::Hfq,
                    vec![one_bar("2026-11-26")],
                    true,
                )),
            }),
        ]);

        let page = router
            .fetch(&SAMPLE, Adjust::Hfq, 800, None, None)
            .await
            .unwrap();
        assert_eq!(page.source, "tdx");
        assert_eq!(
            *calls.lock().unwrap(),
            vec!["tdx-mac", "eastmoney", "sina", "tencent", "tdx"]
        );
    }

    #[tokio::test]
    async fn paged_chain_skips_sina_and_tencent_and_respects_clean_exhaustion() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let cutoff = NaiveDate::from_ymd_opt(2023, 8, 7).unwrap();

        let router = KlineRouter::new(vec![
            Box::new(MockSource {
                id: "tdx-mac",
                label: "通达信 MAC",
                calls: Arc::clone(&calls),
                outcome: Err("连接中断".into()),
            }),
            Box::new(MockSource {
                id: "eastmoney",
                label: "东方财富",
                calls: Arc::clone(&calls),
                outcome: Err("限流".into()),
            }),
            Box::new(MockSource {
                id: "sina",
                label: "新浪财经",
                calls: Arc::clone(&calls),
                outcome: Ok(sample_page(
                    "sina",
                    "新浪财经",
                    Adjust::Qfq,
                    Adjust::Qfq,
                    vec![one_bar("2026-11-26")],
                    false,
                )),
            }),
            Box::new(MockSource {
                id: "tencent",
                label: "腾讯财经",
                calls: Arc::clone(&calls),
                outcome: Ok(sample_page(
                    "tencent",
                    "腾讯财经",
                    Adjust::Qfq,
                    Adjust::Qfq,
                    vec![one_bar("2026-11-26")],
                    false,
                )),
            }),
            Box::new(MockSource {
                id: "tdx",
                label: "通达信标准",
                calls: Arc::clone(&calls),
                outcome: Ok(sample_page(
                    "tdx",
                    "通达信标准",
                    Adjust::Qfq,
                    Adjust::Qfq,
                    vec![one_bar("2023-08-07")],
                    true,
                )),
            }),
        ]);

        let page = router
            .fetch(&SAMPLE, Adjust::Qfq, 400, Some(cutoff), None)
            .await
            .unwrap();
        assert_eq!(page.source, "tdx");
        assert_eq!(*calls.lock().unwrap(), vec!["tdx-mac", "eastmoney", "tdx"]);

        let exhaust_calls = Arc::new(Mutex::new(Vec::new()));
        let exhaust_router = KlineRouter::new(vec![
            Box::new(MockSource {
                id: "tdx-mac",
                label: "通达信 MAC",
                calls: Arc::clone(&exhaust_calls),
                outcome: Ok(sample_page(
                    "tdx-mac",
                    "通达信 MAC",
                    Adjust::Qfq,
                    Adjust::Qfq,
                    vec![],
                    false,
                )),
            }),
            Box::new(MockSource {
                id: "eastmoney",
                label: "东方财富",
                calls: Arc::clone(&exhaust_calls),
                outcome: Ok(sample_page(
                    "eastmoney",
                    "东方财富",
                    Adjust::Qfq,
                    Adjust::Qfq,
                    vec![one_bar("2020-01-01")],
                    false,
                )),
            }),
        ]);
        let exhausted = exhaust_router
            .fetch(&SAMPLE, Adjust::Qfq, 400, Some(cutoff), None)
            .await
            .unwrap();
        assert!(exhausted.bars.is_empty());
        assert!(!exhausted.has_more);
        assert_eq!(*exhaust_calls.lock().unwrap(), vec!["tdx-mac"]);
    }

    #[tokio::test]
    async fn propagates_fixed_qfq_adjust_mismatch_and_supports_pinned_reload() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let router = KlineRouter::new(vec![
            Box::new(MockSource {
                id: "tdx-mac",
                label: "通达信 MAC",
                calls: Arc::clone(&calls),
                outcome: Err("超时".into()),
            }),
            Box::new(MockSource {
                id: "eastmoney",
                label: "东方财富",
                calls: Arc::clone(&calls),
                outcome: Ok(sample_page(
                    "eastmoney",
                    "东方财富",
                    Adjust::Hfq,
                    Adjust::Hfq,
                    vec![one_bar("2026-11-26")],
                    true,
                )),
            }),
            Box::new(MockSource {
                id: "sina",
                label: "新浪财经",
                calls: Arc::clone(&calls),
                outcome: Ok(sample_page(
                    "sina",
                    "新浪财经",
                    Adjust::Hfq,
                    Adjust::Qfq,
                    vec![one_bar("2026-11-26")],
                    false,
                )),
            }),
        ]);

        let pinned = router
            .fetch(&SAMPLE, Adjust::Hfq, 800, None, Some("eastmoney"))
            .await
            .unwrap();
        assert_eq!(pinned.source, "eastmoney");
        assert_eq!(*calls.lock().unwrap(), vec!["eastmoney"]);

        let pinned_sina = router
            .fetch(&SAMPLE, Adjust::Hfq, 800, None, Some("sina"))
            .await
            .unwrap();
        assert_eq!(pinned_sina.requested_adjust, Adjust::Hfq);
        assert_eq!(pinned_sina.actual_adjust, Adjust::Qfq);
    }

    #[tokio::test]
    async fn isolates_hk_us_csi_and_global_from_a_share_mac_main_chain() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let router = KlineRouter::new(vec![Box::new(MockSource {
            id: "tdx-mac",
            label: "通达信 MAC",
            calls: Arc::clone(&calls),
            outcome: Ok(sample_page(
                "tdx-mac",
                "通达信 MAC",
                Adjust::None,
                Adjust::None,
                vec![one_bar("2026-11-26")],
                false,
            )),
        })]);

        // HK (02202.HK must NEVER reach MAC main and collide with 002202.SZ), US, CSI, and GLOBAL (100.DJIA)
        for code in ["02202.HK", "00700.HK", "AAPL.US", "930599.CSI", "100.DJIA"] {
            let inst = Instrument::lookup(code).unwrap();
            let err = router
                .fetch(&inst, Adjust::None, 800, None, None)
                .await
                .unwrap_err();
            assert!(
                err.contains("Phase 3B"),
                "unexpected error for {code}: {err}"
            );
        }
        assert!(
            calls.lock().unwrap().is_empty(),
            "tdx-mac must NEVER be invoked for HK/US/CSI/GLOBAL"
        );

        // BJ, SH index, and SH ETF DO pass through cleanly to the A-share chain
        for code in ["920799.BJ", "000001.SH", "510300.SH"] {
            let inst = Instrument::lookup(code).unwrap();
            let page = router
                .fetch(&inst, Adjust::None, 800, None, None)
                .await
                .unwrap();
            assert_eq!(page.source, "tdx-mac");
        }
        assert_eq!(calls.lock().unwrap().len(), 3);
    }
}
