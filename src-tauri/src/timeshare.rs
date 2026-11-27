use std::collections::{BTreeMap, HashSet};

use chrono::{Datelike, Duration as ChronoDuration, NaiveDate, Weekday};
use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::{
    alerts, eastmoney,
    instrument::Instrument,
    kline::detect_price_decimals,
    tdx_mac::{self, MacClientConfig, Market, round_ties_even},
    tdx_mac_ex::{self, MacExClientConfig},
    tdx_std::{self, TdxStdConfig},
    tencent, yahoo,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimesharePoint {
    pub date: String,
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub volume: u64,
    pub amount: f64,
    pub change: Option<f64>,
    pub change_percent: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeshareDay {
    pub date: String,
    pub pre_close: f64,
    pub points: Vec<TimesharePoint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeshareSummary {
    pub pre_close: f64,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: Option<f64>,
    pub total_volume: u64,
    pub total_amount: f64,
    pub avg_price: Option<f64>,
    pub change: Option<f64>,
    pub change_percent: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeshareBundle {
    pub code: String,
    pub instrument_key: String,
    pub name: String,
    pub market: String,
    pub kind: String,
    pub mode: String,
    pub requested_date: Option<String>,
    pub requested_days: u8,
    pub trade_dates: Vec<String>,
    pub is_multi_day: bool,
    pub source: String,
    pub source_label: String,
    pub host: Option<String>,
    pub timezone: String,
    pub currency: String,
    pub volume_unit: String,
    pub price_decimals: u8,
    pub session_slots: u16,
    pub lunch_break_label: Option<String>,
    pub pre_close: f64,
    pub summary: TimeshareSummary,
    pub days: Vec<TimeshareDay>,
    pub points: Vec<TimesharePoint>,
}

#[derive(Clone)]
pub struct TimeshareRouter {
    pub tdx_std: TdxStdConfig,
    pub tdx_mac: MacClientConfig,
    pub tdx_mac_ex: MacExClientConfig,
    pub eastmoney_client: Client,
    pub tencent_client: Client,
    pub yahoo_client: Client,
}

impl TimeshareRouter {
    pub fn live(
        tdx_std: TdxStdConfig,
        tdx_mac: MacClientConfig,
        tdx_mac_ex: MacExClientConfig,
        eastmoney_client: Client,
        tencent_client: Client,
        yahoo_client: Client,
    ) -> Self {
        Self {
            tdx_std,
            tdx_mac,
            tdx_mac_ex,
            eastmoney_client,
            tencent_client,
            yahoo_client,
        }
    }

    pub async fn fetch(
        &self,
        instrument: &Instrument,
        trade_date: Option<NaiveDate>,
        days: u8,
        pre_close_hint: Option<f64>,
        holidays: Option<&HashSet<NaiveDate>>,
    ) -> Result<TimeshareBundle, String> {
        let clamped_days = days.clamp(1, 5);
        match instrument.market.as_ref() {
            "SH" | "SZ" | "BJ" => {
                self.fetch_cn(
                    instrument,
                    trade_date,
                    clamped_days,
                    pre_close_hint,
                    holidays,
                )
                .await
            }
            "HK" | "US" => {
                self.fetch_hk_us(
                    instrument,
                    trade_date,
                    clamped_days,
                    pre_close_hint,
                    holidays,
                )
                .await
            }
            "CSI" => {
                self.fetch_csi(
                    instrument,
                    trade_date,
                    clamped_days,
                    pre_close_hint,
                    holidays,
                )
                .await
            }
            "GLOBAL" => {
                self.fetch_global(instrument, trade_date, clamped_days)
                    .await
            }
            other => Err(format!("暂不支持市场「{other}」的分时走势。")),
        }
    }

    async fn fetch_cn(
        &self,
        instrument: &Instrument,
        trade_date: Option<NaiveDate>,
        days: u8,
        pre_close_hint: Option<f64>,
        holidays: Option<&HashSet<NaiveDate>>,
    ) -> Result<TimeshareBundle, String> {
        let market = Market::from_code(instrument.market.as_ref()).map_err(|e| e.to_string())?;
        let sym = instrument.symbol.as_ref();
        let today_cn = market_today_date(instrument);
        let mut errors: Vec<String> = Vec::new();

        // Multi-day (3d / 5d): prefer single-RTT TDX MAC `MACTickCharts` (0x123e), skipping non-trading days natively.
        if days > 1 {
            match tdx_mac::fetch_tick_charts(
                market,
                sym,
                trade_date,
                u16::from(days),
                &self.tdx_mac,
            )
            .await
            {
                Ok((reply, host)) => {
                    let raw_days: Vec<RawDayInput> = reply
                        .days
                        .into_iter()
                        .map(|d| RawDayInput {
                            date: d.date,
                            pre_close: d.pre_close,
                            points: d
                                .points
                                .into_iter()
                                .map(|p| RawPointInput {
                                    time: p.time,
                                    price: p.price,
                                    avg: p.avg,
                                    volume: p.volume,
                                    amount: 0.0,
                                })
                                .collect(),
                        })
                        .collect();
                    return Ok(build_timeshare_bundle(
                        instrument,
                        trade_date,
                        days,
                        tdx_mac::SOURCE_ID,
                        tdx_mac::SOURCE_LABEL,
                        Some(host),
                        "Asia/Shanghai",
                        raw_days,
                        Some(reply.name),
                    ));
                }
                Err(err) => errors.push(format!("通达信 MAC 多日分时：{err}")),
            }

            // Fallback: walk backwards across trading dates using TDX standard `GetHistoryMinuteTimeData`.
            let anchor = trade_date.unwrap_or(today_cn);
            let candidates = enumerate_candidate_trading_dates(anchor, 15, holidays);
            let mut collected: Vec<RawDayInput> = Vec::new();
            let mut used_host: Option<String> = None;
            for cand in candidates {
                if collected.len() >= usize::from(days) {
                    break;
                }
                let res = if cand == today_cn && trade_date.is_none() {
                    tdx_std::fetch_minute_time_data(market, sym, &self.tdx_std).await
                } else {
                    tdx_std::fetch_history_minute_time_data(market, sym, cand, &self.tdx_std).await
                };
                if let Ok((pts, host)) = res {
                    used_host = Some(host);
                    let pc = if cand == today_cn {
                        pre_close_hint.unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    collected.push(RawDayInput {
                        date: cand.format("%Y-%m-%d").to_string(),
                        pre_close: pc,
                        points: pts
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    });
                }
            }
            if !collected.is_empty() {
                collected.reverse();
                // Backfill each day's pre_close from prior day's close when missing.
                fill_missing_pre_closes(&mut collected);
                return Ok(build_timeshare_bundle(
                    instrument,
                    trade_date,
                    days,
                    tdx_std::SOURCE_ID,
                    tdx_std::SOURCE_LABEL,
                    used_host,
                    "Asia/Shanghai",
                    collected,
                    None,
                ));
            }

            // Final multi-day fallback: EastMoney trends2
            if let Ok((reply, host)) =
                eastmoney::fetch_trends2(&self.eastmoney_client, instrument, days).await
            {
                let grouped = group_trends2_by_day(reply.points, reply.pre_close, days);
                return Ok(build_timeshare_bundle(
                    instrument,
                    trade_date,
                    days,
                    eastmoney::SOURCE_ID,
                    eastmoney::SOURCE_LABEL,
                    Some(host),
                    "Asia/Shanghai",
                    grouped,
                    Some(reply.name),
                ));
            }
            return Err(format!(
                "获取 {} 多日分时失败（{}）。",
                instrument.ts_code(),
                errors.join("；")
            ));
        }

        // Single historical date (`trade_date = Some(d)`): TDX standard `0x0feb` primary -> MAC `0x123e` fallback.
        if let Some(target_date) = trade_date {
            match tdx_std::fetch_history_minute_time_data(market, sym, target_date, &self.tdx_std)
                .await
            {
                Ok((pts, host)) => {
                    let mut pre_close = pre_close_hint.unwrap_or(0.0);
                    if pre_close <= 0.0 {
                        // Try lightweight pre_close lookup from TDX MAC tick charts for that date
                        if let Ok((mac_rep, _)) = tdx_mac::fetch_tick_charts(
                            market,
                            sym,
                            Some(target_date),
                            1,
                            &self.tdx_mac,
                        )
                        .await
                            && mac_rep.pre_close > 0.0
                        {
                            pre_close = mac_rep.pre_close;
                        }
                    }
                    let day = RawDayInput {
                        date: target_date.format("%Y-%m-%d").to_string(),
                        pre_close,
                        points: pts
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    };
                    return Ok(build_timeshare_bundle(
                        instrument,
                        Some(target_date),
                        1,
                        tdx_std::SOURCE_ID,
                        tdx_std::SOURCE_LABEL,
                        Some(host),
                        "Asia/Shanghai",
                        vec![day],
                        None,
                    ));
                }
                Err(err) => errors.push(format!("通达信历史分时：{err}")),
            }

            match tdx_mac::fetch_tick_charts(market, sym, Some(target_date), 1, &self.tdx_mac).await
            {
                Ok((reply, host)) => {
                    let raw_days: Vec<RawDayInput> = reply
                        .days
                        .into_iter()
                        .map(|d| RawDayInput {
                            date: d.date,
                            pre_close: d.pre_close,
                            points: d
                                .points
                                .into_iter()
                                .map(|p| RawPointInput {
                                    time: p.time,
                                    price: p.price,
                                    avg: p.avg,
                                    volume: p.volume,
                                    amount: 0.0,
                                })
                                .collect(),
                        })
                        .collect();
                    return Ok(build_timeshare_bundle(
                        instrument,
                        Some(target_date),
                        1,
                        tdx_mac::SOURCE_ID,
                        tdx_mac::SOURCE_LABEL,
                        Some(host),
                        "Asia/Shanghai",
                        raw_days,
                        Some(reply.name),
                    ));
                }
                Err(err) => errors.push(format!("通达信 MAC 历史分时：{err}")),
            }

            return Err(format!(
                "{} 在 {} 无历史分时数据（{}）。",
                instrument.ts_code(),
                target_date.format("%Y-%m-%d"),
                errors.join("；")
            ));
        }

        // Single today (`trade_date = None, days = 1`):
        // TDX standard `GetMinuteTimeData` (0x0537) primary -> MAC `MACTickCharts` -> Tencent `minute/query` -> EastMoney `trends2`.
        match tdx_std::fetch_minute_time_data(market, sym, &self.tdx_std).await {
            Ok((pts, host)) => {
                let mut effective_date = today_cn.format("%Y-%m-%d").to_string();
                let mut pre_close = pre_close_hint.unwrap_or(0.0);
                if pre_close <= 0.0
                    && let Ok(quote) = tencent::fetch_any(&self.tencent_client, instrument).await
                {
                    if let Some(pc) = quote.previous_close.filter(|v| *v > 0.0) {
                        pre_close = pc;
                    }
                    if let Some(td) = quote.trading_date.filter(|d| !d.is_empty()) {
                        effective_date = td;
                    }
                }
                let day = RawDayInput {
                    date: effective_date,
                    pre_close,
                    points: pts
                        .into_iter()
                        .map(|p| RawPointInput {
                            time: p.time,
                            price: p.price,
                            avg: p.avg,
                            volume: p.volume,
                            amount: 0.0,
                        })
                        .collect(),
                };
                return Ok(build_timeshare_bundle(
                    instrument,
                    None,
                    1,
                    tdx_std::SOURCE_ID,
                    tdx_std::SOURCE_LABEL,
                    Some(host),
                    "Asia/Shanghai",
                    vec![day],
                    None,
                ));
            }
            Err(err) => errors.push(format!("通达信标准分时：{err}")),
        }

        match tdx_mac::fetch_tick_charts(market, sym, None, 1, &self.tdx_mac).await {
            Ok((reply, host)) => {
                let raw_days: Vec<RawDayInput> = reply
                    .days
                    .into_iter()
                    .map(|d| RawDayInput {
                        date: d.date,
                        pre_close: d.pre_close,
                        points: d
                            .points
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    })
                    .collect();
                return Ok(build_timeshare_bundle(
                    instrument,
                    None,
                    1,
                    tdx_mac::SOURCE_ID,
                    tdx_mac::SOURCE_LABEL,
                    Some(host),
                    "Asia/Shanghai",
                    raw_days,
                    Some(reply.name),
                ));
            }
            Err(err) => errors.push(format!("通达信 MAC 分时：{err}")),
        }

        match tencent::fetch_minute_timeshare(&self.tencent_client, instrument).await {
            Ok(reply) => {
                let day = RawDayInput {
                    date: if reply.date.is_empty() {
                        today_cn.format("%Y-%m-%d").to_string()
                    } else {
                        reply.date
                    },
                    pre_close: reply.pre_close,
                    points: reply
                        .points
                        .into_iter()
                        .map(|p| RawPointInput {
                            time: p.time,
                            price: p.price,
                            avg: p.avg,
                            volume: p.volume,
                            amount: p.amount,
                        })
                        .collect(),
                };
                return Ok(build_timeshare_bundle(
                    instrument,
                    None,
                    1,
                    "tencent-minute",
                    "腾讯分时",
                    Some("web.ifzq.gtimg.cn".to_string()),
                    "Asia/Shanghai",
                    vec![day],
                    Some(reply.name),
                ));
            }
            Err(err) => errors.push(format!("腾讯分时：{err}")),
        }

        match eastmoney::fetch_trends2(&self.eastmoney_client, instrument, 1).await {
            Ok((reply, host)) => {
                let grouped = group_trends2_by_day(reply.points, reply.pre_close, 1);
                Ok(build_timeshare_bundle(
                    instrument,
                    None,
                    1,
                    eastmoney::SOURCE_ID,
                    eastmoney::SOURCE_LABEL,
                    Some(host),
                    "Asia/Shanghai",
                    grouped,
                    Some(reply.name),
                ))
            }
            Err(err) => {
                errors.push(format!("东方财富分时：{err}"));
                Err(format!(
                    "获取 {} 当日分时失败（{}）。",
                    instrument.ts_code(),
                    errors.join("；")
                ))
            }
        }
    }

    async fn fetch_hk_us(
        &self,
        instrument: &Instrument,
        trade_date: Option<NaiveDate>,
        days: u8,
        pre_close_hint: Option<f64>,
        holidays: Option<&HashSet<NaiveDate>>,
    ) -> Result<TimeshareBundle, String> {
        // Physical isolation guard: HK/US NEVER enter TDX MAC main (`0x123e`) or TDX standard (`0x0537`).
        let ex_tz = if instrument.market == "US" {
            "Asia/Shanghai"
        } else {
            instrument.timezone
        };
        let market_today = market_today_date(instrument);
        let mut errors: Vec<String> = Vec::new();

        if days > 1 {
            let anchor = trade_date.unwrap_or(market_today);
            let candidates = enumerate_candidate_trading_dates(anchor, 15, holidays);
            let mut collected: Vec<RawDayInput> = Vec::new();
            let mut used_host: Option<String> = None;

            for cand in candidates {
                if collected.len() >= usize::from(days) {
                    break;
                }
                if cand == market_today
                    && trade_date.is_none()
                    && let Ok((rep, host)) =
                        tdx_mac_ex::fetch_tick_chart(instrument, &self.tdx_mac_ex).await
                {
                    used_host = Some(host);
                    collected.push(RawDayInput {
                        date: cand.format("%Y-%m-%d").to_string(),
                        pre_close: pre_close_hint.unwrap_or(0.0),
                        points: rep
                            .points
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    });
                    continue;
                }
                if let Ok((rep, host)) =
                    tdx_mac_ex::fetch_history_tick_chart(instrument, cand, &self.tdx_mac_ex).await
                {
                    used_host = Some(host);
                    let date_str = if rep.date.is_empty() {
                        cand.format("%Y-%m-%d").to_string()
                    } else {
                        rep.date
                    };
                    collected.push(RawDayInput {
                        date: date_str,
                        pre_close: rep.pre_close,
                        points: rep
                            .points
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    });
                }
            }

            if !collected.is_empty() {
                collected.reverse();
                fill_missing_pre_closes(&mut collected);
                return Ok(build_timeshare_bundle(
                    instrument,
                    trade_date,
                    days,
                    tdx_mac_ex::SOURCE_ID,
                    tdx_mac_ex::SOURCE_LABEL,
                    used_host,
                    ex_tz,
                    collected,
                    None,
                ));
            }
            errors.push("通达信扩展行情多日分时无返回".to_string());

            if let Ok((reply, host)) =
                eastmoney::fetch_trends2(&self.eastmoney_client, instrument, days).await
            {
                let grouped = group_trends2_by_day(reply.points, reply.pre_close, days);
                return Ok(build_timeshare_bundle(
                    instrument,
                    trade_date,
                    days,
                    eastmoney::SOURCE_ID,
                    eastmoney::SOURCE_LABEL,
                    Some(host),
                    instrument.timezone,
                    grouped,
                    Some(reply.name),
                ));
            }
            return Err(format!(
                "获取 {} 多日分时失败（{}）。",
                instrument.ts_code(),
                errors.join("；")
            ));
        }

        // Single historical date
        if let Some(target_date) = trade_date {
            match tdx_mac_ex::fetch_history_tick_chart(instrument, target_date, &self.tdx_mac_ex)
                .await
            {
                Ok((rep, host)) => {
                    let day = RawDayInput {
                        date: if rep.date.is_empty() {
                            target_date.format("%Y-%m-%d").to_string()
                        } else {
                            rep.date
                        },
                        pre_close: rep.pre_close,
                        points: rep
                            .points
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    };
                    return Ok(build_timeshare_bundle(
                        instrument,
                        Some(target_date),
                        1,
                        tdx_mac_ex::SOURCE_ID,
                        tdx_mac_ex::SOURCE_LABEL,
                        Some(host),
                        ex_tz,
                        vec![day],
                        None,
                    ));
                }
                Err(err) => {
                    return Err(format!(
                        "{} 在 {} 无历史分时数据（通达信扩展行情：{err}）。",
                        instrument.ts_code(),
                        target_date.format("%Y-%m-%d")
                    ));
                }
            }
        }

        // Single today: TDX MAC Ex `0x248b` -> Tencent minute/UsMinute -> EastMoney trends2
        match tdx_mac_ex::fetch_tick_chart(instrument, &self.tdx_mac_ex).await {
            Ok((rep, host)) => {
                let mut pre_close = pre_close_hint.unwrap_or(0.0);
                let mut effective_date = market_today.format("%Y-%m-%d").to_string();
                if pre_close <= 0.0
                    && let Ok(quote) = tencent::fetch_any(&self.tencent_client, instrument).await
                {
                    if let Some(pc) = quote.previous_close.filter(|v| *v > 0.0) {
                        pre_close = pc;
                    }
                    if let Some(td) = quote.trading_date.filter(|d| !d.is_empty()) {
                        effective_date = td;
                    }
                }
                let day = RawDayInput {
                    date: effective_date,
                    pre_close,
                    points: rep
                        .points
                        .into_iter()
                        .map(|p| RawPointInput {
                            time: p.time,
                            price: p.price,
                            avg: p.avg,
                            volume: p.volume,
                            amount: 0.0,
                        })
                        .collect(),
                };
                return Ok(build_timeshare_bundle(
                    instrument,
                    None,
                    1,
                    tdx_mac_ex::SOURCE_ID,
                    tdx_mac_ex::SOURCE_LABEL,
                    Some(host),
                    ex_tz,
                    vec![day],
                    None,
                ));
            }
            Err(err) => errors.push(format!("通达信扩展行情：{err}")),
        }

        match tencent::fetch_minute_timeshare(&self.tencent_client, instrument).await {
            Ok(reply) => {
                let day = RawDayInput {
                    date: if reply.date.is_empty() {
                        market_today.format("%Y-%m-%d").to_string()
                    } else {
                        reply.date
                    },
                    pre_close: reply.pre_close,
                    points: reply
                        .points
                        .into_iter()
                        .map(|p| RawPointInput {
                            time: p.time,
                            price: p.price,
                            avg: p.avg,
                            volume: p.volume,
                            amount: p.amount,
                        })
                        .collect(),
                };
                return Ok(build_timeshare_bundle(
                    instrument,
                    None,
                    1,
                    "tencent-minute",
                    "腾讯分时",
                    Some("web.ifzq.gtimg.cn".to_string()),
                    instrument.timezone,
                    vec![day],
                    Some(reply.name),
                ));
            }
            Err(err) => errors.push(format!("腾讯分时：{err}")),
        }

        match eastmoney::fetch_trends2(&self.eastmoney_client, instrument, 1).await {
            Ok((reply, host)) => {
                let grouped = group_trends2_by_day(reply.points, reply.pre_close, 1);
                Ok(build_timeshare_bundle(
                    instrument,
                    None,
                    1,
                    eastmoney::SOURCE_ID,
                    eastmoney::SOURCE_LABEL,
                    Some(host),
                    instrument.timezone,
                    grouped,
                    Some(reply.name),
                ))
            }
            Err(err) => {
                errors.push(format!("东方财富分时：{err}"));
                Err(format!(
                    "获取 {} 当日分时失败（{}）。",
                    instrument.ts_code(),
                    errors.join("；")
                ))
            }
        }
    }

    async fn fetch_csi(
        &self,
        instrument: &Instrument,
        trade_date: Option<NaiveDate>,
        days: u8,
        pre_close_hint: Option<f64>,
        holidays: Option<&HashSet<NaiveDate>>,
    ) -> Result<TimeshareBundle, String> {
        let today_cn = market_today_date(instrument);
        let mut errors: Vec<String> = Vec::new();

        if days > 1 {
            let anchor = trade_date.unwrap_or(today_cn);
            let candidates = enumerate_candidate_trading_dates(anchor, 15, holidays);
            let mut collected: Vec<RawDayInput> = Vec::new();
            let mut used_host: Option<String> = None;

            for cand in candidates {
                if collected.len() >= usize::from(days) {
                    break;
                }
                if cand == today_cn
                    && trade_date.is_none()
                    && let Ok((rep, host)) =
                        tdx_mac_ex::fetch_tick_chart(instrument, &self.tdx_mac_ex).await
                {
                    used_host = Some(host);
                    collected.push(RawDayInput {
                        date: cand.format("%Y-%m-%d").to_string(),
                        pre_close: pre_close_hint.unwrap_or(0.0),
                        points: rep
                            .points
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    });
                    continue;
                }
                if let Ok((rep, host)) =
                    tdx_mac_ex::fetch_history_tick_chart(instrument, cand, &self.tdx_mac_ex).await
                {
                    used_host = Some(host);
                    collected.push(RawDayInput {
                        date: if rep.date.is_empty() {
                            cand.format("%Y-%m-%d").to_string()
                        } else {
                            rep.date
                        },
                        pre_close: rep.pre_close,
                        points: rep
                            .points
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    });
                }
            }
            if !collected.is_empty() {
                collected.reverse();
                fill_missing_pre_closes(&mut collected);
                return Ok(build_timeshare_bundle(
                    instrument,
                    trade_date,
                    days,
                    tdx_mac_ex::SOURCE_ID,
                    tdx_mac_ex::SOURCE_LABEL,
                    used_host,
                    "Asia/Shanghai",
                    collected,
                    None,
                ));
            }
            errors.push("通达信扩展行情无多日数据".to_string());
        } else if let Some(target_date) = trade_date {
            match tdx_mac_ex::fetch_history_tick_chart(instrument, target_date, &self.tdx_mac_ex)
                .await
            {
                Ok((rep, host)) => {
                    let day = RawDayInput {
                        date: if rep.date.is_empty() {
                            target_date.format("%Y-%m-%d").to_string()
                        } else {
                            rep.date
                        },
                        pre_close: rep.pre_close,
                        points: rep
                            .points
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    };
                    return Ok(build_timeshare_bundle(
                        instrument,
                        Some(target_date),
                        1,
                        tdx_mac_ex::SOURCE_ID,
                        tdx_mac_ex::SOURCE_LABEL,
                        Some(host),
                        "Asia/Shanghai",
                        vec![day],
                        None,
                    ));
                }
                Err(err) => {
                    return Err(format!(
                        "{} 在 {} 无历史分时数据（通达信扩展行情：{err}）。",
                        instrument.ts_code(),
                        target_date.format("%Y-%m-%d")
                    ));
                }
            }
        } else {
            match tdx_mac_ex::fetch_tick_chart(instrument, &self.tdx_mac_ex).await {
                Ok((rep, host)) => {
                    let mut pre_close = pre_close_hint.unwrap_or(0.0);
                    if pre_close <= 0.0
                        && let Ok(quote) =
                            tencent::fetch_any(&self.tencent_client, instrument).await
                    {
                        pre_close = quote.previous_close.unwrap_or(0.0);
                    }
                    let day = RawDayInput {
                        date: today_cn.format("%Y-%m-%d").to_string(),
                        pre_close,
                        points: rep
                            .points
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: 0.0,
                            })
                            .collect(),
                    };
                    return Ok(build_timeshare_bundle(
                        instrument,
                        None,
                        1,
                        tdx_mac_ex::SOURCE_ID,
                        tdx_mac_ex::SOURCE_LABEL,
                        Some(host),
                        "Asia/Shanghai",
                        vec![day],
                        None,
                    ));
                }
                Err(err) => errors.push(format!("通达信扩展行情：{err}")),
            }
        }

        // Fallback: EastMoney trends2 (`90.*`)
        match eastmoney::fetch_trends2(&self.eastmoney_client, instrument, days).await {
            Ok((reply, host)) => {
                let grouped = group_trends2_by_day(reply.points, reply.pre_close, days);
                Ok(build_timeshare_bundle(
                    instrument,
                    trade_date,
                    days,
                    eastmoney::SOURCE_ID,
                    eastmoney::SOURCE_LABEL,
                    Some(host),
                    "Asia/Shanghai",
                    grouped,
                    Some(reply.name),
                ))
            }
            Err(err) => {
                errors.push(format!("东方财富分时：{err}"));
                Err(format!(
                    "获取中证指数 {} 分时失败（{}）。",
                    instrument.ts_code(),
                    errors.join("；")
                ))
            }
        }
    }

    async fn fetch_global(
        &self,
        instrument: &Instrument,
        trade_date: Option<NaiveDate>,
        days: u8,
    ) -> Result<TimeshareBundle, String> {
        let mut errors: Vec<String> = Vec::new();

        // 1. Primary: EastMoney `trends2` with sticky `push2his -> push2delay` host failover.
        let req_days = if trade_date.is_some() { 5 } else { days };
        match eastmoney::fetch_trends2(&self.eastmoney_client, instrument, req_days).await {
            Ok((reply, host)) => {
                let mut grouped = group_trends2_by_day(reply.points, reply.pre_close, req_days);
                if let Some(target_date) = trade_date {
                    let target_str = target_date.format("%Y-%m-%d").to_string();
                    grouped.retain(|d| d.date == target_str);
                }
                if !grouped.is_empty() {
                    return Ok(build_timeshare_bundle(
                        instrument,
                        trade_date,
                        days,
                        eastmoney::SOURCE_ID,
                        eastmoney::SOURCE_LABEL,
                        Some(host),
                        instrument.timezone,
                        grouped,
                        Some(reply.name),
                    ));
                }
            }
            Err(err) => errors.push(format!("东方财富分时：{err}")),
        }

        // 2. Fallback 1 (single-day today): Tencent minute / UsMinute (`hkHSI`, `us.NDX`, etc.)
        if days == 1 && trade_date.is_none() {
            match tencent::fetch_minute_timeshare(&self.tencent_client, instrument).await {
                Ok(reply) => {
                    let day = RawDayInput {
                        date: if reply.date.is_empty() {
                            market_today_date(instrument).format("%Y-%m-%d").to_string()
                        } else {
                            reply.date
                        },
                        pre_close: reply.pre_close,
                        points: reply
                            .points
                            .into_iter()
                            .map(|p| RawPointInput {
                                time: p.time,
                                price: p.price,
                                avg: p.avg,
                                volume: p.volume,
                                amount: p.amount,
                            })
                            .collect(),
                    };
                    return Ok(build_timeshare_bundle(
                        instrument,
                        None,
                        1,
                        "tencent-minute",
                        "腾讯分时",
                        Some("web.ifzq.gtimg.cn".to_string()),
                        instrument.timezone,
                        vec![day],
                        Some(reply.name),
                    ));
                }
                Err(err) => errors.push(format!("腾讯分时：{err}")),
            }
        }

        // 3. Fallback 2: Yahoo Finance 1m (`1d` / `5d`) for global indices when EastMoney WAF blocks.
        match yahoo::fetch_global_index_timeshare(&self.yahoo_client, instrument, req_days).await {
            Ok(reply) => {
                let mut grouped = group_yahoo_by_day(reply.points, reply.pre_close, req_days);
                if let Some(target_date) = trade_date {
                    let target_str = target_date.format("%Y-%m-%d").to_string();
                    grouped.retain(|d| d.date == target_str);
                } else if grouped.len() > usize::from(days) {
                    let start = grouped.len() - usize::from(days);
                    grouped = grouped.split_off(start);
                }
                if !grouped.is_empty() {
                    return Ok(build_timeshare_bundle(
                        instrument,
                        trade_date,
                        days,
                        yahoo::SOURCE_ID,
                        yahoo::SOURCE_LABEL,
                        Some("query1.finance.yahoo.com".to_string()),
                        &reply.timezone,
                        grouped,
                        None,
                    ));
                }
                errors.push("Yahoo 1m 无匹配日期分时".to_string());
            }
            Err(err) => errors.push(format!("Yahoo 1m：{err}")),
        }

        Err(format!(
            "获取海外指数 {} 分时失败（{}）。",
            instrument.ts_code(),
            errors.join("；")
        ))
    }
}

#[derive(Clone, Debug)]
pub struct RawPointInput {
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub volume: u64,
    pub amount: f64,
}

#[derive(Clone, Debug)]
pub struct RawDayInput {
    pub date: String,
    pub pre_close: f64,
    pub points: Vec<RawPointInput>,
}

/// Enumerates candidate trading dates walking backwards from `anchor` (inclusive),
/// automatically skipping weekends (Saturday/Sunday) and any known exchange holidays.
pub fn enumerate_candidate_trading_dates(
    anchor: NaiveDate,
    max_calendar_lookback: usize,
    holidays: Option<&HashSet<NaiveDate>>,
) -> Vec<NaiveDate> {
    let mut out = Vec::new();
    for offset in 0..=max_calendar_lookback {
        let cand = anchor - ChronoDuration::days(offset as i64);
        if matches!(cand.weekday(), Weekday::Sat | Weekday::Sun) {
            continue;
        }
        if let Some(set) = holidays
            && set.contains(&cand)
        {
            continue;
        }
        out.push(cand);
    }
    out
}

pub fn market_today_date(instrument: &Instrument) -> NaiveDate {
    let now_utc = chrono::Utc::now();
    match instrument.market.as_ref() {
        "HK" => now_utc
            .with_timezone(&chrono_tz::Asia::Hong_Kong)
            .date_naive(),
        "US" => now_utc
            .with_timezone(&chrono_tz::America::New_York)
            .date_naive(),
        "GLOBAL" => match instrument.timezone {
            "Asia/Hong_Kong" => now_utc
                .with_timezone(&chrono_tz::Asia::Hong_Kong)
                .date_naive(),
            "America/New_York" => now_utc
                .with_timezone(&chrono_tz::America::New_York)
                .date_naive(),
            "Asia/Tokyo" => now_utc.with_timezone(&chrono_tz::Asia::Tokyo).date_naive(),
            "Asia/Seoul" => now_utc.with_timezone(&chrono_tz::Asia::Seoul).date_naive(),
            "Europe/London" => now_utc
                .with_timezone(&chrono_tz::Europe::London)
                .date_naive(),
            "Europe/Berlin" => now_utc
                .with_timezone(&chrono_tz::Europe::Berlin)
                .date_naive(),
            "Europe/Paris" => now_utc
                .with_timezone(&chrono_tz::Europe::Paris)
                .date_naive(),
            _ => alerts::beijing_now().date_naive(),
        },
        _ => alerts::beijing_now().date_naive(),
    }
}

fn session_layout_for(instrument: &Instrument) -> (u16, Option<String>) {
    match instrument.market.as_ref() {
        "SH" | "SZ" | "BJ" | "CSI" => (240, Some("11:30/13:00".to_string())),
        "HK" => (330, Some("12:00/13:00".to_string())),
        "US" => (390, None),
        "GLOBAL" => match instrument.timezone {
            "Asia/Hong_Kong" => (330, Some("12:00/13:00".to_string())),
            "America/New_York" => (390, None),
            "Asia/Tokyo" => (300, Some("11:30/12:30".to_string())),
            _ => (390, None),
        },
        _ => (240, Some("11:30/13:00".to_string())),
    }
}

fn fill_missing_pre_closes(days_asc: &mut [RawDayInput]) {
    let mut prev_close: Option<f64> = None;
    for day in days_asc.iter_mut() {
        if day.pre_close <= 0.0
            && let Some(pc) = prev_close
        {
            day.pre_close = pc;
        }
        if let Some(last) = day.points.last()
            && last.price > 0.0
        {
            prev_close = Some(last.price);
        }
    }
}

fn group_trends2_by_day(
    points: Vec<eastmoney::Trends2Point>,
    latest_pre_close: f64,
    max_days: u8,
) -> Vec<RawDayInput> {
    let mut by_date: BTreeMap<String, Vec<RawPointInput>> = BTreeMap::new();
    for pt in points {
        by_date.entry(pt.date).or_default().push(RawPointInput {
            time: pt.time,
            price: pt.price,
            avg: pt.avg,
            volume: pt.volume,
            amount: pt.amount,
        });
    }
    let mut days: Vec<RawDayInput> = by_date
        .into_iter()
        .map(|(date, points)| RawDayInput {
            date,
            pre_close: 0.0,
            points,
        })
        .collect();
    if days.len() > usize::from(max_days) {
        let start = days.len() - usize::from(max_days);
        days = days.split_off(start);
    }
    fill_missing_pre_closes(&mut days);
    let is_single = days.len() == 1;
    if is_single
        && latest_pre_close > 0.0
        && let Some(first) = days.first_mut()
        && first.pre_close <= 0.0
    {
        first.pre_close = latest_pre_close;
    } else if !is_single
        && latest_pre_close > 0.0
        && let Some(last) = days.last_mut()
        && last.pre_close <= 0.0
    {
        last.pre_close = latest_pre_close;
    }
    days
}

fn group_yahoo_by_day(
    points: Vec<yahoo::YahooMinutePoint>,
    latest_pre_close: f64,
    max_days: u8,
) -> Vec<RawDayInput> {
    let mut by_date: BTreeMap<String, Vec<RawPointInput>> = BTreeMap::new();
    for pt in points {
        by_date.entry(pt.date).or_default().push(RawPointInput {
            time: pt.time,
            price: pt.price,
            avg: pt.avg,
            volume: pt.volume,
            amount: 0.0,
        });
    }
    let mut days: Vec<RawDayInput> = by_date
        .into_iter()
        .map(|(date, points)| RawDayInput {
            date,
            pre_close: 0.0,
            points,
        })
        .collect();
    if days.len() > usize::from(max_days) {
        let start = days.len() - usize::from(max_days);
        days = days.split_off(start);
    }
    fill_missing_pre_closes(&mut days);
    if let Some(last) = days.last_mut()
        && last.pre_close <= 0.0
        && latest_pre_close > 0.0
    {
        last.pre_close = latest_pre_close;
    }
    days
}

#[allow(clippy::too_many_arguments)]
pub fn build_timeshare_bundle(
    instrument: &Instrument,
    requested_date: Option<NaiveDate>,
    requested_days: u8,
    source: &str,
    source_label: &str,
    host: Option<String>,
    timezone: &str,
    mut raw_days: Vec<RawDayInput>,
    name_override: Option<String>,
) -> TimeshareBundle {
    raw_days.retain(|d| !d.points.is_empty());
    raw_days.sort_by(|a, b| a.date.cmp(&b.date));
    fill_missing_pre_closes(&mut raw_days);

    let price_decimals = detect_price_decimals(
        instrument.price_decimals,
        instrument.market.as_ref(),
        raw_days
            .iter()
            .flat_map(|d| d.points.iter().map(|p| p.price)),
    );
    let vol_multiplier =
        if matches!(instrument.market.as_ref(), "SH" | "SZ" | "BJ") && instrument.kind != "index" {
            100.0
        } else {
            1.0
        };

    let mut days: Vec<TimeshareDay> = Vec::with_capacity(raw_days.len());
    let mut all_points: Vec<TimesharePoint> = Vec::new();
    for raw_day in raw_days {
        let day_pre_close = if raw_day.pre_close > 0.0 {
            round_ties_even(raw_day.pre_close, price_decimals)
        } else {
            raw_day
                .points
                .first()
                .map(|p| round_ties_even(p.price, price_decimals))
                .unwrap_or(0.0)
        };
        let mut day_pts = Vec::with_capacity(raw_day.points.len());
        for pt in raw_day.points {
            let price = round_ties_even(pt.price, price_decimals);
            let avg = round_ties_even(if pt.avg > 0.0 { pt.avg } else { pt.price }, price_decimals);
            let amount = if pt.amount > 0.0 {
                round_ties_even(pt.amount, 2)
            } else {
                round_ties_even(price * (pt.volume as f64) * vol_multiplier, 2)
            };
            let (change, change_percent) = if day_pre_close > 0.0 {
                (
                    Some(round_ties_even(price - day_pre_close, price_decimals)),
                    Some(round_ties_even(
                        (price - day_pre_close) / day_pre_close * 100.0,
                        2,
                    )),
                )
            } else {
                (None, None)
            };
            let built = TimesharePoint {
                date: raw_day.date.clone(),
                time: pt.time,
                price,
                avg,
                volume: pt.volume,
                amount,
                change,
                change_percent,
            };
            all_points.push(built.clone());
            day_pts.push(built);
        }
        days.push(TimeshareDay {
            date: raw_day.date,
            pre_close: day_pre_close,
            points: day_pts,
        });
    }

    let is_multi_day = requested_days > 1 || days.len() > 1;
    // For multi-day views, reference baseline is the earliest day's pre_close (matches EastMoney/TDX 3d/5d charts).
    let ref_pre_close = if is_multi_day {
        days.first().map(|d| d.pre_close).unwrap_or(0.0)
    } else {
        days.last().map(|d| d.pre_close).unwrap_or(0.0)
    };
    if is_multi_day && ref_pre_close > 0.0 {
        for pt in &mut all_points {
            pt.change = Some(round_ties_even(pt.price - ref_pre_close, price_decimals));
            pt.change_percent = Some(round_ties_even(
                (pt.price - ref_pre_close) / ref_pre_close * 100.0,
                2,
            ));
        }
    }

    let summary = compute_timeshare_summary(&all_points, ref_pre_close, price_decimals);
    let trade_dates: Vec<String> = days.iter().map(|d| d.date.clone()).collect();
    let (session_slots, lunch_break_label) = session_layout_for(instrument);
    let mode = if requested_days > 1 {
        "multi".to_string()
    } else if requested_date.is_some() {
        "history".to_string()
    } else {
        "today".to_string()
    };
    let name = name_override
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| instrument.name.to_string());

    TimeshareBundle {
        code: instrument.ts_code(),
        instrument_key: instrument.storage_key(),
        name,
        market: instrument.market.to_string(),
        kind: instrument.kind.to_string(),
        mode,
        requested_date: requested_date.map(|d| d.format("%Y-%m-%d").to_string()),
        requested_days,
        trade_dates,
        is_multi_day,
        source: source.to_string(),
        source_label: source_label.to_string(),
        host,
        timezone: timezone.to_string(),
        currency: instrument.currency.to_string(),
        volume_unit: instrument.volume_unit.to_string(),
        price_decimals,
        session_slots,
        lunch_break_label,
        pre_close: ref_pre_close,
        summary,
        days,
        points: all_points,
    }
}

pub fn compute_timeshare_summary(
    points: &[TimesharePoint],
    pre_close: f64,
    price_decimals: u8,
) -> TimeshareSummary {
    let open = points.first().map(|p| p.price);
    let close = points.last().map(|p| p.price);
    let high = points
        .iter()
        .map(|p| p.price)
        .fold(None, |acc: Option<f64>, v| {
            Some(acc.map_or(v, |cur| cur.max(v)))
        });
    let low = points
        .iter()
        .map(|p| p.price)
        .fold(None, |acc: Option<f64>, v| {
            Some(acc.map_or(v, |cur| cur.min(v)))
        });
    let total_volume: u64 = points.iter().map(|p| p.volume).sum();
    let total_amount = round_ties_even(points.iter().map(|p| p.amount).sum(), 2);
    let avg_price = points.last().map(|p| p.avg);
    let (change, change_percent) = match (close, (pre_close > 0.0).then_some(pre_close)) {
        (Some(c), Some(pc)) => (
            Some(round_ties_even(c - pc, price_decimals)),
            Some(round_ties_even((c - pc) / pc * 100.0, 2)),
        ),
        _ => (None, None),
    };
    TimeshareSummary {
        pre_close,
        open,
        high,
        low,
        close,
        total_volume,
        total_amount,
        avg_price,
        change,
        change_percent,
    }
}

/// Incremental intraday merge: merges incoming points into an existing series keyed by `(date, time)`,
/// updating latest bars in place without duplicating slots or discarding earlier minutes.
pub fn merge_intraday_points(
    existing: &[TimesharePoint],
    incoming: &[TimesharePoint],
    pre_close: f64,
    price_decimals: u8,
) -> Vec<TimesharePoint> {
    let mut by_key: BTreeMap<(String, String), TimesharePoint> = BTreeMap::new();
    for pt in existing {
        by_key.insert((pt.date.clone(), pt.time.clone()), pt.clone());
    }
    for pt in incoming {
        let mut updated = pt.clone();
        if pre_close > 0.0 {
            updated.change = Some(round_ties_even(updated.price - pre_close, price_decimals));
            updated.change_percent = Some(round_ties_even(
                (updated.price - pre_close) / pre_close * 100.0,
                2,
            ));
        }
        by_key.insert((updated.date.clone(), updated.time.clone()), updated);
    }
    by_key.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::SAMPLE;

    #[test]
    fn skips_weekends_and_holidays_when_enumerating_multiday_candidates() {
        // 2026-11-30 is Monday; Nov 29 (Sun) and Nov 28 (Sat) must be skipped; Nov 26 holiday skipped.
        let monday = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let mut holidays = HashSet::new();
        holidays.insert(NaiveDate::from_ymd_opt(2026, 11, 26).unwrap());

        let dates = enumerate_candidate_trading_dates(monday, 7, Some(&holidays));
        let formatted: Vec<String> = dates
            .iter()
            .map(|d| d.format("%Y-%m-%d").to_string())
            .collect();
        assert_eq!(
            formatted,
            vec![
                "2026-11-30",
                "2026-11-27",
                "2026-11-25",
                "2026-11-24",
                "2026-11-23"
            ]
        );
    }

    #[test]
    fn builds_cn_etf_hk_us_global_bundles_and_merges_intraday_incrementally() {
        const MINUTE_SH510300: &[u8] =
            include_bytes!("../tests/fixtures/std-sh510300-minute.frame.bin");
        let etf = Instrument::lookup("510300.SH").unwrap();
        let raw_etf = tdx_std::decode_raw_minute_time_frame(MINUTE_SH510300, "510300").unwrap();
        let etf_bundle = build_timeshare_bundle(
            &etf,
            None,
            1,
            tdx_std::SOURCE_ID,
            tdx_std::SOURCE_LABEL,
            Some("110.41.147.114:7709".into()),
            "Asia/Shanghai",
            vec![RawDayInput {
                date: "2026-11-27".into(),
                pre_close: 3.959,
                points: raw_etf
                    .into_iter()
                    .map(|p| RawPointInput {
                        time: p.time,
                        price: p.price,
                        avg: p.avg,
                        volume: p.volume,
                        amount: 0.0,
                    })
                    .collect(),
            }],
            None,
        );
        assert_eq!(etf_bundle.price_decimals, 3);
        assert_eq!(etf_bundle.session_slots, 240);
        assert_eq!(etf_bundle.lunch_break_label.as_deref(), Some("11:30/13:00"));
        assert_eq!(etf_bundle.points.len(), 240);
        assert_eq!(etf_bundle.points[0].price, 3.969);
        assert_eq!(etf_bundle.summary.close, Some(4.162));

        // 3-day multi-day bundle via MAC fixture
        const MAC_3D: &[u8] =
            include_bytes!("../tests/fixtures/mac-sz002241-tickcharts-3d.frame.bin");
        let mac_reply =
            tdx_mac::decode_raw_tick_charts_frame(MAC_3D, Market::Sz, "002241", 3).unwrap();
        let multi_bundle = build_timeshare_bundle(
            &SAMPLE,
            None,
            3,
            tdx_mac::SOURCE_ID,
            tdx_mac::SOURCE_LABEL,
            None,
            "Asia/Shanghai",
            mac_reply
                .days
                .into_iter()
                .map(|d| RawDayInput {
                    date: d.date,
                    pre_close: d.pre_close,
                    points: d
                        .points
                        .into_iter()
                        .map(|p| RawPointInput {
                            time: p.time,
                            price: p.price,
                            avg: p.avg,
                            volume: p.volume,
                            amount: 0.0,
                        })
                        .collect(),
                })
                .collect(),
            None,
        );
        assert!(multi_bundle.is_multi_day);
        assert_eq!(multi_bundle.mode, "multi");
        assert_eq!(
            multi_bundle.trade_dates,
            vec!["2026-11-25", "2026-11-26", "2026-11-27"]
        );
        assert_eq!(multi_bundle.points.len(), 720);

        // Incremental merge updates existing minute and appends new minute without duplication
        let base = vec![
            TimesharePoint {
                date: "2026-11-27".into(),
                time: "09:30".into(),
                price: 21.80,
                avg: 21.80,
                volume: 1000,
                amount: 2_180_000.0,
                change: Some(0.19),
                change_percent: Some(0.88),
            },
            TimesharePoint {
                date: "2026-11-27".into(),
                time: "09:31".into(),
                price: 21.50,
                avg: 21.65,
                volume: 2000,
                amount: 4_300_000.0,
                change: Some(-0.11),
                change_percent: Some(-0.51),
            },
        ];
        let incoming = vec![
            TimesharePoint {
                date: "2026-11-27".into(),
                time: "09:31".into(),
                price: 21.48,
                avg: 21.64,
                volume: 2500,
                amount: 5_370_000.0,
                change: None,
                change_percent: None,
            },
            TimesharePoint {
                date: "2026-11-27".into(),
                time: "09:32".into(),
                price: 21.40,
                avg: 21.56,
                volume: 3000,
                amount: 6_420_000.0,
                change: None,
                change_percent: None,
            },
        ];
        let merged = merge_intraday_points(&base, &incoming, 21.61, 2);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[1].price, 21.48);
        assert_eq!(merged[1].change, Some(-0.13));
        assert_eq!(merged[2].time, "09:32");
        assert_eq!(merged[2].price, 21.40);
    }

    #[tokio::test]
    #[ignore = "makes read-only live requests across SH/SZ/BJ/HK/US/CSI/GLOBAL timeshare sources"]
    async fn live_timeshare_multimarket_spot_check() {
        let router = TimeshareRouter::live(
            TdxStdConfig::default(),
            MacClientConfig::default(),
            MacExClientConfig::default(),
            eastmoney::client().unwrap(),
            tencent::client().unwrap(),
            yahoo::client().unwrap(),
        );
        for (code, days) in [
            ("002241.SZ", 1u8),
            ("002241.SZ", 3u8),
            ("510300.SH", 1u8),
            ("000001.SH", 1u8),
            ("920799.BJ", 1u8),
            ("00700.HK", 1u8),
            ("AAPL.US", 1u8),
            ("930599.CSI", 1u8),
            ("100.NDX", 1u8),
            ("100.HSI", 1u8),
        ] {
            let inst = Instrument::lookup(code).unwrap();
            let bundle = router.fetch(&inst, None, days, None, None).await.unwrap();
            assert!(
                !bundle.points.is_empty(),
                "{code} days={days} returned 0 points"
            );
            println!(
                "timeshare {code} d={days} -> src={} host={:?} pts={} dates={:?} preClose={} close={:?}",
                bundle.source,
                bundle.host,
                bundle.points.len(),
                bundle.trade_dates,
                bundle.pre_close,
                bundle.summary.close,
            );
        }
    }
}
