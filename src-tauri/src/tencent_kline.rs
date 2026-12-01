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
    kline::{KlineCutoff, KlinePeriod},
    tdx_mac::{
        Adjust, DailyBar, DailyKLinePage, fill_volume_ratio, normalize_zero, round_ties_even,
    },
};

pub const SOURCE_ID: &str = "tencent";
pub const SOURCE_LABEL: &str = "腾讯财经";

const ENDPOINT: &str = "https://web.ifzq.gtimg.cn/appstock/app/fqkline/get";
const REFERER: &str = "https://gu.qq.com";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MAX_LIMIT: usize = 800;

#[derive(Debug, Error, PartialEq)]
pub enum TencentKlineError {
    #[error("无效的腾讯 K 线查询参数：{0}")]
    InvalidParameter(String),
    #[error("腾讯 K 线仅支持日 K / 周 K / 月 K（不支持周期「{0}」）。")]
    UnsupportedPeriod(String),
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
    #[error("腾讯财经未返回该标的的 K 线数据。")]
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
    day: Option<Vec<Vec<Value>>>,
    #[serde(default)]
    qt: Value,
    #[serde(default)]
    qfqweek: Vec<Vec<Value>>,
    #[serde(default)]
    week: Vec<Vec<Value>>,
    #[serde(default)]
    qfqmonth: Vec<Vec<Value>>,
    #[serde(default)]
    month: Vec<Vec<Value>>,
}

pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(8))
        .retry(reqwest::retry::never())
        .build()
}

fn tencent_period_name(period: KlinePeriod) -> Result<&'static str, TencentKlineError> {
    match period {
        KlinePeriod::Day => Ok("day"),
        KlinePeriod::Week => Ok("week"),
        KlinePeriod::Month => Ok("month"),
        other => Err(TencentKlineError::UnsupportedPeriod(
            other.code().to_string(),
        )),
    }
}

