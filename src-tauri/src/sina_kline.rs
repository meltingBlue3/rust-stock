use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike, Weekday};
use encoding_rs::GB18030;
use reqwest::{Client, Request, header};
use serde::Deserialize;
use thiserror::Error;

use crate::{
    alerts,
    instrument::Instrument,
    kline::{
        KlineCutoff, KlinePeriod, aggregate_bars_every_n, format_bar_time, parse_bar_timestamp,
    },
    tdx_mac::{
        Adjust, DailyBar, DailyKLinePage, fill_volume_ratio, normalize_zero, round_ties_even,
    },
};

pub const SOURCE_ID: &str = "sina";
pub const SOURCE_LABEL: &str = "新浪财经";

const BASE_URL: &str = "https://quotes.sina.cn/cn/api/jsonp_v2.php";
const HQ_BASE_URL: &str = "http://hq.sinajs.cn/";
const REFERER: &str = "https://finance.sina.com.cn";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MAX_LIMIT: usize = 1023;

#[derive(Debug, Error, PartialEq)]
pub enum SinaKlineError {
    #[error("无效的新浪 K 线查询参数：{0}")]
    InvalidParameter(String),
    #[error("新浪 K 线数据源不支持周期「{0}」。")]
    UnsupportedPeriod(String),
    #[error("新浪 K 线数据源不支持按时间向前分页。")]
    PagingUnsupported,
    #[error("新浪 K 线请求超时。")]
    Timeout,
    #[error("连接新浪 K 线接口失败（{0}）。")]
    Network(String),
    #[error("新浪 K 线接口返回 HTTP {0}。")]
    HttpStatus(u16),
    #[error("新浪 K 线响应解析失败（{0}）。")]
    Decode(String),
    #[error("新浪财经未返回该标的的 K 线数据。")]
    NoData,
}

#[derive(Deserialize)]
struct SinaRawItem {
    day: String,
    open: String,
    high: String,
    low: String,
    close: String,
    volume: String,
}

pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(8))
        .retry(reqwest::retry::never())
        .build()
}

/// Maps `KlinePeriod` to `(base_period, sina_scale, agg_factor)` matching legacy `sinaScaleFromKlt`.
fn sina_period_plan(
    period: KlinePeriod,
) -> Result<(KlinePeriod, &'static str, usize), SinaKlineError> {
    match period {
        KlinePeriod::Min1 => Ok((KlinePeriod::Min1, "1", 1)),
        KlinePeriod::Min5 => Ok((KlinePeriod::Min5, "5", 1)),
        KlinePeriod::Min10 => Ok((KlinePeriod::Min1, "1", 10)),
        KlinePeriod::Min15 => Ok((KlinePeriod::Min15, "15", 1)),
        KlinePeriod::Min30 => Ok((KlinePeriod::Min30, "30", 1)),
        KlinePeriod::Min60 => Ok((KlinePeriod::Min60, "60", 1)),
        KlinePeriod::Min120 => Ok((KlinePeriod::Min60, "60", 2)),
        KlinePeriod::Day => Ok((KlinePeriod::Day, "240", 1)),
        KlinePeriod::Week => Ok((KlinePeriod::Week, "1200", 1)),
        other => Err(SinaKlineError::UnsupportedPeriod(other.code().to_string())),
    }
}

fn build_request(
    client: &Client,
    instrument: &Instrument,
    period: KlinePeriod,
    limit: usize,
    timestamp_ms: u128,
) -> Result<Request, SinaKlineError> {
    let (_, scale, agg_factor) = sina_period_plan(period)?;
    let clamped = limit
        .saturating_mul(agg_factor)
        .clamp(1, MAX_LIMIT)
        .to_string();
    let symbol = instrument
        .sina_code()
        .filter(|_| instrument.supports_a_share_kline())
        .ok_or_else(|| {
            SinaKlineError::InvalidParameter("新浪 A 股 K 线仅支持沪深北交所标的。".into())
        })?;
    let url = format!("{BASE_URL}/callback_{timestamp_ms}/CN_MarketDataService.getKLineData");
    client
        .get(&url)
        .query(&[
            ("symbol", symbol.as_str()),
            ("scale", scale),
            ("ma", "no"),
            ("datalen", clamped.as_str()),
        ])
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::ACCEPT, "*/*")
        .header(header::REFERER, REFERER)
        .header(header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .build()
        .map_err(|e| SinaKlineError::Network(e.to_string()))
}

