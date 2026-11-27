use std::{
    collections::BTreeMap,
    future::Future,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::{NaiveDate, NaiveDateTime};
use reqwest::{Client, Request, header};
use serde::Deserialize;
use thiserror::Error;

use crate::{
    instrument::Instrument,
    kline::{
        KlineCutoff, KlinePeriod, KlineWindow, detect_price_decimals, format_bar_time,
        paginate_bars, parse_bar_timestamp,
    },
    tdx_mac::{Adjust, DailyBar, DailyKLinePage, normalize_zero, round_ties_even},
};

pub const SOURCE_ID: &str = "eastmoney";
pub const SOURCE_LABEL: &str = "东方财富";

const ENDPOINT: &str = "https://push2his.eastmoney.com/api/qt/stock/kline/get";
pub const TRENDS2_HOSTS: [&str; 2] = [
    "https://push2his.eastmoney.com",
    "https://push2delay.eastmoney.com",
];
static TRENDS2_HOST_IDX: AtomicUsize = AtomicUsize::new(0);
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
    #[error("东方财富未返回该标的的 K 线数据。")]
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
    market: u16,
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

/// Resolves EastMoney native `klt` parameter and aggregation factor.
/// EastMoney natively supports `1, 5, 15, 30, 60, 120, 101, 102, 103, 104, 105, 106`;
/// only `10` (10-min) aggregates `1m * 10`.
fn eastmoney_period_plan(period: KlinePeriod) -> (KlinePeriod, &'static str, usize) {
    match period {
        KlinePeriod::Min10 => (KlinePeriod::Min1, "1", 10),
        other => (other, other.code(), 1),
    }
}

fn request_bar_count(limit: usize, factor: usize) -> usize {
    limit.saturating_add(1).saturating_mul(factor).min(8001)
}

fn build_request_for_secid(
    client: &Client,
    secid: &str,
    period: KlinePeriod,
    adjust: Adjust,
    limit: usize,
    before: Option<KlineCutoff>,
    timestamp_ms: u128,
) -> reqwest::Result<Request> {
    let (_, klt, agg_factor) = eastmoney_period_plan(period);
    let fqt = if period.is_minute() {
        "0"
    } else {
        fqt_from_adjust(adjust)
    };
    let end = before
        .map(|cut| cut.eastmoney_end_param())
        .unwrap_or_else(|| "20500101".to_string());
    // Request one extra bar (scaled by aggregation factor) to determine `has_more` accurately.
    let lmt = request_bar_count(limit, agg_factor).to_string();
    let ts = timestamp_ms.to_string();

    client
        .get(ENDPOINT)
        .query(&[
            ("secid", secid),
            ("klt", klt),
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
    fetch_kline(
        client,
        instrument,
        KlinePeriod::Day,
        limit,
        before.map(KlineCutoff::Date),
        adjust,
    )
    .await
}

pub async fn fetch_kline(
    client: &Client,
    instrument: &Instrument,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
) -> Result<DailyKLinePage, EastMoneyError> {
    if limit == 0 {
        return Err(EastMoneyError::InvalidParameter(
            "请求条数必须大于 0。".into(),
        ));
    }

    let candidates = instrument.eastmoney_secid_candidates();
    let mut last_err: Option<EastMoneyError> = None;

    for secid in candidates {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let req =
            build_request_for_secid(client, &secid, period, adjust, limit, before, timestamp_ms)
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

        match parse_response_for_secid(&bytes, instrument, &secid, period, adjust, limit, before) {
            Ok(page) => return Ok(page),
            Err(err @ EastMoneyError::NoData) => {
                // For US equities, cleanly probe next exchange secid (105 -> 106 -> 107) only on NoData.
                last_err = Some(err);
                continue;
            }
            Err(err) => return Err(err),
        }
    }

    Err(last_err.unwrap_or(EastMoneyError::NoData))
}

pub fn parse_response(
    bytes: &[u8],
    instrument: &Instrument,
    adjust: Adjust,
    limit: usize,
    before: Option<NaiveDate>,
) -> Result<DailyKLinePage, EastMoneyError> {
    parse_response_for_secid(
        bytes,
        instrument,
        &instrument.eastmoney_secid(),
        KlinePeriod::Day,
        adjust,
        limit,
        before.map(KlineCutoff::Date),
    )
}

pub fn parse_response_for_secid(
    bytes: &[u8],
    instrument: &Instrument,
    expected_secid: &str,
    period: KlinePeriod,
    adjust: Adjust,
    limit: usize,
    before: Option<KlineCutoff>,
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
    let actual = format!("{}.{}", data.market, data.code.trim());
    if !actual.eq_ignore_ascii_case(expected_secid) {
        return Err(EastMoneyError::WrongInstrument {
            expected: expected_secid.to_string(),
            actual,
        });
    }

    let (base_period, _, agg_factor) = eastmoney_period_plan(period);
    let actual_adjust = if period.is_minute() {
        Adjust::None
    } else {
        adjust
    };

    // EastMoney A-share (`SH/SZ/BJ`) f56 is in lots -> normalize to shares (`股`).
    // HK/US f56 is already in shares (`股`); CSI is in lots (`手`); GLOBAL has no volume unit.
    let (vol_scale, volume_unit) = match instrument.market.as_ref() {
        "SH" | "SZ" | "BJ" => (100.0, "股"),
        "HK" | "US" => (1.0, "股"),
        "CSI" => (1.0, "手"),
        "GLOBAL" => (1.0, ""),
        _ => (100.0, "股"),
    };

    let mut raw_rows: Vec<EastMoneyRawRow> = Vec::with_capacity(data.klines.len());
    for line in &data.klines {
        let row = parse_raw_kline_row(line, base_period)
            .ok_or_else(|| EastMoneyError::Decode("东方财富返回了无法解析的 K 线行".into()))?;
        if before.is_some_and(|cutoff| !cutoff.matches_datetime(row.0)) {
            return Err(EastMoneyError::Decode(
                "东方财富分页响应未按截止时间过滤".into(),
            ));
        }
        raw_rows.push(row);
    }

    let name = if data.name.trim().is_empty() {
        instrument.name.to_string()
    } else {
        data.name.trim().to_string()
    };

    let price_decimals = detect_price_decimals(
        instrument.price_decimals,
        instrument.market.as_ref(),
        raw_rows.iter().flat_map(|r| [r.1, r.2, r.3, r.4]),
    );

    if raw_rows.is_empty() {
        if before.is_some() {
            return Ok(DailyKLinePage {
                code: instrument.ts_code(),
                instrument_key: instrument.storage_key(),
                name,
                source: SOURCE_ID.to_string(),
                source_label: SOURCE_LABEL.to_string(),
                host: Some("push2his.eastmoney.com".to_string()),
                period: period.code().to_string(),
                bar_time_format: period.bar_time_format().to_string(),
                volume_unit: volume_unit.to_string(),
                price_decimals,
                timezone: instrument.timezone.to_string(),
                synthetic: false,
                requested_adjust: adjust,
                actual_adjust,
                latest_trading_date: None,
                oldest_trading_date: None,
                next_before_date: None,
                next_before_cursor: None,
                has_more: false,
                bars: Vec::new(),
            });
        }
        return Err(EastMoneyError::NoData);
    }

    let source_exhausted = raw_rows.len() < request_bar_count(limit, agg_factor);
    let mut by_dt: BTreeMap<NaiveDateTime, DailyBar> = BTreeMap::new();
    for (dt, open, close, high, low, raw_vol, raw_amt, amp, chg_pct, chg_val, turn) in raw_rows {
        let volume = normalize_zero((raw_vol * vol_scale).round_ties_even());
        let bar = DailyBar {
            trading_date: format_bar_time(dt, base_period),
            open: round_ties_even(open, price_decimals),
            high: round_ties_even(high, price_decimals),
            low: round_ties_even(low, price_decimals),
            close: round_ties_even(close, price_decimals),
            volume,
            amount: round_ties_even(raw_amt, 2),
            turnover_rate: turn
                .filter(|&v| v > 0.0 && v <= 1000.0)
                .map(|v| round_ties_even(v, 2)),
            change_value: chg_val.map(|v| round_ties_even(v, price_decimals)),
            change_percent: chg_pct.map(|v| round_ties_even(v, 2)),
            amplitude: amp.map(|v| round_ties_even(v, 2)),
            volume_ratio: None,
        };
        by_dt.entry(dt).or_insert(bar);
    }

    let KlineWindow {
        bars,
        oldest: oldest_dt,
        latest: latest_dt,
        next_cursor,
    } = paginate_bars(
        by_dt.into_iter().collect(),
        period,
        agg_factor,
        price_decimals,
        limit,
        before,
        source_exhausted,
    );
    let has_more = next_cursor.is_some();

    Ok(DailyKLinePage {
        code: instrument.ts_code(),
        instrument_key: instrument.storage_key(),
        name,
        source: SOURCE_ID.to_string(),
        source_label: SOURCE_LABEL.to_string(),
        host: Some("push2his.eastmoney.com".to_string()),
        period: period.code().to_string(),
        bar_time_format: period.bar_time_format().to_string(),
        volume_unit: volume_unit.to_string(),
        price_decimals,
        timezone: instrument.timezone.to_string(),
        synthetic: false,
        requested_adjust: adjust,
        actual_adjust,
        latest_trading_date: latest_dt.map(|dt| format_bar_time(dt, period)),
        oldest_trading_date: oldest_dt.map(|dt| format_bar_time(dt, period)),
        next_before_date: next_cursor.clone(),
        next_before_cursor: next_cursor,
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

type EastMoneyRawRow = (
    NaiveDateTime,
    f64,
    f64,
    f64,
    f64,
    f64,
    f64,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
);

fn parse_raw_kline_row(line: &str, period: KlinePeriod) -> Option<EastMoneyRawRow> {
    let parts: Vec<&str> = line.split(',').map(str::trim).collect();
    if parts.len() < 11 {
        return None;
    }
    let dt = parse_bar_timestamp(parts[0], period)?;
    let open = parse_opt_f64(parts[1])?;
    let close = parse_opt_f64(parts[2])?;
    let high = parse_opt_f64(parts[3])?;
    let low = parse_opt_f64(parts[4])?;
    let volume = parse_opt_f64(parts[5]).unwrap_or(0.0).max(0.0);
    let amount = parse_opt_f64(parts[6]).unwrap_or(0.0).max(0.0);
    let amplitude = parse_opt_f64(parts[7]);
    let change_percent = parse_opt_f64(parts[8]);
    let change_value = parse_opt_f64(parts[9]);
    let turnover_rate = parse_opt_f64(parts[10]);

    Some((
        dt,
        open,
        close,
        high,
        low,
        volume,
        amount,
        amplitude,
        change_percent,
        change_value,
        turnover_rate,
    ))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trends2Point {
    pub date: String,
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub volume: u64,
    pub amount: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trends2Reply {
    pub code: String,
    pub name: String,
    pub pre_close: f64,
    pub points: Vec<Trends2Point>,
}

#[derive(Deserialize)]
struct Trends2Response {
    #[serde(default)]
    rc: i64,
    #[serde(default)]
    code: i64,
    data: Option<Trends2Data>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Trends2Data {
    #[serde(default)]
    code: String,
    #[serde(default)]
    market: u16,
    #[serde(default)]
    name: String,
    #[serde(default)]
    pre_close: Option<f64>,
    #[serde(default)]
    pre_price: Option<f64>,
    #[serde(default)]
    trends: Vec<String>,
}

pub fn build_trends2_url(host: &str, secid: &str, ndays: u8, timestamp_ms: u128) -> String {
    let base = host.trim_end_matches('/');
    let clamped_days = ndays.clamp(1, 5);
    format!(
        "{base}/api/qt/stock/trends2/get?secid={secid}&fields1=f1,f2,f3,f4,f5,f6,f7,f8,f9,f10,f11,f12,f13&fields2=f51,f52,f53,f54,f55,f56,f57,f58&iscr=0&ndays={clamped_days}&_={timestamp_ms}"
    )
}

pub fn parse_trends2_response(
    bytes: &[u8],
    instrument: &Instrument,
    expected_secid: &str,
) -> Result<Trends2Reply, EastMoneyError> {
    let trimmed = bytes.trim_ascii();
    if trimmed.is_empty() {
        return Err(EastMoneyError::Decode("分时响应为空".into()));
    }
    if trimmed.starts_with(b"<") {
        return Err(EastMoneyError::Decode(
            "分时响应为 HTML 页面而非 JSON".into(),
        ));
    }
    let parsed: Trends2Response =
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
    let actual = format!("{}.{}", data.market, data.code.trim());
    if !actual.eq_ignore_ascii_case(expected_secid) {
        return Err(EastMoneyError::WrongInstrument {
            expected: expected_secid.to_string(),
            actual,
        });
    }

    let pre_close = data
        .pre_close
        .filter(|v| v.is_finite() && *v > 0.0)
        .or_else(|| data.pre_price.filter(|v| v.is_finite() && *v > 0.0))
        .unwrap_or(0.0);

    let mut points = Vec::with_capacity(data.trends.len());
    for line in &data.trends {
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() < 8 {
            continue;
        }
        let Some((date_part, time_part)) = parts[0].split_once(' ') else {
            continue;
        };
        let Some(price) = parse_opt_f64(parts[2]).filter(|v| *v > 0.0) else {
            continue;
        };
        let volume = parse_opt_f64(parts[5]).unwrap_or(0.0).max(0.0).round() as u64;
        let amount = parse_opt_f64(parts[6]).unwrap_or(0.0).max(0.0);
        let avg = parse_opt_f64(parts[7])
            .filter(|v| *v > 0.0)
            .unwrap_or(price);

        points.push(Trends2Point {
            date: date_part.to_string(),
            time: time_part.chars().take(5).collect(),
            price,
            avg,
            volume,
            amount,
        });
    }
    if points.is_empty() {
        return Err(EastMoneyError::NoData);
    }

    let name = if data.name.trim().is_empty() {
        instrument.name.to_string()
    } else {
        data.name.trim().to_string()
    };

    Ok(Trends2Reply {
        code: instrument.ts_code(),
        name,
        pre_close,
        points,
    })
}

/// Sticky host failover for EastMoney `trends2` (`push2his` <-> `push2delay`, up to 2 attempts per host).
/// On success, persists the winning host index into `host_idx` so subsequent calls stick to the working host.
pub async fn fetch_trends2_bytes_with<F, Fut>(
    hosts: &[&str],
    host_idx: &AtomicUsize,
    secid: &str,
    ndays: u8,
    mut fetch_url: F,
) -> Result<(Vec<u8>, String), EastMoneyError>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, EastMoneyError>>,
{
    if hosts.is_empty() {
        return Err(EastMoneyError::Network("未配置东方财富分时主机。".into()));
    }
    let start_idx = host_idx.load(Ordering::Relaxed) % hosts.len();
    let mut last_err: Option<EastMoneyError> = None;

    for offset in 0..hosts.len() {
        let idx = (start_idx + offset) % hosts.len();
        let host = hosts[idx];
        for _attempt in 0..2 {
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let url = build_trends2_url(host, secid, ndays, ts);
            match fetch_url(url).await {
                Ok(bytes) => {
                    host_idx.store(idx, Ordering::Relaxed);
                    let host_label = host
                        .trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .to_string();
                    return Ok((bytes, host_label));
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }
    }

    Err(last_err.unwrap_or(EastMoneyError::NoData))
}

pub async fn fetch_trends2(
    client: &Client,
    instrument: &Instrument,
    ndays: u8,
) -> Result<(Trends2Reply, String), EastMoneyError> {
    let candidates = instrument.eastmoney_secid_candidates();
    let mut last_err: Option<EastMoneyError> = None;

    for secid in candidates {
        let fetch_res =
            fetch_trends2_bytes_with(&TRENDS2_HOSTS, &TRENDS2_HOST_IDX, &secid, ndays, |url| {
                let client = client.clone();
                async move {
                    let resp = client
                        .get(&url)
                        .header(header::USER_AGENT, USER_AGENT)
                        .header(header::ACCEPT, "*/*")
                        .header(header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
                        .header(header::REFERER, REFERER)
                        .send()
                        .await
                        .map_err(|e| {
                            if e.is_timeout() {
                                EastMoneyError::Timeout
                            } else {
                                EastMoneyError::Network(e.to_string())
                            }
                        })?;
                    if !resp.status().is_success() {
                        return Err(EastMoneyError::HttpStatus(resp.status().as_u16()));
                    }
                    resp.bytes()
                        .await
                        .map(|b| b.to_vec())
                        .map_err(|e| EastMoneyError::Network(e.to_string()))
                }
            })
            .await;

        let (bytes, host) = match fetch_res {
            Ok(pair) => pair,
            Err(err) => {
                last_err = Some(err);
                continue;
            }
        };

        match parse_trends2_response(&bytes, instrument, &secid) {
            Ok(reply) => return Ok((reply, host)),
            Err(err @ EastMoneyError::NoData) => {
                last_err = Some(err);
                continue;
            }
            Err(err) => return Err(err),
        }
    }

    Err(last_err.unwrap_or(EastMoneyError::NoData))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::SAMPLE;

    const SAMPLE_JSON: &[u8] = include_bytes!("../tests/fixtures/eastmoney-sz002241-sample.json");

    #[test]
    fn builds_legacy_eastmoney_request_params_across_markets_and_periods() {
        let http = client().unwrap();
        let moutai = Instrument::lookup("600519.SH").unwrap();
        let hk = Instrument::lookup("00700.HK").unwrap();
        let global = Instrument::lookup("100.NDX").unwrap();

        let req_qfq = build_request_for_secid(
            &http,
            &SAMPLE.eastmoney_secid(),
            KlinePeriod::Day,
            Adjust::Qfq,
            800,
            None,
            1764200000000,
        )
        .unwrap();
        let url_qfq = req_qfq.url().as_str();
        assert!(url_qfq.starts_with(ENDPOINT));
        assert!(url_qfq.contains("secid=0.002241"));
        assert!(url_qfq.contains("klt=101"));
        assert!(url_qfq.contains("fqt=1"));
        assert!(url_qfq.contains("end=20500101"));
        assert!(url_qfq.contains("lmt=801"));
        assert_eq!(req_qfq.headers()[header::REFERER], REFERER);

        let cutoff = KlineCutoff::Date(NaiveDate::from_ymd_opt(2023, 8, 7).unwrap());
        let req_hfq = build_request_for_secid(
            &http,
            &moutai.eastmoney_secid(),
            KlinePeriod::Week,
            Adjust::Hfq,
            400,
            Some(cutoff),
            1764200000001,
        )
        .unwrap();
        let url_hfq = req_hfq.url().as_str();
        assert!(url_hfq.contains("secid=1.600519"));
        assert!(url_hfq.contains("klt=102"));
        assert!(url_hfq.contains("fqt=2"));
        assert!(url_hfq.contains("end=20230807"));

        let min_cut = KlineCutoff::parse("20261127143000", KlinePeriod::Min5).unwrap();
        let req_5m = build_request_for_secid(
            &http,
            &hk.eastmoney_secid(),
            KlinePeriod::Min5,
            Adjust::Qfq,
            300,
            Some(min_cut),
            1764200000002,
        )
        .unwrap();
        let url_5m = req_5m.url().as_str();
        assert!(url_5m.contains("secid=128.00700"));
        assert!(url_5m.contains("klt=5"));
        assert!(url_5m.contains("fqt=0"));
        assert!(url_5m.contains("end=20261127143000"));

        let req_global = build_request_for_secid(
            &http,
            &global.eastmoney_secid(),
            KlinePeriod::Day,
            Adjust::None,
            100,
            None,
            1764200000003,
        )
        .unwrap();
        assert!(req_global.url().as_str().contains("secid=100.NDX"));

        assert_eq!(fqt_from_adjust(Adjust::None), "0");
    }

    #[test]
    fn parses_eastmoney_fixture_and_multi_market_minute_global_responses() {
        let page = parse_response(SAMPLE_JSON, &SAMPLE, Adjust::Qfq, 6, None).unwrap();
        assert_eq!(page.code, "002241.SZ");
        assert_eq!(page.instrument_key, "SZ:stock:002241");
        assert_eq!(page.name, "歌尔股份");
        assert_eq!(page.source, "eastmoney");
        assert_eq!(page.source_label, "东方财富");
        assert_eq!(page.bar_time_format, "date");
        assert_eq!(page.volume_unit, "股");
        assert_eq!(page.requested_adjust, Adjust::Qfq);
        assert_eq!(page.actual_adjust, Adjust::Qfq);
        assert_eq!(page.bars.len(), 6);
        assert!(page.has_more);
        assert_eq!(page.oldest_trading_date.as_deref(), Some("2026-11-19"));
        assert_eq!(page.latest_trading_date.as_deref(), Some("2026-11-26"));
        assert_eq!(page.next_before_date.as_deref(), Some("2026-11-18"));
        assert_eq!(page.next_before_cursor.as_deref(), Some("2026-11-18"));

        let last = page.bars.last().unwrap();
        assert_eq!(last.trading_date, "2026-11-26");
        assert_eq!(last.close, 21.61);
        assert_eq!(last.volume, 55_013_600.0);
        assert!(last.volume_ratio.is_some());

        // Global index 100.NDX + HK shares (NOT multiplied by 100!) + 5m datetime cursor
        let ndx = Instrument::lookup("100.NDX").unwrap();
        let ndx_json = r#"{"rc":0,"code":0,"data":{"code":"NDX","market":100,"name":"纳斯达克100","klines":["2026-11-25,20500.0,20650.5,20700.0,20480.0,0,0,1.07,0.73,150.5,0"]}}"#.as_bytes();
        let ndx_page = parse_response_for_secid(
            ndx_json,
            &ndx,
            "100.NDX",
            KlinePeriod::Day,
            Adjust::None,
            10,
            None,
        )
        .unwrap();
        assert_eq!(ndx_page.code, "100.NDX");
        assert_eq!(ndx_page.instrument_key, "GLOBAL:index:100.NDX");
        assert_eq!(ndx_page.volume_unit, "");
        assert_eq!(ndx_page.bars[0].close, 20650.5);

        let hk = Instrument::lookup("00700.HK").unwrap();
        let hk_5m_json = r#"{"rc":0,"code":0,"data":{"code":"00700","market":128,"name":"腾讯控股","klines":["2026-11-27 15:50,351.0,352.0,352.4,350.8,500000,176000000,0.46,0.28,1.0,0.01","2026-11-27 15:55,352.0,352.8,353.0,352.0,705500,248802304,0.28,0.23,0.8,0.01","2026-11-27 16:00,352.8,352.0,353.0,352.0,2504500,882220032,0.28,-0.23,-0.8,0.02"]}}"#.as_bytes();
        let hk_5m = parse_response_for_secid(
            hk_5m_json,
            &hk,
            "128.00700",
            KlinePeriod::Min5,
            Adjust::None,
            2,
            None,
        )
        .unwrap();
        assert_eq!(hk_5m.bar_time_format, "datetime");
        assert_eq!(hk_5m.volume_unit, "股");
        assert_eq!(hk_5m.bars.len(), 2);
        assert_eq!(hk_5m.bars[0].trading_date, "2026-11-27 15:55");
        assert_eq!(hk_5m.bars[0].volume, 705_500.0);
        assert_eq!(hk_5m.next_before_cursor.as_deref(), Some("20261127155400"));

        // Authoritative clean exhaustion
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

        // Bad paged responses rejected
        assert!(matches!(
            parse_response(SAMPLE_JSON, &SAMPLE, Adjust::Qfq, 400, Some(old_cutoff)),
            Err(EastMoneyError::Decode(_))
        ));
        let moutai = Instrument::lookup("600519.SH").unwrap();
        assert!(matches!(
            parse_response(SAMPLE_JSON, &moutai, Adjust::Qfq, 10, None),
            Err(EastMoneyError::WrongInstrument { .. })
        ));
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
        assert!(matches!(
            parse_response(b"<html>blocked</html>", &SAMPLE, Adjust::Qfq, 10, None),
            Err(EastMoneyError::Decode(_))
        ));
    }

    #[test]
    fn minute_aggregation_pages_do_not_reuse_base_bars() {
        let response = |from, to| {
            let klines: Vec<_> = (from..=to)
                .map(|minute| {
                    let price = 100 + minute;
                    format!("2026-11-27 09:{minute:02},{price},{price},{price},{price},1,{price},0,0,0,0")
                })
                .collect();
            serde_json::to_vec(&serde_json::json!({
                "rc": 0, "data": { "code": "002241", "market": 0, "klines": klines }
            }))
            .unwrap()
        };
        let period = KlinePeriod::Min10;
        let first = parse_response_for_secid(
            &response(20, 49),
            &SAMPLE,
            "0.002241",
            period,
            Adjust::None,
            2,
            None,
        )
        .unwrap();
        assert_eq!(first.bars[0].trading_date, "2026-11-27 09:39");
        let cursor = first.next_before_cursor.as_deref().unwrap();
        assert_eq!(cursor, "20261127092900");
        let earlier = parse_response_for_secid(
            &response(0, 29),
            &SAMPLE,
            "0.002241",
            period,
            Adjust::None,
            2,
            Some(KlineCutoff::parse(cursor, period).unwrap()),
        )
        .unwrap();
        assert_eq!(
            earlier.bars.last().unwrap().trading_date,
            "2026-11-27 09:29"
        );
        assert_eq!(earlier.bars.last().unwrap().close, 129.0);
        assert_eq!(first.bars[0].open, 130.0);
        assert_eq!(
            earlier.bars.last().unwrap().volume + first.bars[0].volume,
            2000.0
        );
    }

    #[tokio::test]
    async fn parses_trends2_fixture_and_sticks_to_failover_host_after_push2his_failure() {
        const TRENDS2_NDX: &[u8] = include_bytes!("../tests/fixtures/eastmoney-trends2-ndx.json");
        let ndx = Instrument::lookup("100.NDX").unwrap();

        let parsed = parse_trends2_response(TRENDS2_NDX, &ndx, "100.NDX").unwrap();
        assert_eq!(parsed.code, "100.NDX");
        assert_eq!(parsed.name, "纳斯达克100");
        assert!((parsed.pre_close - 26214.17).abs() < 1e-2);
        assert_eq!(parsed.points.len(), 5);
        assert_eq!(parsed.points[0].date, "2026-11-25");
        assert_eq!(parsed.points[0].time, "09:30");
        assert!((parsed.points[4].price - 26046.90).abs() < 1e-2);

        // Sticky failover: push2his fails twice -> switches to push2delay -> persists index 1.
        let host_idx = AtomicUsize::new(0);
        let mut called_urls = Vec::new();
        let (bytes, host) =
            fetch_trends2_bytes_with(&TRENDS2_HOSTS, &host_idx, "100.NDX", 1, |url| {
                called_urls.push(url.clone());
                async move {
                    if url.starts_with("https://push2his.eastmoney.com") {
                        Err(EastMoneyError::Network("connection reset by WAF".into()))
                    } else {
                        Ok(TRENDS2_NDX.to_vec())
                    }
                }
            })
            .await
            .unwrap();

        assert_eq!(host, "push2delay.eastmoney.com");
        assert_eq!(host_idx.load(Ordering::Relaxed), 1);
        assert_eq!(called_urls.len(), 3); // 2 retries on push2his + 1 success on push2delay
        assert!(called_urls[0].starts_with("https://push2his.eastmoney.com"));
        assert!(called_urls[1].starts_with("https://push2his.eastmoney.com"));
        assert!(called_urls[2].starts_with("https://push2delay.eastmoney.com"));
        assert_eq!(bytes, TRENDS2_NDX);

        // Second call starts DIRECTLY on push2delay without touching push2his!
        let mut second_urls = Vec::new();
        let (_bytes2, host2) =
            fetch_trends2_bytes_with(&TRENDS2_HOSTS, &host_idx, "100.NDX", 3, |url| {
                second_urls.push(url.clone());
                async move { Ok(TRENDS2_NDX.to_vec()) }
            })
            .await
            .unwrap();
        assert_eq!(host2, "push2delay.eastmoney.com");
        assert_eq!(second_urls.len(), 1);
        assert!(second_urls[0].starts_with("https://push2delay.eastmoney.com"));
        assert!(second_urls[0].contains("ndays=3"));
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
