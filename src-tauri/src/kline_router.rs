use std::{future::Future, pin::Pin};

use crate::{
    eastmoney,
    instrument::Instrument,
    kline::{KlineCutoff, KlinePeriod},
    sina_kline,
    tdx_mac::{self, Adjust, DailyKLinePage, MacClientConfig},
    tdx_mac_ex::{self, MacExClientConfig},
    tdx_std::{self, TdxStdConfig},
    tencent_kline, yahoo,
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

pub const HK_US_CHAIN_WITH_YAHOO: &[&str] = &[
    tdx_mac_ex::SOURCE_ID,
    eastmoney::SOURCE_ID,
    yahoo::SOURCE_ID,
];

pub const HK_US_CHAIN_NO_YAHOO: &[&str] = &[tdx_mac_ex::SOURCE_ID, eastmoney::SOURCE_ID];

pub const CSI_CHAIN_ORDER: &[&str] = &[tdx_mac_ex::SOURCE_ID, eastmoney::SOURCE_ID];

pub const GLOBAL_CHAIN_ORDER: &[&str] = &[eastmoney::SOURCE_ID];

pub type SourceFuture<'a> =
    Pin<Box<dyn Future<Output = Result<DailyKLinePage, String>> + Send + 'a>>;

pub trait KlineSource: Send + Sync {
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
    ) -> SourceFuture<'a>;
}

pub use KlineSource as DailyKlineSource;

pub struct TdxMacSource {
    pub config: MacClientConfig,
}

impl KlineSource for TdxMacSource {
    fn id(&self) -> &'static str {
        tdx_mac::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        tdx_mac::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            tdx_mac::fetch_kline(instrument, period, limit, before, adjust, &self.config)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct TdxMacExSource {
    pub config: MacExClientConfig,
}

impl KlineSource for TdxMacExSource {
    fn id(&self) -> &'static str {
        tdx_mac_ex::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        tdx_mac_ex::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            tdx_mac_ex::fetch_kline(instrument, period, limit, before, adjust, &self.config)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct EastMoneySource {
    pub client: reqwest::Client,
}

impl KlineSource for EastMoneySource {
    fn id(&self) -> &'static str {
        eastmoney::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        eastmoney::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            eastmoney::fetch_kline(&self.client, instrument, period, limit, before, adjust)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct YahooSource {
    pub client: reqwest::Client,
}

impl KlineSource for YahooSource {
    fn id(&self) -> &'static str {
        yahoo::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        yahoo::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            yahoo::fetch_daily_kline(&self.client, instrument, period, limit, before, adjust)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct SinaKlineSource {
    pub client: reqwest::Client,
}

impl KlineSource for SinaKlineSource {
    fn id(&self) -> &'static str {
        sina_kline::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        sina_kline::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            sina_kline::fetch_kline(&self.client, instrument, period, limit, before, adjust)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct TencentKlineSource {
    pub client: reqwest::Client,
}

impl KlineSource for TencentKlineSource {
    fn id(&self) -> &'static str {
        tencent_kline::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        tencent_kline::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            tencent_kline::fetch_kline(&self.client, instrument, period, limit, before, adjust)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct TdxStdSource {
    pub config: TdxStdConfig,
}

impl KlineSource for TdxStdSource {
    fn id(&self) -> &'static str {
        tdx_std::SOURCE_ID
    }

    fn label(&self) -> &'static str {
        tdx_std::SOURCE_LABEL
    }

