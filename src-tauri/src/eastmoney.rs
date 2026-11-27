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

pub const SOURCE_ID: &str = "eastmoney";
pub const SOURCE_LABEL: &str = "东方财富";

const ENDPOINT: &str = "https://push2his.eastmoney.com/api/qt/stock/kline/get";
const REFERER: &str = "https://quote.eastmoney.com";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Error, PartialEq)]
pub enum EastMoneyError {
    #[error("无效的东方财富 K 线查询参数：{0}")]
    InvalidParameter(String),
    #[error("东方财富 K 线请求超时。")]
    Timeout,
    #[error("连接东方财富 K 线接口失败（{0}）。")]
    Network(String),
    #[error("东方财富 K 线接口返回 HTTP {0}。")]
    HttpStatus(u16),
    #[error("东方财富 K 线响应解析失败（{0}）。")]
    Decode(String),
    #[error("东方财富 K 线接口返回错误（rc={rc}, code={code}）。")]
    ApiError { rc: i64, code: i64 },
    #[error("东方财富 K 线返回了错误的标的（期望 {expected}，实际 {actual}）。")]
    WrongInstrument { expected: String, actual: String },
    #[error("东方财富未返回该标的的日 K 数据。")]
    NoData,
}

#[derive(Deserialize)]
struct EastMoneyResponse {
    #[serde(default)]
    rc: i64,
    #[serde(default)]
    code: i64,
    data: Option<EastMoneyData>,
}

#[derive(Deserialize)]
struct EastMoneyData {
    #[serde(default)]
    code: String,
    market: u8,
    #[serde(default)]
    name: String,
    klines: Vec<String>,
}

pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .no_proxy()
        .http1_only()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(6))
        .retry(reqwest::retry::never())
        .build()
}

pub fn fqt_from_adjust(adjust: Adjust) -> &'static str {
    match adjust {
        Adjust::Qfq => "1",
        Adjust::Hfq => "2",
        Adjust::None => "0",
    }
}

fn build_request(
    client: &Client,
    instrument: &Instrument,
    adjust: Adjust,
    limit: usize,
    before: Option<NaiveDate>,
    timestamp_ms: u128,
) -> reqwest::Result<Request> {
    let secid = instrument.eastmoney_secid();
    let fqt = fqt_from_adjust(adjust);
    let end = before
        .map(|d| d.format("%Y%m%d").to_string())
        .unwrap_or_else(|| "20500101".to_string());
    // Request one extra bar to determine `has_more` accurately.
    let lmt = limit.saturating_add(1).min(8001).to_string();
    let ts = timestamp_ms.to_string();

    client
        .get(ENDPOINT)
        .query(&[
            ("secid", secid.as_str()),
            ("klt", DAILY_PERIOD_CODE),
            ("fqt", fqt),
            ("end", end.as_str()),
            ("lmt", lmt.as_str()),
            ("fields1", "f1,f2,f3,f4,f5,f6"),
            (
                "fields2",
                "f51,f52,f53,f54,f55,f56,f57,f58,f59,f60,f61,f116,f113,f114,f115",
            ),
            ("wbp2u", "|0|0|0|web"),
            ("_", ts.as_str()),
        ])
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::ACCEPT, "*/*")
        .header(header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .header(header::REFERER, REFERER)
        .build()
}

