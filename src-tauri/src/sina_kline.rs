use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::NaiveDate;
use reqwest::{Client, Request, header};
use serde::Deserialize;
use thiserror::Error;

use crate::{
    instrument::Instrument,
    tdx_mac::{
        Adjust, DAILY_PERIOD_CODE, DailyBar, DailyKLinePage, fill_volume_ratio, normalize_zero,
        round_ties_even,
    },
};

pub const SOURCE_ID: &str = "sina";
pub const SOURCE_LABEL: &str = "新浪财经";

const BASE_URL: &str = "https://quotes.sina.cn/cn/api/jsonp_v2.php";
const REFERER: &str = "https://finance.sina.com.cn";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MAX_LIMIT: usize = 1023;

#[derive(Debug, Error, PartialEq)]
pub enum SinaKlineError {
    #[error("无效的新浪 K 线查询参数：{0}")]
    InvalidParameter(String),
    #[error("新浪 K 线数据源不支持按日期向前分页。")]
    PagingUnsupported,
    #[error("新浪 K 线请求超时。")]
    Timeout,
    #[error("连接新浪 K 线接口失败（{0}）。")]
    Network(String),
    #[error("新浪 K 线接口返回 HTTP {0}。")]
    HttpStatus(u16),
    #[error("新浪 K 线响应解析失败（{0}）。")]
    Decode(String),
    #[error("新浪财经未返回该标的的日 K 数据。")]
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

fn build_request(
    client: &Client,
    instrument: Instrument,
    limit: usize,
    timestamp_ms: u128,
) -> reqwest::Result<Request> {
    let clamped = limit.clamp(1, MAX_LIMIT).to_string();
    let symbol = instrument.sina_code();
    let url = format!("{BASE_URL}/callback_{timestamp_ms}/CN_MarketDataService.getKLineData");
    client
        .get(&url)
        .query(&[
            ("symbol", symbol.as_str()),
            ("scale", "240"),
            ("ma", "no"),
            ("datalen", clamped.as_str()),
        ])
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::ACCEPT, "*/*")
        .header(header::REFERER, REFERER)
        .header(header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .build()
}

pub async fn fetch_daily_kline(
    client: &Client,
    instrument: Instrument,
    limit: usize,
    before: Option<NaiveDate>,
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
    let req = build_request(client, instrument, limit, timestamp_ms)
        .map_err(|e| SinaKlineError::Network(e.to_string()))?;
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
    parse_jsonp(&text, instrument, requested_adjust, limit)
}

fn extract_json_array(body: &str) -> Result<&str, SinaKlineError> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(SinaKlineError::NoData);
    }
    // Find `[{` (allowing optional whitespace between `[` and `{`) just like legacy `jsonpArrayStartRe`.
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
    instrument: Instrument,
    requested_adjust: Adjust,
    limit: usize,
) -> Result<DailyKLinePage, SinaKlineError> {
    if limit == 0 {
        return Err(SinaKlineError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }
    let json_slice = extract_json_array(body)?;
    let items: Vec<SinaRawItem> =
        serde_json::from_str(json_slice).map_err(|e| SinaKlineError::Decode(e.to_string()))?;

    let mut by_date: BTreeMap<NaiveDate, (f64, f64, f64, f64, f64)> = BTreeMap::new();
    for item in items {
        let date_str = item.day.trim();
        let date_part = date_str.get(..10).unwrap_or(date_str);
        let Ok(date) = NaiveDate::parse_from_str(date_part, "%Y-%m-%d") else {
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
        by_date.insert(date, (open, high, low, close, volume));
    }

    if by_date.is_empty() {
        return Err(SinaKlineError::NoData);
    }

    let mut entries: Vec<_> = by_date.into_iter().collect();
    if entries.len() > limit {
        entries = entries.split_off(entries.len() - limit);
    }

    let mut bars = Vec::with_capacity(entries.len());
    let mut prev_close: Option<f64> = None;
    for (date, (open, high, low, close, volume)) in &entries {
        let (change_value, change_percent, amplitude) =
            match prev_close.filter(|price| *price > 0.0) {
                Some(prev) => (
                    Some(round_ties_even(close - prev, 2)),
                    Some(round_ties_even((close - prev) / prev * 100.0, 2)),
                    Some(round_ties_even((high - low) / prev * 100.0, 2)),
                ),
                None => (None, None, None),
            };
        prev_close = Some(*close);
        bars.push(DailyBar {
            trading_date: date.format("%Y-%m-%d").to_string(),
            open: round_ties_even(*open, 2),
            high: round_ties_even(*high, 2),
            low: round_ties_even(*low, 2),
            close: round_ties_even(*close, 2),
            // Sina CN_MarketDataService daily volume is already in shares (股).
            volume: normalize_zero(volume.round_ties_even()),
            amount: 0.0,
            turnover_rate: None,
            change_value,
            change_percent,
            amplitude,
            volume_ratio: None,
        });
    }
    fill_volume_ratio(&mut bars);

    let oldest_trading_date = bars.first().map(|b| b.trading_date.clone());
    let latest_trading_date = bars.last().map(|b| b.trading_date.clone());

    Ok(DailyKLinePage {
        code: instrument.ts_code(),
        name: instrument.name.to_string(),
        source: SOURCE_ID.to_string(),
        source_label: SOURCE_LABEL.to_string(),
        host: Some("quotes.sina.cn".to_string()),
        period: DAILY_PERIOD_CODE.to_string(),
        requested_adjust,
        // Per Rewrite Spec & Phase 2 design, Sina fallback reports fixed qfq capability.
        actual_adjust: Adjust::Qfq,
        latest_trading_date,
        oldest_trading_date,
        next_before_date: None,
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
    fn replays_captured_sina_jsonp_and_marks_fixed_qfq_without_paging() {
        let http = client().unwrap();
        let req = build_request(&http, SAMPLE, 800, 1764200000000).unwrap();
        assert_eq!(
            req.url().as_str(),
            "https://quotes.sina.cn/cn/api/jsonp_v2.php/callback_1764200000000/CN_MarketDataService.getKLineData?symbol=sz002241&scale=240&ma=no&datalen=800"
        );
        assert_eq!(req.headers()[header::REFERER], REFERER);

        // Requesting HFQ must surface requestedAdjust = hfq, actualAdjust = qfq!
        let page = parse_jsonp(CAPTURED_JSONP, SAMPLE, Adjust::Hfq, 30).unwrap();
        assert_eq!(page.code, "002241.SZ");
        assert_eq!(page.source, "sina");
        assert_eq!(page.source_label, "新浪财经");
        assert_eq!(page.requested_adjust, Adjust::Hfq);
        assert_eq!(page.actual_adjust, Adjust::Qfq);
        assert!(!page.has_more);
        assert_eq!(page.next_before_date, None);
        assert_eq!(page.bars.len(), 30);
        assert_eq!(page.oldest_trading_date.as_deref(), Some("2026-10-16"));
        assert_eq!(page.latest_trading_date.as_deref(), Some("2026-11-26"));

        let last = page.bars.last().unwrap();
        assert_eq!(last.trading_date, "2026-11-26");
        assert_eq!(last.open, 22.02);
        assert_eq!(last.high, 22.15);
        assert_eq!(last.low, 21.38);
        assert_eq!(last.close, 21.61);
        assert_eq!(last.volume, 55_013_560.0);
        assert_eq!(last.change_value, Some(-0.21));
        assert_eq!(last.change_percent, Some(-0.96));
        assert!(last.volume_ratio.is_some());

        // Rejects empty / null / malformed payloads
        assert_eq!(
            parse_jsonp("callback_1(null);", SAMPLE, Adjust::Qfq, 10).unwrap_err(),
            SinaKlineError::NoData
        );
        assert!(matches!(
            parse_jsonp("<html>blocked</html>", SAMPLE, Adjust::Qfq, 10),
            Err(SinaKlineError::Decode(_))
        ));
    }

    #[tokio::test]
    async fn rejects_before_date_pagination_explicitly() {
        let http = client().unwrap();
        let cutoff = NaiveDate::from_ymd_opt(2026, 10, 15).unwrap();
        let err = fetch_daily_kline(&http, SAMPLE, 30, Some(cutoff), Adjust::Qfq)
            .await
            .unwrap_err();
        assert_eq!(err, SinaKlineError::PagingUnsupported);
    }

    #[tokio::test]
    #[ignore = "makes a read-only request to Sina"]
    async fn live_sina_daily_kline() {
        let http = client().unwrap();
        let page = fetch_daily_kline(&http, SAMPLE, 15, None, Adjust::Qfq)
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