pub async fn fetch_daily_kline(
    client: &Client,
    instrument: &Instrument,
    limit: usize,
    before: Option<NaiveDate>,
    requested_adjust: Adjust,
) -> Result<DailyKLinePage, SinaKlineError> {
    fetch_kline(
        client,
        instrument,
        KlinePeriod::Day,
        limit,
        before.map(KlineCutoff::Date),
        requested_adjust,
    )
    .await
}

pub async fn fetch_kline(
    client: &Client,
    instrument: &Instrument,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    requested_adjust: Adjust,
) -> Result<DailyKLinePage, SinaKlineError> {
    if before.is_some() {
        return Err(SinaKlineError::PagingUnsupported);
    }
    if limit == 0 {
        return Err(SinaKlineError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let req = build_request(client, instrument, period, limit, timestamp_ms)?;
    let resp = client.execute(req).await.map_err(|e| {
        if e.is_timeout() {
            SinaKlineError::Timeout
        } else {
            SinaKlineError::Network(e.to_string())
        }
    })?;
    if !resp.status().is_success() {
        return Err(SinaKlineError::HttpStatus(resp.status().as_u16()));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| SinaKlineError::Network(e.to_string()))?;
    let mut page = parse_jsonp_for_period(&text, instrument, period, requested_adjust, limit)?;
    if period == KlinePeriod::Day {
        append_today_kline_best_effort(client, instrument, &mut page, limit).await;
    }
    Ok(page)
}

async fn append_today_kline_best_effort(
    client: &Client,
    instrument: &Instrument,
    page: &mut DailyKLinePage,
    limit: usize,
) {
    let now_bj = alerts::beijing_now();
    if matches!(now_bj.weekday(), Weekday::Sat | Weekday::Sun) {
        return;
    }
    if now_bj.hour() < 9 || (now_bj.hour() == 9 && now_bj.minute() < 30) {
        return;
    }
    let today_str = now_bj.format("%Y-%m-%d").to_string();
    if page.latest_trading_date.as_deref() == Some(today_str.as_str()) {
        return;
    }

    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let Some(symbol) = instrument.sina_code() else {
        return;
    };
    // Match legacy `sina_kline_api.go:213`: BJ intraday hq uses `sb` prefix on hq.sinajs.cn.
    let hq_symbol = if let Some(rest) = symbol.strip_prefix("bj") {
        format!("sb{rest}")
    } else {
        symbol
    };
    let url = format!("{HQ_BASE_URL}rn={ts_ms}&list={hq_symbol}");
    let Ok(req) = client
        .get(&url)
        .header(header::HOST, "hq.sinajs.cn")
        .header(header::REFERER, "https://finance.sina.com.cn/")
        .header(header::USER_AGENT, USER_AGENT)
        .build()
    else {
        return;
    };
    let Ok(Ok(resp)) = tokio::time::timeout(Duration::from_secs(3), client.execute(req)).await
    else {
        return;
    };
    if !resp.status().is_success() {
        return;
    }
    let Ok(bytes) = resp.bytes().await else {
        return;
    };
    let fallback_prev = page.bars.last().map(|bar| bar.close);
    if let Some(today_bar) = parse_sina_hq_today_bar(
        &bytes,
        &hq_symbol,
        &today_str,
        fallback_prev,
        instrument.price_decimals,
    ) {
        merge_today_bar_into_page(page, today_bar, limit);
    }
}

pub fn parse_sina_hq_today_bar(
    bytes: &[u8],
    expected_symbol: &str,
    expected_date: &str,
    fallback_prev_close: Option<f64>,
    price_decimals: u8,
) -> Option<DailyBar> {
    let text = GB18030.decode_without_bom_handling_and_without_replacement(bytes)?;
    let (key, value) = text.trim().split_once('=')?;
    if key.trim_end().strip_prefix("var hq_str_")? != expected_symbol {
        return None;
    }
    let (quoted, _) = value.trim_start().strip_prefix('"')?.split_once('"')?;
    let fields: Vec<&str> = quoted.split(',').map(str::trim).collect();
    if fields.len() < 32 {
        return None;
    }
    if fields[30] != expected_date {
        return None;
    }
    let open: f64 = fields[1].parse().ok()?;
    let hq_prev_close: Option<f64> = fields[2]
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0);
    let close: f64 = fields[3].parse().ok()?;
    let high: f64 = fields[4].parse().ok()?;
    let low: f64 = fields[5].parse().ok()?;
    let volume: f64 = fields[8].parse().ok().unwrap_or(0.0);
    let amount: f64 = fields[9].parse().ok().unwrap_or(0.0);

    if ![open, high, low, close]
        .into_iter()
        .all(|v| v.is_finite() && v > 0.0)
    {
        return None;
    }

    let prev = hq_prev_close.or(fallback_prev_close.filter(|v| v.is_finite() && *v > 0.0));
    let (change_value, change_percent, amplitude) = match prev {
        Some(prev_close) => (
            Some(round_ties_even(close - prev_close, price_decimals)),
            Some(round_ties_even(
                (close - prev_close) / prev_close * 100.0,
                2,
            )),
            Some(round_ties_even((high - low) / prev_close * 100.0, 2)),
        ),
        None => (None, None, None),
    };

    Some(DailyBar {
        trading_date: expected_date.to_string(),
        open: round_ties_even(open, price_decimals),
        high: round_ties_even(high, price_decimals),
        low: round_ties_even(low, price_decimals),
        close: round_ties_even(close, price_decimals),
        volume: normalize_zero(volume.max(0.0).round_ties_even()),
        amount: round_ties_even(amount.max(0.0), 2),
        turnover_rate: None,
        change_value,
        change_percent,
        amplitude,
        volume_ratio: None,
    })
}

pub fn merge_today_bar_into_page(page: &mut DailyKLinePage, today_bar: DailyBar, limit: usize) {
    if page
        .bars
        .last()
        .is_some_and(|last| last.trading_date >= today_bar.trading_date)
    {
        return;
    }
    page.bars.push(today_bar);
    if limit > 0 && page.bars.len() > limit {
        let drop = page.bars.len() - limit;
        page.bars.drain(0..drop);
    }
    for bar in &mut page.bars {
        bar.volume_ratio = None;
    }
    fill_volume_ratio(&mut page.bars);
    page.oldest_trading_date = page.bars.first().map(|b| b.trading_date.clone());
    page.latest_trading_date = page.bars.last().map(|b| b.trading_date.clone());
}

fn extract_json_array(body: &str) -> Result<&str, SinaKlineError> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(SinaKlineError::NoData);
    }
    let bytes = trimmed.as_bytes();
    let mut start = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'[' {
            let mut look = idx + 1;
            while look < bytes.len() && bytes[look].is_ascii_whitespace() {
                look += 1;
            }
            if look < bytes.len() && bytes[look] == b'{' {
                start = Some(idx);
                break;
            }
        }
    }
    if let Some(json_start) = start {
        let Some(json_end) = trimmed.rfind(']') else {
            return Err(SinaKlineError::Decode("未找到 JSON 数组结束符 ]".into()));
        };
        if json_end < json_start {
            return Err(SinaKlineError::Decode("JSONP 数组边界异常".into()));
        }
        return Ok(&trimmed[json_start..=json_end]);
    }
    if trimmed.contains("null") || trimmed.contains("[]") {
        return Err(SinaKlineError::NoData);
    }
    Err(SinaKlineError::Decode("未识别的新浪 JSONP 响应格式".into()))
}