pub async fn fetch_daily_kline(
    client: &Client,
    instrument: &Instrument,
    limit: usize,
    before: Option<NaiveDate>,
    adjust: Adjust,
) -> Result<DailyKLinePage, EastMoneyError> {
    if limit == 0 {
        return Err(EastMoneyError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let req = build_request(client, instrument, adjust, limit, before, timestamp_ms)
        .map_err(|e| EastMoneyError::Network(e.to_string()))?;
    let resp = client.execute(req).await.map_err(|e| {
        if e.is_timeout() {
            EastMoneyError::Timeout
        } else {
            EastMoneyError::Network(e.to_string())
        }
    })?;
    if !resp.status().is_success() {
        return Err(EastMoneyError::HttpStatus(resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| EastMoneyError::Network(e.to_string()))?;
    parse_response(&bytes, instrument, adjust, limit, before)
}

pub fn parse_response(
    bytes: &[u8],
    instrument: &Instrument,
    adjust: Adjust,
    limit: usize,
    before: Option<NaiveDate>,
) -> Result<DailyKLinePage, EastMoneyError> {
    if limit == 0 {
        return Err(EastMoneyError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }
    let trimmed = bytes.trim_ascii();
    if trimmed.is_empty() {
        return Err(EastMoneyError::Decode("响应为空".into()));
    }
    if trimmed.starts_with(b"<") {
        return Err(EastMoneyError::Decode("响应为 HTML 页面而非 JSON".into()));
    }

    let parsed: EastMoneyResponse =
        serde_json::from_slice(trimmed).map_err(|e| EastMoneyError::Decode(e.to_string()))?;
    if parsed.rc != 0 || parsed.code != 0 {
        return Err(EastMoneyError::ApiError {
            rc: parsed.rc,
            code: parsed.code,
        });
    }
    let Some(data) = parsed.data else {
        return Err(EastMoneyError::NoData);
    };
    if data.code.trim().is_empty() {
        return Err(EastMoneyError::NoData);
    }
    let expected = instrument.eastmoney_secid();
    let actual = format!("{}.{}", data.market, data.code);
    if actual != expected {
        return Err(EastMoneyError::WrongInstrument { expected, actual });
    }

    let mut by_date: BTreeMap<NaiveDate, DailyBar> = BTreeMap::new();
    for line in &data.klines {
        let (date, bar) = parse_kline_row(line, instrument.price_decimals)
            .ok_or_else(|| EastMoneyError::Decode("东方财富返回了无法解析的 K 线行".into()))?;
        if before.is_some_and(|cutoff| date > cutoff) {
            return Err(EastMoneyError::Decode(
                "东方财富分页响应未按截止日期过滤".into(),
            ));
        }
        by_date.entry(date).or_insert(bar);
    }

    let name = if data.name.trim().is_empty() {
        instrument.name.to_string()
    } else {
        data.name.trim().to_string()
    };

    if by_date.is_empty() {
        if before.is_some() {
            return Ok(DailyKLinePage {
                code: instrument.ts_code(),
                name,
                source: SOURCE_ID.to_string(),
                source_label: SOURCE_LABEL.to_string(),
                host: Some("push2his.eastmoney.com".to_string()),
                period: DAILY_PERIOD_CODE.to_string(),
                requested_adjust: adjust,
                actual_adjust: adjust,
                latest_trading_date: None,
                oldest_trading_date: None,
                next_before_date: None,
                has_more: false,
                bars: Vec::new(),
            });
        }
        return Err(EastMoneyError::NoData);
    }

    let mut all_dates: Vec<(NaiveDate, DailyBar)> = by_date.into_iter().collect();
    let has_more = all_dates.len() > limit;
    if all_dates.len() > limit {
        all_dates = all_dates.split_off(all_dates.len() - limit);
    }

    let oldest_date = all_dates.first().map(|(d, _)| *d);
    let latest_date = all_dates.last().map(|(d, _)| *d);
    let mut bars: Vec<DailyBar> = all_dates.into_iter().map(|(_, b)| b).collect();
    fill_volume_ratio(&mut bars);

    let next_before_date = if has_more {
        oldest_date
            .and_then(|d| d.pred_opt())
            .map(|d| d.format("%Y-%m-%d").to_string())
    } else {
        None
    };

    Ok(DailyKLinePage {
        code: instrument.ts_code(),
        name,
        source: SOURCE_ID.to_string(),
        source_label: SOURCE_LABEL.to_string(),
        host: Some("push2his.eastmoney.com".to_string()),
        period: DAILY_PERIOD_CODE.to_string(),
        requested_adjust: adjust,
        actual_adjust: adjust,
        latest_trading_date: latest_date.map(|d| d.format("%Y-%m-%d").to_string()),
        oldest_trading_date: oldest_date.map(|d| d.format("%Y-%m-%d").to_string()),
        next_before_date,
        has_more,
        bars,
    })
}

fn parse_opt_f64(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() || s == "-" || s.eq_ignore_ascii_case("null") {
        return None;
    }
    let val: f64 = s.parse().ok()?;
    val.is_finite().then_some(val)
}

fn parse_kline_row(line: &str, price_decimals: u8) -> Option<(NaiveDate, DailyBar)> {
    let parts: Vec<&str> = line.split(',').map(str::trim).collect();
    if parts.len() < 11 {
        return None;
    }
    let date = NaiveDate::parse_from_str(parts[0], "%Y-%m-%d").ok()?;
    let open = parse_opt_f64(parts[1])?;
    let close = parse_opt_f64(parts[2])?;
    let high = parse_opt_f64(parts[3])?;
    let low = parse_opt_f64(parts[4])?;
    // Eastmoney daily volume (`f56`) is reported in lots (手 = 100 shares); normalize to shares (股).
    let vol_lots = parse_opt_f64(parts[5]).unwrap_or(0.0).max(0.0);
    let volume = normalize_zero((vol_lots * 100.0).round_ties_even());
    let amount = round_ties_even(parse_opt_f64(parts[6]).unwrap_or(0.0).max(0.0), 2);
    let amplitude = parse_opt_f64(parts[7]).map(|v| round_ties_even(v, 2));
    let change_percent = parse_opt_f64(parts[8]).map(|v| round_ties_even(v, 2));
    let change_value = parse_opt_f64(parts[9]).map(|v| round_ties_even(v, price_decimals));
    let turnover_rate = parse_opt_f64(parts[10])
        .filter(|&v| v > 0.0 && v <= 1000.0)
        .map(|v| round_ties_even(v, 2));

    Some((
        date,
        DailyBar {
            trading_date: date.format("%Y-%m-%d").to_string(),
            open: round_ties_even(open, price_decimals),
            high: round_ties_even(high, price_decimals),
            low: round_ties_even(low, price_decimals),
            close: round_ties_even(close, price_decimals),
            volume,
            amount,
            turnover_rate,
            change_value,
            change_percent,
            amplitude,
            volume_ratio: None,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::SAMPLE;

    const SAMPLE_JSON: &[u8] = include_bytes!("../tests/fixtures/eastmoney-sz002241-sample.json");

    #[test]
    fn builds_legacy_eastmoney_request_params_and_fqt_mapping() {
        let http = client().unwrap();
        let moutai = Instrument::lookup("600519.SH").unwrap();

        let req_qfq = build_request(&http, &SAMPLE, Adjust::Qfq, 800, None, 1764200000000).unwrap();
        let url_qfq = req_qfq.url().as_str();
        assert!(url_qfq.starts_with(ENDPOINT));
        assert!(url_qfq.contains("secid=0.002241"));
        assert!(url_qfq.contains("klt=101"));
        assert!(url_qfq.contains("fqt=1"));
        assert!(url_qfq.contains("end=20500101"));
        assert!(url_qfq.contains("lmt=801"));
        assert_eq!(req_qfq.headers()[header::REFERER], REFERER);

        let cutoff = NaiveDate::from_ymd_opt(2023, 8, 7).unwrap();
        let req_hfq = build_request(
            &http,
            &moutai,
            Adjust::Hfq,
            400,
            Some(cutoff),
            1764200000001,
        )
        .unwrap();
        let url_hfq = req_hfq.url().as_str();
        assert!(url_hfq.contains("secid=1.600519"));
        assert!(url_hfq.contains("fqt=2"));
        assert!(url_hfq.contains("end=20230807"));
        assert!(url_hfq.contains("lmt=401"));

        assert_eq!(fqt_from_adjust(Adjust::None), "0");
    }

    #[test]
    fn parses_eastmoney_fixture_normalizes_volume_and_handles_paging_and_errors() {
        // Limit 6 with 7 bars in fixture -> trims oldest, sets has_more = true
        let page = parse_response(SAMPLE_JSON, &SAMPLE, Adjust::Qfq, 6, None).unwrap();
        assert_eq!(page.code, "002241.SZ");
        assert_eq!(page.name, "歌尔股份");
        assert_eq!(page.source, "eastmoney");
        assert_eq!(page.source_label, "东方财富");
        assert_eq!(page.requested_adjust, Adjust::Qfq);
        assert_eq!(page.actual_adjust, Adjust::Qfq);
        assert_eq!(page.bars.len(), 6);
        assert!(page.has_more);
        assert_eq!(page.oldest_trading_date.as_deref(), Some("2026-11-19"));
        assert_eq!(page.latest_trading_date.as_deref(), Some("2026-11-26"));
        assert_eq!(page.next_before_date.as_deref(), Some("2026-11-18"));

        let last = page.bars.last().unwrap();
        assert_eq!(last.trading_date, "2026-11-26");
        assert_eq!(last.close, 21.61);
        assert_eq!(last.volume, 55_013_600.0); // 550136 lots -> shares
        assert_eq!(last.amount, 1_194_571_392.0);
        assert_eq!(last.change_value, Some(-0.21));
        assert_eq!(last.change_percent, Some(-0.96));
        assert_eq!(last.turnover_rate, Some(1.74));
        assert!(last.volume_ratio.is_some());

        // Authoritative clean exhaustion: server confirms matching symbol and empty klines
        let old_cutoff = NaiveDate::from_ymd_opt(2008, 5, 1).unwrap();
        let exhausted = parse_response(
            r#"{"rc":0,"code":0,"data":{"code":"002241","market":0,"name":"歌尔股份","klines":[]}}"#
                .as_bytes(),
            &SAMPLE,
            Adjust::None,
            400,
            Some(old_cutoff),
        )
        .unwrap();
        assert!(exhausted.bars.is_empty());
        assert!(!exhausted.has_more);
        assert_eq!(exhausted.actual_adjust, Adjust::None);

        // Bad paged responses MUST return Err (NOT clean exhaustion) so KlineRouter falls back to `tdx`:
        // 1) Server ignored `end` and returned only newer dates
        assert!(matches!(
            parse_response(SAMPLE_JSON, &SAMPLE, Adjust::Qfq, 400, Some(old_cutoff)),
            Err(EastMoneyError::Decode(_))
        ));
        // 2) Malformed kline rows
        assert!(matches!(
            parse_response(
                r#"{"rc":0,"code":0,"data":{"code":"002241","market":0,"name":"歌尔股份","klines":["corrupted,row"]}}"#
                    .as_bytes(),
                &SAMPLE,
                Adjust::Qfq,
                400,
                Some(old_cutoff),
            ),
            Err(EastMoneyError::Decode(_))
        ));
        // 3) Missing code with empty klines (soft-blocked shell response)
        assert!(matches!(
            parse_response(
                br#"{"rc":0,"code":0,"data":{"code":"","market":0,"name":"","klines":[]}}"#,
                &SAMPLE,
                Adjust::Qfq,
                400,
                Some(old_cutoff),
            ),
            Err(EastMoneyError::NoData)
        ));

        // Missing klines and a different market cannot establish clean exhaustion.
        assert!(matches!(
            parse_response(
                br#"{"rc":0,"data":{"code":"002241","market":0}}"#,
                &SAMPLE,
                Adjust::Qfq,
                400,
                Some(old_cutoff),
            ),
            Err(EastMoneyError::Decode(_))
        ));
        assert_eq!(
            parse_response(
                br#"{"rc":0,"data":{"code":"002241","market":1,"klines":[]}}"#,
                &SAMPLE,
                Adjust::Qfq,
                400,
                Some(old_cutoff),
            ),
            Err(EastMoneyError::WrongInstrument {
                expected: "0.002241".into(),
                actual: "1.002241".into()
            }),
        );

        // Wrong instrument code rejected
        let moutai = Instrument::lookup("600519.SH").unwrap();
        assert!(matches!(
            parse_response(SAMPLE_JSON, &moutai, Adjust::Qfq, 10, None),
            Err(EastMoneyError::WrongInstrument { .. })
        ));

        // Non-zero rc rejected
        assert!(matches!(
            parse_response(
                br#"{"rc":102,"code":0,"data":null}"#,
                &SAMPLE,
                Adjust::Qfq,
                10,
                None
            ),
            Err(EastMoneyError::ApiError { rc: 102, .. })
        ));

        // HTML bot/error page rejected
        assert!(matches!(
            parse_response(b"<html>blocked</html>", &SAMPLE, Adjust::Qfq, 10, None),
            Err(EastMoneyError::Decode(_))
        ));
    }

    #[tokio::test]
    #[ignore = "makes a read-only request to Eastmoney"]
    async fn live_eastmoney_daily_kline() {
        let http = client().unwrap();
        let page = fetch_daily_kline(&http, &SAMPLE, 20, None, Adjust::Qfq)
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