fn build_request(
    client: &Client,
    instrument: &Instrument,
    period: KlinePeriod,
    limit: usize,
) -> Result<Request, TencentKlineError> {
    let period_name = tencent_period_name(period)?;
    let clamped = limit.clamp(1, MAX_LIMIT);
    let tx_code = instrument.tencent_kline_code().ok_or_else(|| {
        TencentKlineError::InvalidParameter("腾讯 A 股 K 线仅支持沪深北交所标的。".into())
    })?;
    let var_name = format!("kline_{period_name}qfq");
    let param = format!("{tx_code},{period_name},,,{clamped},qfq");
    client
        .get(ENDPOINT)
        .query(&[("_var", var_name.as_str()), ("param", param.as_str())])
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
) -> Result<DailyKLinePage, TencentKlineError> {
    if before.is_some() {
        return Err(TencentKlineError::PagingUnsupported);
    }
    if limit == 0 {
        return Err(TencentKlineError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }
    let req = build_request(client, instrument, period, limit)?;
    let text = request_body(client, req).await?;
    parse_response_for_period(&text, instrument, period, requested_adjust, limit)
}

async fn request_body(client: &Client, req: Request) -> Result<String, TencentKlineError> {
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
    resp.text()
        .await
        .map_err(|e| TencentKlineError::Network(e.to_string()))
}

fn legacy_close_request(
    client: &Client,
    code: &str,
    limit: usize,
) -> Result<Request, TencentKlineError> {
    client
        .get(ENDPOINT)
        .query(&[("param", format!("{code},day,,,{limit},qfq"))])
        .header(header::USER_AGENT, USER_AGENT)
        .build()
        .map_err(|e| TencentKlineError::Network(e.to_string()))
}

pub(crate) async fn fetch_legacy_close(
    client: &Client,
    instrument: &Instrument,
    day: NaiveDate,
    today: NaiveDate,
) -> Result<Option<f64>, TencentKlineError> {
    let lookback = ((today - day).num_days() + 10).clamp(30, 1000) as usize;
    let codes: Vec<String> = match instrument.market.as_ref() {
        "HK" => vec![format!("hk{}", instrument.symbol)],
        "US" => crate::tencent::tencent_minute_candidates(instrument)
            .into_iter()
            .map(|(_, code)| code)
            .collect(),
        _ => instrument.tencent_kline_code().into_iter().collect(),
    };
    for code in codes {
        let req = legacy_close_request(client, &code, lookback)?;
        let text = request_body(client, req).await?;
        match parse_legacy_close(&text, &code, day) {
            found @ Ok(Some(_)) => return found,
            Ok(None) | Err(TencentKlineError::WrongInstrument) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

fn parse_legacy_close(
    body: &str,
    code: &str,
    day: NaiveDate,
) -> Result<Option<f64>, TencentKlineError> {
    let response: TencentKlineResponse =
        serde_json::from_str(body).map_err(|e| TencentKlineError::Decode(e.to_string()))?;
    if response.code != 0 {
        return Err(TencentKlineError::ApiError {
            code: response.code,
            msg: response.msg,
        });
    }
    let data = response
        .data
        .get(code)
        .ok_or(TencentKlineError::WrongInstrument)?;
    // Tencent can echo a wrong US exchange code while returning a one-row quote for the real listing.
    if let Some(requested) = code.strip_prefix("us")
        && let Some(actual) = data.qt[code].get(2).and_then(Value::as_str)
        && !actual.eq_ignore_ascii_case(requested)
    {
        return Err(TencentKlineError::WrongInstrument);
    }
    let rows = data.day.as_ref().unwrap_or(&data.qfqday);
    let day = day.to_string();
    Ok(rows.iter().find_map(|row| {
        if row.first()?.as_str()? != day {
            return None;
        }
        value_as_f64(row.get(2)?).filter(|price| *price > 0.0)
    }))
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
    parse_response_for_period(body, instrument, KlinePeriod::Day, requested_adjust, limit)
}

pub fn parse_response_for_period(
    body: &str,
    instrument: &Instrument,
    period: KlinePeriod,
    requested_adjust: Adjust,
    limit: usize,
) -> Result<DailyKLinePage, TencentKlineError> {
    if limit == 0 {
        return Err(TencentKlineError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }
    let period_name = tencent_period_name(period)?;
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(TencentKlineError::NoData);
    }
    let prefix = format!("kline_{period_name}qfq=");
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
    let rows: &[Vec<Value>] = match period {
        KlinePeriod::Day => {
            if !stock_data.qfqday.is_empty() {
                &stock_data.qfqday
            } else {
                stock_data.day.as_deref().unwrap_or_default()
            }
        }
        KlinePeriod::Week => {
            if !stock_data.qfqweek.is_empty() {
                &stock_data.qfqweek
            } else {
                &stock_data.week
            }
        }
        KlinePeriod::Month => {
            if !stock_data.qfqmonth.is_empty() {
                &stock_data.qfqmonth
            } else {
                &stock_data.month
            }
        }
        _ => {
            return Err(TencentKlineError::UnsupportedPeriod(
                period.code().to_string(),
            ));
        }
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
        instrument_key: instrument.storage_key(),
        name: instrument.name.to_string(),
        source: SOURCE_ID.to_string(),
        source_label: SOURCE_LABEL.to_string(),
        host: Some("web.ifzq.gtimg.cn".to_string()),
        period: period.code().to_string(),
        bar_time_format: "date".to_string(),
        volume_unit: "股".to_string(),
        price_decimals: instrument.price_decimals,
        timezone: instrument.timezone.to_string(),
        synthetic: false,
        requested_adjust,
        actual_adjust: Adjust::Qfq,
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

    const CAPTURED_BODY: &str =
        include_str!("../tests/fixtures/tencent-kline-sz002241-qfq-recent.txt");

    #[test]
    fn replays_captured_tencent_qfq_kline_and_supports_week_month() {
        let http = client().unwrap();
        let req = build_request(&http, &SAMPLE, KlinePeriod::Day, 800).unwrap();
        assert_eq!(
            req.url().as_str(),
            "https://web.ifzq.gtimg.cn/appstock/app/fqkline/get?_var=kline_dayqfq&param=sz002241%2Cday%2C%2C%2C800%2Cqfq"
        );
        assert_eq!(req.headers()[header::REFERER], REFERER);

        let req_week = build_request(&http, &SAMPLE, KlinePeriod::Week, 200).unwrap();
        assert!(req_week.url().as_str().contains("_var=kline_weekqfq"));
        assert!(matches!(
            build_request(&http, &SAMPLE, KlinePeriod::Min5, 100),
            Err(TencentKlineError::UnsupportedPeriod(_))
        ));

        let page = parse_response(CAPTURED_BODY, &SAMPLE, Adjust::None, 50).unwrap();
        assert_eq!(page.code, "002241.SZ");
        assert_eq!(page.instrument_key, "SZ:stock:002241");
        assert_eq!(page.requested_adjust, Adjust::None);
        assert_eq!(page.actual_adjust, Adjust::Qfq);
        assert_eq!(page.bars.len(), 31);

        let week_body = r#"kline_weekqfq={"code":0,"msg":"","data":{"sz002241":{"qfqweek":[["2026-11-27","22.00","23.18","23.50","21.20","4394407"]]}}}"#;
        let week_page =
            parse_response_for_period(week_body, &SAMPLE, KlinePeriod::Week, Adjust::Qfq, 10)
                .unwrap();
        assert_eq!(week_page.period, "102");
        assert_eq!(week_page.bars[0].close, 23.18);

        let moutai = Instrument::lookup("600519.SH").unwrap();
        assert_eq!(
            parse_response(CAPTURED_BODY, &moutai, Adjust::Qfq, 30).unwrap_err(),
            TencentKlineError::WrongInstrument
        );
    }

    #[test]
    fn legacy_journal_close_preserves_source_precedence_and_matches_exact_day() {
        let http = client().unwrap();
        let req = legacy_close_request(&http, "sz000001", 1000).unwrap();
        assert_eq!(
            req.url().as_str(),
            "https://web.ifzq.gtimg.cn/appstock/app/fqkline/get?param=sz000001%2Cday%2C%2C%2C1000%2Cqfq"
        );
        let day = "2026-11-27".parse().unwrap();
        let both = r#"{"data":{"sz000001":{"day":[["2026-11-27","12","13"]],"qfqday":[["2026-11-27","10","11"]]}}}"#;
        let qfq = r#"{"data":{"sz000001":{"qfqday":[["2026-11-27","10","11"],["2026-11-30","11","12"]]}}}"#;
        assert_eq!(
            parse_legacy_close(both, "sz000001", day).unwrap(),
            Some(13.0)
        );
        assert_eq!(
            parse_legacy_close(qfq, "sz000001", day).unwrap(),
            Some(11.0)
        );
        assert_eq!(
            parse_legacy_close(qfq, "sz000001", day.succ_opt().unwrap()).unwrap(),
            None
        );
        assert_eq!(
            parse_legacy_close(qfq, "sz002202", day),
            Err(TencentKlineError::WrongInstrument)
        );
        let wrong_exchange = r#"{"data":{"usIBM.OQ":{"day":[["2026-11-27","10","11"]],"qt":{"usIBM.OQ":["real","IBM","IBM.N"]}}}}"#;
        assert_eq!(
            parse_legacy_close(wrong_exchange, "usIBM.OQ", day),
            Err(TencentKlineError::WrongInstrument)
        );
    }

    #[tokio::test]
    #[ignore = "read-only Tencent journal close requests"]
    async fn live_legacy_journal_closes() {
        let http = client().unwrap();
        let day = "2026-11-30".parse().unwrap();
        for symbol in ["000001.SZ", "02202.HK", "AAPL.US", "IBM.US"] {
            let instrument = Instrument::lookup(symbol).unwrap();
            let close = fetch_legacy_close(
                &http,
                &instrument,
                day,
                crate::alerts::beijing_now().date_naive(),
            )
            .await
            .unwrap();
            assert!(
                close.is_some_and(|price| price > 0.0),
                "{symbol}: {close:?}"
            );
        }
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