pub fn parse_jsonp(
    body: &str,
    instrument: &Instrument,
    requested_adjust: Adjust,
    limit: usize,
) -> Result<DailyKLinePage, SinaKlineError> {
    parse_jsonp_for_period(body, instrument, KlinePeriod::Day, requested_adjust, limit)
}

pub fn parse_jsonp_for_period(
    body: &str,
    instrument: &Instrument,
    period: KlinePeriod,
    requested_adjust: Adjust,
    limit: usize,
) -> Result<DailyKLinePage, SinaKlineError> {
    if limit == 0 {
        return Err(SinaKlineError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }
    let (base_period, _, agg_factor) = sina_period_plan(period)?;
    let json_slice = extract_json_array(body)?;
    let items: Vec<SinaRawItem> =
        serde_json::from_str(json_slice).map_err(|e| SinaKlineError::Decode(e.to_string()))?;

    let mut by_dt: BTreeMap<NaiveDateTime, (f64, f64, f64, f64, f64)> = BTreeMap::new();
    for item in items {
        let Some(dt) = parse_bar_timestamp(&item.day, base_period) else {
            continue;
        };
        let (Ok(open), Ok(high), Ok(low), Ok(close)) = (
            item.open.trim().parse::<f64>(),
            item.high.trim().parse::<f64>(),
            item.low.trim().parse::<f64>(),
            item.close.trim().parse::<f64>(),
        ) else {
            continue;
        };
        if ![open, high, low, close].into_iter().all(f64::is_finite) {
            continue;
        }
        let volume = item
            .volume
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0);
        by_dt.insert(dt, (open, high, low, close, volume));
    }

    if by_dt.is_empty() {
        return Err(SinaKlineError::NoData);
    }

    let entries: Vec<_> = by_dt.into_iter().collect();
    let mut base_bars = Vec::with_capacity(entries.len());
    let mut prev_close: Option<f64> = None;
    for (dt, (open, high, low, close, volume)) in &entries {
        let (change_value, change_percent, amplitude) =
            match prev_close.filter(|price| *price > 0.0) {
                Some(prev) => (
                    Some(round_ties_even(close - prev, instrument.price_decimals)),
                    Some(round_ties_even((close - prev) / prev * 100.0, 2)),
                    Some(round_ties_even((high - low) / prev * 100.0, 2)),
                ),
                None => (None, None, None),
            };
        prev_close = Some(*close);
        base_bars.push(DailyBar {
            trading_date: format_bar_time(*dt, base_period),
            open: round_ties_even(*open, instrument.price_decimals),
            high: round_ties_even(*high, instrument.price_decimals),
            low: round_ties_even(*low, instrument.price_decimals),
            close: round_ties_even(*close, instrument.price_decimals),
            volume: normalize_zero(volume.round_ties_even()),
            amount: 0.0,
            turnover_rate: None,
            change_value,
            change_percent,
            amplitude,
            volume_ratio: None,
        });
    }

    let mut bars = if agg_factor > 1 {
        aggregate_bars_every_n(&base_bars, agg_factor, instrument.price_decimals)
    } else {
        base_bars
    };

    if bars.len() > limit {
        bars = bars.split_off(bars.len() - limit);
    }
    if agg_factor == 1 {
        fill_volume_ratio(&mut bars);
    }

    let oldest_trading_date = bars.first().map(|b| b.trading_date.clone());
    let latest_trading_date = bars.last().map(|b| b.trading_date.clone());
    let actual_adjust = if period.is_minute() {
        Adjust::None
    } else {
        Adjust::Qfq
    };

    Ok(DailyKLinePage {
        code: instrument.ts_code(),
        instrument_key: instrument.storage_key(),
        name: instrument.name.to_string(),
        source: SOURCE_ID.to_string(),
        source_label: SOURCE_LABEL.to_string(),
        host: Some("quotes.sina.cn".to_string()),
        period: period.code().to_string(),
        bar_time_format: period.bar_time_format().to_string(),
        volume_unit: "股".to_string(),
        price_decimals: instrument.price_decimals,
        timezone: instrument.timezone.to_string(),
        synthetic: false,
        requested_adjust,
        actual_adjust,
        latest_trading_date,
        oldest_trading_date,
        next_before_date: None,
        next_before_cursor: None,
        has_more: false,
        bars,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::SAMPLE;

    const CAPTURED_JSONP: &str = include_str!("../tests/fixtures/sina-sz002241-daily-recent.jsonp");

    #[test]
    fn replays_captured_sina_jsonp_and_supports_minute_periods() {
        let http = client().unwrap();
        let req = build_request(&http, &SAMPLE, KlinePeriod::Day, 800, 1764200000000).unwrap();
        assert_eq!(
            req.url().as_str(),
            "https://quotes.sina.cn/cn/api/jsonp_v2.php/callback_1764200000000/CN_MarketDataService.getKLineData?symbol=sz002241&scale=240&ma=no&datalen=800"
        );
        assert_eq!(req.headers()[header::REFERER], REFERER);

        let req_5m = build_request(&http, &SAMPLE, KlinePeriod::Min5, 300, 1764200000001).unwrap();
        assert!(req_5m.url().as_str().contains("scale=5"));
        assert!(matches!(
            build_request(&http, &SAMPLE, KlinePeriod::Month, 100, 1764200000002),
            Err(SinaKlineError::UnsupportedPeriod(_))
        ));

        let page = parse_jsonp(CAPTURED_JSONP, &SAMPLE, Adjust::Hfq, 30).unwrap();
        assert_eq!(page.code, "002241.SZ");
        assert_eq!(page.instrument_key, "SZ:stock:002241");
        assert_eq!(page.requested_adjust, Adjust::Hfq);
        assert_eq!(page.actual_adjust, Adjust::Qfq);
        assert!(!page.has_more);
        assert_eq!(page.bars.len(), 30);

        let min5_jsonp = r#"callback_1([{"day":"2026-11-27 14:55:00","open":"23.00","high":"23.15","low":"22.98","close":"23.10","volume":"1200000"},{"day":"2026-11-27 15:00:00","open":"23.10","high":"23.20","low":"23.05","close":"23.18","volume":"2966500"}]);"#;
        let min5_page =
            parse_jsonp_for_period(min5_jsonp, &SAMPLE, KlinePeriod::Min5, Adjust::None, 10)
                .unwrap();
        assert_eq!(min5_page.period, "5");
        assert_eq!(min5_page.bar_time_format, "datetime");
        assert_eq!(min5_page.actual_adjust, Adjust::None);
        assert_eq!(min5_page.bars[0].trading_date, "2026-11-27 14:55");
        assert_eq!(min5_page.bars[1].trading_date, "2026-11-27 15:00");

        assert_eq!(
            parse_jsonp("callback_1(null);", &SAMPLE, Adjust::Qfq, 10).unwrap_err(),
            SinaKlineError::NoData
        );
    }

    #[test]
    fn supplements_intraday_today_bar_from_sina_hq_keeping_shares_volume() {
        let mut page = parse_jsonp(CAPTURED_JSONP, &SAMPLE, Adjust::Qfq, 30).unwrap();
        let hq_text = "var hq_str_sz002241=\"歌尔股份,21.800,21.610,22.460,22.580,21.200,22.460,22.500,51754588,1125250176.000,40900,22.460,7800,22.450,100,22.440,12000,22.430,4300,22.420,30800,22.500,3700,22.510,4000,22.520,8200,22.530,8600,22.540,2026-11-27,13:11:57,00\";";
        let hq_bytes = GB18030.encode(hq_text).0;

        let today =
            parse_sina_hq_today_bar(&hq_bytes, "sz002241", "2026-11-27", Some(21.61), 2).unwrap();
        assert_eq!(today.trading_date, "2026-11-27");
        assert_eq!(today.volume, 51_754_588.0);
        merge_today_bar_into_page(&mut page, today, 30);
        assert_eq!(page.latest_trading_date.as_deref(), Some("2026-11-27"));
    }

    #[tokio::test]
    async fn rejects_before_date_pagination_explicitly() {
        let http = client().unwrap();
        let cutoff = NaiveDate::from_ymd_opt(2026, 10, 15).unwrap();
        let err = fetch_daily_kline(&http, &SAMPLE, 30, Some(cutoff), Adjust::Qfq)
            .await
            .unwrap_err();
        assert_eq!(err, SinaKlineError::PagingUnsupported);
    }

    #[tokio::test]
    #[ignore = "makes a read-only request to Sina"]
    async fn live_sina_daily_kline() {
        let http = client().unwrap();
        let page = fetch_daily_kline(&http, &SAMPLE, 15, None, Adjust::Qfq)
            .await
            .unwrap();
        assert!(!page.bars.is_empty());
        println!(
            "{} bars, latest={:?}",
            page.bars.len(),
            page.latest_trading_date
        );
    }
}
