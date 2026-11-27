use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use chrono::NaiveDate;
use reqwest::{Client, Request, header};
use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use crate::{
    instrument::Instrument,
    tdx_mac::{
        Adjust, DAILY_PERIOD_CODE, DailyBar, DailyKLinePage, fill_volume_ratio, normalize_zero,
        round_ties_even,
    },
};

pub const SOURCE_ID: &str = "tencent";
pub const SOURCE_LABEL: &str = "腾讯财经";

const ENDPOINT: &str = "https://web.ifzq.gtimg.cn/appstock/app/fqkline/get";
const VAR_NAME: &str = "kline_dayqfq";
const REFERER: &str = "https://gu.qq.com";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MAX_LIMIT: usize = 800;

#[derive(Debug, Error, PartialEq)]
pub enum TencentKlineError {
    #[error("无效的腾讯 K 线查询参数：{0}")]
    InvalidParameter(String),
    #[error("腾讯 K 线数据源不支持按日期向前分页。")]
    PagingUnsupported,
    #[error("腾讯 K 线请求超时。")]
    Timeout,
    #[error("连接腾讯 K 线接口失败（{0}）。")]
    Network(String),
    #[error("腾讯 K 线接口返回 HTTP {0}。")]
    HttpStatus(u16),
    #[error("腾讯 K 线响应解析失败（{0}）。")]
    Decode(String),
    #[error("腾讯 K 线接口返回错误（code={code}, msg={msg}）。")]
    ApiError { code: i64, msg: String },
    #[error("腾讯 K 线返回了错误的标的代码。")]
    WrongInstrument,
    #[error("腾讯财经未返回该标的的日 K 数据。")]
    NoData,
}

#[derive(Deserialize)]
struct TencentKlineResponse {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    msg: String,
    #[serde(default)]
    data: HashMap<String, TencentStockPayload>,
}

#[derive(Deserialize)]
struct TencentStockPayload {
    #[serde(default)]
    qfqday: Vec<Vec<Value>>,
    #[serde(default)]
    day: Vec<Vec<Value>>,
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
    instrument: &Instrument,
    limit: usize,
) -> Result<Request, TencentKlineError> {
    let clamped = limit.clamp(1, MAX_LIMIT);
    let tx_code = instrument.tencent_kline_code().ok_or_else(|| {
        TencentKlineError::InvalidParameter("腾讯 A 股日 K 仅支持沪深北交所标的。".into())
    })?;
    let param = format!("{tx_code},day,,,{clamped},qfq");
    client
        .get(ENDPOINT)
        .query(&[("_var", VAR_NAME), ("param", param.as_str())])
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::ACCEPT, "*/*")
        .header(header::REFERER, REFERER)
        .build()
        .map_err(|e| TencentKlineError::Network(e.to_string()))
}

pub async fn fetch_daily_kline(
    client: &Client,
    instrument: &Instrument,
    limit: usize,
    before: Option<NaiveDate>,
    requested_adjust: Adjust,
) -> Result<DailyKLinePage, TencentKlineError> {
    if before.is_some() {
        return Err(TencentKlineError::PagingUnsupported);
    }
    if limit == 0 {
        return Err(TencentKlineError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }
    let req = build_request(client, instrument, limit)?;
    let resp = client.execute(req).await.map_err(|e| {
        if e.is_timeout() {
            TencentKlineError::Timeout
        } else {
            TencentKlineError::Network(e.to_string())
        }
    })?;
    if !resp.status().is_success() {
        return Err(TencentKlineError::HttpStatus(resp.status().as_u16()));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| TencentKlineError::Network(e.to_string()))?;
    parse_response(&text, instrument, requested_adjust, limit)
}

fn value_as_f64(val: &Value) -> Option<f64> {
    match val {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed == "-" || trimmed.eq_ignore_ascii_case("null") {
                return None;
            }
            trimmed.parse::<f64>().ok().filter(|v| v.is_finite())
        }
        _ => None,
    }
}