    fn fetch<'a>(
        &'a self,
        instrument: &'a Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
    ) -> SourceFuture<'a> {
        Box::pin(async move {
            tdx_std::fetch_kline(instrument, period, limit, before, adjust, &self.config)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

pub struct KlineRouter {
    sources: Vec<Box<dyn KlineSource>>,
}

impl KlineRouter {
    pub fn new(sources: Vec<Box<dyn KlineSource>>) -> Self {
        Self { sources }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn live(
        mac_config: MacClientConfig,
        mac_ex_config: MacExClientConfig,
        tdx_std_config: TdxStdConfig,
        eastmoney_client: reqwest::Client,
        yahoo_client: reqwest::Client,
        sina_client: reqwest::Client,
        tencent_kline_client: reqwest::Client,
    ) -> Self {
        Self::new(vec![
            Box::new(TdxMacSource { config: mac_config }),
            Box::new(TdxMacExSource {
                config: mac_ex_config,
            }),
            Box::new(EastMoneySource {
                client: eastmoney_client,
            }),
            Box::new(YahooSource {
                client: yahoo_client,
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

    fn find_source(&self, id: &str) -> Option<&dyn KlineSource> {
        self.sources
            .iter()
            .find(|src| src.id().eq_ignore_ascii_case(id))
            .map(|src| src.as_ref())
    }

    fn route_chain_for(
        instrument: &Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        paged: bool,
    ) -> Result<&'static [&'static str], String> {
        if instrument.is_global_index() {
            return Ok(GLOBAL_CHAIN_ORDER);
        }
        if instrument.market == "CSI" {
            return Ok(CSI_CHAIN_ORDER);
        }
        if matches!(instrument.market.as_ref(), "HK" | "US") {
            return Ok(
                if yahoo::supports_yahoo_fallback(instrument, period, adjust) {
                    HK_US_CHAIN_WITH_YAHOO
                } else {
                    HK_US_CHAIN_NO_YAHOO
                },
            );
        }
        if instrument.supports_a_share_kline() {
            return Ok(if paged {
                PAGED_CHAIN_ORDER
            } else {
                INITIAL_CHAIN_ORDER
            });
        }
        Err(format!(
            "暂不支持市场「{}」的 K 线查询。",
            instrument.market
        ))
    }

    /// Market-isolated K-line router (`PHASE3-DESIGN.md` §1 & §1.1):
    /// - `SH / SZ / BJ`:
    ///   - Initial: `tdx-mac -> eastmoney -> sina -> tencent -> tdx`
    ///   - Paged:   `tdx-mac -> eastmoney -> tdx`
    /// - `HK / US`:
    ///   - Initial & Paged: `tdx-mac-ex -> eastmoney -> (yahoo iff Day + Adjust::None)`
    ///   - Physically isolated from `tdx-mac`, `sina`, `tencent`, and `tdx`.
    /// - `CSI`:
    ///   - Initial & Paged: `tdx-mac-ex -> eastmoney` (never Yahoo, never MAC main).
    /// - `GLOBAL (100.*)`:
    ///   - Initial & Paged: `eastmoney` directly (skips MAC main, MAC Ex, Sina, Tencent, TDX, Yahoo).
    pub async fn fetch(
        &self,
        instrument: &Instrument,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
        pinned_source: Option<&str>,
    ) -> Result<DailyKLinePage, String> {
        if limit == 0 {
            return Err("请求条数必须大于 0。".to_string());
        }

        let paged = before.is_some();
        let allowed_chain = Self::route_chain_for(instrument, period, adjust, paged)?;
        let cutoff_for = |source_id: &str| {
            let timezone = match source_id {
                tdx_mac_ex::SOURCE_ID => tdx_mac_ex::bar_timezone(instrument, period),
                _ => instrument.timezone,
            };
            before
                .map(|cutoff| cutoff.in_timezone(timezone))
                .transpose()
        };

        if let Some(pin) = pinned_source.map(str::trim).filter(|s| !s.is_empty()) {
            let Some(source) = self.find_source(pin) else {
                return Err(format!("未知的 K 线数据源「{pin}」。"));
            };
            if paged
                && matches!(
                    source.id(),
                    sina_kline::SOURCE_ID | tencent_kline::SOURCE_ID
                )
            {
                return Err(format!(
                    "数据源「{}」不支持向左分页加载更早历史。",
                    source.label()
                ));
            }
            if source.id() == yahoo::SOURCE_ID
                && !yahoo::supports_yahoo_fallback(instrument, period, adjust)
            {
                return Err(
                    "Yahoo Finance 仅支持港股/美股的不复权日 K 线，不可用于当前口径。".to_string(),
                );
            }
            if !allowed_chain.contains(&source.id()) {
                return Err(format!(
                    "数据源「{}」不支持当前市场「{}」（已按市场隔离守卫拦截）。",
                    source.label(),
                    instrument.market
                ));
            }
            return source
                .fetch(instrument, period, adjust, limit, cutoff_for(source.id())?)
                .await;
        }

        let mut errors = Vec::new();
        for &source_id in allowed_chain {
            let Some(source) = self.find_source(source_id) else {
                continue;
            };
            match source
                .fetch(instrument, period, adjust, limit, cutoff_for(source.id())?)
                .await
            {
                Ok(page) => {
                    if paged && page.bars.is_empty() && !page.has_more {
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
            "全部 {} K 线数据源均不可用（{}）。",
            period.label(),
            errors.join("；")
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use chrono::NaiveDate;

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

    impl KlineSource for MockSource {
        fn id(&self) -> &'static str {
            self.id
        }

        fn label(&self) -> &'static str {
            self.label
        }

        fn fetch<'a>(
            &'a self,
            _instrument: &'a Instrument,
            _period: KlinePeriod,
            _adjust: Adjust,
            _limit: usize,
            _before: Option<KlineCutoff>,
        ) -> SourceFuture<'a> {
            self.calls.lock().unwrap().push(self.id);
            let res = self.outcome.clone();
            Box::pin(async move { res })
        }
    }

    #[tokio::test]
    async fn translates_us_minute_cutoffs_for_primary_and_fallback_sources() {
        struct CursorProbe {
            id: &'static str,
            received: Arc<Mutex<Vec<(&'static str, String)>>>,
        }

        impl KlineSource for CursorProbe {
            fn id(&self) -> &'static str {
                self.id
            }

            fn label(&self) -> &'static str {
                self.id
            }

            fn fetch<'a>(
                &'a self,
                _instrument: &'a Instrument,
                _period: KlinePeriod,
                _adjust: Adjust,
                _limit: usize,
                before: Option<KlineCutoff>,
            ) -> SourceFuture<'a> {
                Box::pin(async move {
                    self.received
                        .lock()
                        .unwrap()
                        .push((self.id, before.unwrap().eastmoney_end_param()));
                    Err("test source error".into())
                })
            }
        }

        let received = Arc::new(Mutex::new(Vec::new()));
        let router = KlineRouter::new(vec![
            Box::new(CursorProbe {
                id: tdx_mac_ex::SOURCE_ID,
                received: Arc::clone(&received),
            }),
            Box::new(CursorProbe {
                id: eastmoney::SOURCE_ID,
                received: Arc::clone(&received),
            }),
        ]);
        let us = Instrument::lookup("AAPL.US").unwrap();
        let period = KlinePeriod::Min5;
        for (cursor, zone, ex_before, em_before) in [
            (
                "20261128002900",
                "Asia/Shanghai",
                "20261128002900",
                "20261127112900",
            ),
            (
                "20260715132900",
                "America/New_York",
                "20260716012900",
                "20260715132900",
            ),
        ] {
            let cutoff = KlineCutoff::parse(cursor, period)
                .unwrap()
                .with_timezone(zone)
                .unwrap();
            let _ = router
                .fetch(&us, period, Adjust::None, 5, Some(cutoff), None)
                .await
                .unwrap_err();
            assert_eq!(
                std::mem::take(&mut *received.lock().unwrap()),
                [
                    (tdx_mac_ex::SOURCE_ID, ex_before.into()),
                    (eastmoney::SOURCE_ID, em_before.into())
                ]
            );
            // A source explicitly pinned by the user receives the same translated cutoff.
            let _ = router
                .fetch(
                    &us,
                    period,
                    Adjust::None,
                    5,
                    Some(cutoff),
                    Some(eastmoney::SOURCE_ID),
                )
                .await
                .unwrap_err();
            assert_eq!(
                std::mem::take(&mut *received.lock().unwrap()),
                [(eastmoney::SOURCE_ID, em_before.into())]
            );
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
            instrument_key: "SZ:stock:002241".into(),
            name: "歌尔股份".into(),
            source: source.into(),
            source_label: label.into(),
            host: None,
            period: DAILY_PERIOD_CODE.into(),
            bar_time_format: "date".into(),
            volume_unit: "股".into(),
            price_decimals: 2,
            timezone: "Asia/Shanghai".into(),
            synthetic: false,
            requested_adjust: requested,
            actual_adjust: actual,
            latest_trading_date: bars.last().map(|b| b.trading_date.clone()),
            oldest_trading_date: bars.first().map(|b| b.trading_date.clone()),
            next_before_date: None,
            next_before_cursor: None,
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
            .fetch(&SAMPLE, KlinePeriod::Day, Adjust::Hfq, 800, None, None)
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
        let cutoff = KlineCutoff::Date(NaiveDate::from_ymd_opt(2023, 8, 7).unwrap());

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
            .fetch(
                &SAMPLE,
                KlinePeriod::Day,
                Adjust::Qfq,
                400,
                Some(cutoff),
                None,
            )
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
            .fetch(
                &SAMPLE,
                KlinePeriod::Day,
                Adjust::Qfq,
                400,
                Some(cutoff),
                None,
            )
            .await
            .unwrap();
        assert!(exhausted.bars.is_empty());
        assert!(!exhausted.has_more);
        assert_eq!(*exhaust_calls.lock().unwrap(), vec!["tdx-mac"]);
    }

    #[tokio::test]
    async fn isolates_hk_us_csi_global_markets_and_enforces_yahoo_three_condition_guard() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let make_router = |calls: Arc<Mutex<Vec<&'static str>>>, em_ok: bool, yahoo_ok: bool| {
            KlineRouter::new(vec![
                Box::new(MockSource {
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
                }),
                Box::new(MockSource {
                    id: "tdx-mac-ex",
                    label: "通达信扩展行情",
                    calls: Arc::clone(&calls),
                    outcome: Err("模拟扩展行情失败".into()),
                }),
                Box::new(MockSource {
                    id: "eastmoney",
                    label: "东方财富",
                    calls: Arc::clone(&calls),
                    outcome: if em_ok {
                        Ok(sample_page(
                            "eastmoney",
                            "东方财富",
                            Adjust::None,
                            Adjust::None,
                            vec![one_bar("2026-11-26")],
                            true,
                        ))
                    } else {
                        Err("WAF".into())
                    },
                }),
                Box::new(MockSource {
                    id: "yahoo",
                    label: "Yahoo Finance",
                    calls: Arc::clone(&calls),
                    outcome: if yahoo_ok {
                        Ok(sample_page(
                            "yahoo",
                            "Yahoo Finance",
                            Adjust::None,
                            Adjust::None,
                            vec![one_bar("2026-11-26")],
                            true,
                        ))
                    } else {
                        Err("HTTP 429".into())
                    },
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
                        Adjust::None,
                        Adjust::None,
                        vec![one_bar("2026-11-26")],
                        false,
                    )),
                }),
            ])
        };

        let hk = Instrument::lookup("02202.HK").unwrap();
        let us = Instrument::lookup("AAPL.US").unwrap();
        let csi = Instrument::lookup("930599.CSI").unwrap();
        let global = Instrument::lookup("100.DJIA").unwrap();

        // 1. HK daily unadjusted: tdx-mac-ex -> eastmoney -> yahoo (NEVER tdx-mac/sina/tencent/tdx)
        let router = make_router(Arc::clone(&calls), false, true);
        let hk_page = router
            .fetch(&hk, KlinePeriod::Day, Adjust::None, 100, None, None)
            .await
            .unwrap();
        assert_eq!(hk_page.source, "yahoo");
        assert_eq!(
            *calls.lock().unwrap(),
            vec!["tdx-mac-ex", "eastmoney", "yahoo"]
        );

        // 2. US daily QFQ: tdx-mac-ex -> eastmoney ONLY (Yahoo strictly skipped when adjust != None!)
        let day_cutoff = KlineCutoff::parse("2026-11-26", KlinePeriod::Day).unwrap();
        for before in [None, Some(day_cutoff)] {
            calls.lock().unwrap().clear();
            let us_qfq_err = router
                .fetch(&us, KlinePeriod::Day, Adjust::Qfq, 100, before, None)
                .await
                .unwrap_err();
            assert!(us_qfq_err.contains("不可用"));
            assert_eq!(*calls.lock().unwrap(), vec!["tdx-mac-ex", "eastmoney"]);
        }

        // 3. US 5m unadjusted: tdx-mac-ex -> eastmoney ONLY (Yahoo strictly skipped on non-daily!)
        calls.lock().unwrap().clear();
        let _ = router
            .fetch(&us, KlinePeriod::Min5, Adjust::None, 100, None, None)
            .await;
        assert_eq!(*calls.lock().unwrap(), vec!["tdx-mac-ex", "eastmoney"]);

        // 4. CSI daily unadjusted: tdx-mac-ex -> eastmoney ONLY (NEVER Yahoo!)
        calls.lock().unwrap().clear();
        let _ = router
            .fetch(&csi, KlinePeriod::Day, Adjust::None, 100, None, None)
            .await;
        assert_eq!(*calls.lock().unwrap(), vec!["tdx-mac-ex", "eastmoney"]);

        // 5. GLOBAL 100.DJIA: directly eastmoney ONLY (NEVER MAC main, MAC Ex, Yahoo, Sina, Tencent, TDX!)
        calls.lock().unwrap().clear();
        let router_em_ok = make_router(Arc::clone(&calls), true, true);
        let global_page = router_em_ok
            .fetch(&global, KlinePeriod::Day, Adjust::None, 100, None, None)
            .await
            .unwrap();
        assert_eq!(global_page.source, "eastmoney");
        assert_eq!(*calls.lock().unwrap(), vec!["eastmoney"]);

        // 6. Pinned source guards: pinning tdx-mac for 02202.HK or 100.DJIA, or pinning yahoo for QFQ, MUST fail!
        calls.lock().unwrap().clear();
        assert!(
            router_em_ok
                .fetch(
                    &hk,
                    KlinePeriod::Day,
                    Adjust::None,
                    100,
                    None,
                    Some("tdx-mac")
                )
                .await
                .is_err()
        );
        assert!(
            router_em_ok
                .fetch(
                    &global,
                    KlinePeriod::Day,
                    Adjust::None,
                    100,
                    None,
                    Some("tdx-mac")
                )
                .await
                .is_err()
        );
        assert!(
            router_em_ok
                .fetch(&us, KlinePeriod::Day, Adjust::Qfq, 100, None, Some("yahoo"))
                .await
                .is_err()
        );
        assert!(
            calls.lock().unwrap().is_empty(),
            "blocked pinned requests must never invoke any source"
        );
    }
}