pub fn parse_response(
    body: &str,
    instrument: &Instrument,
    requested_adjust: Adjust,
    limit: usize,
) -> Result<DailyKLinePage, TencentKlineError> {
    if limit == 0 {
        return Err(TencentKlineError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(TencentKlineError::NoData);
    }
    let prefix = format!("{VAR_NAME}=");
    let json_str = trimmed
        .strip_prefix(&prefix)
        .unwrap_or(trimmed)
        .trim_end_matches(';')
        .trim();

    let parsed: TencentKlineResponse =
        serde_json::from_str(json_str).map_err(|e| TencentKlineError::Decode(e.to_string()))?;
    if parsed.code != 0 {
        return Err(TencentKlineError::ApiError {
            code: parsed.code,
            msg: parsed.msg,
        });
    }
    if parsed.data.is_empty() {
        return Err(TencentKlineError::NoData);
    }

    let expected_key = instrument
        .tencent_kline_code()
        .ok_or(TencentKlineError::WrongInstrument)?;
    let Some(stock_data) = parsed.data.get(&expected_key) else {
        return Err(TencentKlineError::WrongInstrument);
    };
    let rows = if !stock_data.qfqday.is_empty() {
        &stock_data.qfqday
    } else {
        &stock_data.day
    };
    if rows.is_empty() {
        return Err(TencentKlineError::NoData);
    }

    let mut by_date: BTreeMap<NaiveDate, (f64, f64, f64, f64, f64, f64)> = BTreeMap::new();
    for row in rows {
        if row.len() < 6 {
            continue;
        }
        let Some(day_str) = row[0].as_str() else {
            continue;
        };
        let Ok(date) = NaiveDate::parse_from_str(day_str.trim(), "%Y-%m-%d") else {
            continue;
        };
        // Tencent row order: [day, open, close, high, low, volume(lots), optional amount or dividend object]
        let (Some(open), Some(close), Some(high), Some(low)) = (
            value_as_f64(&row[1]),
            value_as_f64(&row[2]),
            value_as_f64(&row[3]),
            value_as_f64(&row[4]),
        ) else {
            continue;
        };
        let vol_lots = value_as_f64(&row[5]).unwrap_or(0.0).max(0.0);
        let volume_shares = normalize_zero((vol_lots * 100.0).round_ties_even());
        // Note: row[6] may be a JSON dividend metadata object (e.g. {"nd":"2026","FHcontent":...});
        // `value_as_f64` safely ignores non-numeric objects.
        let amount = row
            .get(6)
            .and_then(value_as_f64)
            .filter(|v| *v >= 0.0)
            .unwrap_or(0.0);
        by_date.insert(date, (open, high, low, close, volume_shares, amount));
    }

    if by_date.is_empty() {
        return Err(TencentKlineError::NoData);
    }

    let mut entries: Vec<_> = by_date.into_iter().collect();
    if entries.len() > limit {
        entries = entries.split_off(entries.len() - limit);
    }

    let mut bars = Vec::with_capacity(entries.len());
    let mut prev_close: Option<f64> = None;
    for (date, (open, high, low, close, volume, amount)) in &entries {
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
        bars.push(DailyBar {
            trading_date: date.format("%Y-%m-%d").to_string(),
            open: round_ties_even(*open, instrument.price_decimals),
            high: round_ties_even(*high, instrument.price_decimals),
            low: round_ties_even(*low, instrument.price_decimals),
            close: round_ties_even(*close, instrument.price_decimals),
            volume: *volume,
            amount: round_ties_even(*amount, 2),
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
        host: Some("web.ifzq.gtimg.cn".to_string()),
        period: DAILY_PERIOD_CODE.to_string(),
        requested_adjust,
        // Tencent fallback queries `fqkline/get` with fixed `qfq`.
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

    const CAPTURED_BODY: &str =
        include_str!("../tests/fixtures/tencent-kline-sz002241-qfq-recent.txt");

    #[test]
    fn replays_captured_tencent_qfq_kline_including_dividend_metadata_row() {
        let http = client().unwrap();
        let req = build_request(&http, &SAMPLE, 800).unwrap();
        assert_eq!(
            req.url().as_str(),
            "https://web.ifzq.gtimg.cn/appstock/app/fqkline/get?_var=kline_dayqfq&param=sz002241%2Cday%2C%2C%2C800%2Cqfq"
        );
        assert_eq!(req.headers()[header::REFERER], REFERER);

        // Requesting unadjusted surfaces requestedAdjust = none, actualAdjust = qfq
        let page = parse_response(CAPTURED_BODY, &SAMPLE, Adjust::None, 50).unwrap();
        assert_eq!(page.code, "002241.SZ");
        assert_eq!(page.source, "tencent");
        assert_eq!(page.source_label, "腾讯财经");
        assert_eq!(page.requested_adjust, Adjust::None);
        assert_eq!(page.actual_adjust, Adjust::Qfq);
        assert!(!page.has_more);
        assert_eq!(page.bars.len(), 31);
        assert_eq!(page.oldest_trading_date.as_deref(), Some("2026-10-16"));
        assert_eq!(page.latest_trading_date.as_deref(), Some("2026-11-27"));

        // Verify ex-dividend row `2026-11-04` (which carries a JSON object at row[6]) parsed cleanly!
        let div_bar = page
            .bars
            .iter()
            .find(|b| b.trading_date == "2026-11-04")
            .unwrap();
        assert_eq!(div_bar.open, 22.50);
        assert_eq!(div_bar.close, 23.63);
        assert_eq!(div_bar.volume, 139_206_100.0);

        // Verify `2026-11-26` matches Phase 1A capture (`close = 21.61`, `volume = 550136 lots -> 55013600 shares`)
        let nov26 = page
            .bars
            .iter()
            .find(|b| b.trading_date == "2026-11-26")
            .unwrap();
        assert_eq!(nov26.close, 21.61);
        assert_eq!(nov26.volume, 55_013_600.0);
        assert_eq!(nov26.change_value, Some(-0.21));
        assert_eq!(nov26.change_percent, Some(-0.96));
        assert!(nov26.volume_ratio.is_some());

        // Rejects wrong instrument
        let moutai = Instrument::lookup("600519.SH").unwrap();
        assert_eq!(
            parse_response(CAPTURED_BODY, &moutai, Adjust::Qfq, 30).unwrap_err(),
            TencentKlineError::WrongInstrument
        );
    }

    #[tokio::test]
    async fn rejects_before_date_pagination_explicitly() {
        let http = client().unwrap();
        let cutoff = NaiveDate::from_ymd_opt(2026, 10, 15).unwrap();
        let err = fetch_daily_kline(&http, &SAMPLE, 30, Some(cutoff), Adjust::Qfq)
            .await
            .unwrap_err();
        assert_eq!(err, TencentKlineError::PagingUnsupported);
    }

    #[tokio::test]
    #[ignore = "makes a read-only request to Tencent K-line"]
    async fn live_tencent_daily_kline() {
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
