use std::{collections::BTreeMap, str::FromStr, time::Duration};

use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, Utc};
use chrono_tz::Tz;
use reqwest::{Client, header};
use serde::Deserialize;
use thiserror::Error;

use crate::{
    instrument::Instrument,
    kline::{KlineCutoff, KlinePeriod, detect_price_decimals, next_before_cursor},
    tdx_mac::{
        Adjust, DAILY_PERIOD_CODE, DailyBar, DailyKLinePage, fill_volume_ratio, normalize_zero,
        round_ties_even,
    },
};

pub const SOURCE_ID: &str = "yahoo";
pub const SOURCE_LABEL: &str = "Yahoo Finance";

const DEFAULT_BASE_URL: &str = "https://query1.finance.yahoo.com";
const USER_AGENT: &str = "Mozilla/5.0";
const MAX_LIMIT: usize = 5000;

#[derive(Debug, Error, PartialEq)]
pub enum YahooError {
    #[error("Yahoo Finance 仅作为港股/美股不复权日 K 线的最后兜底源（{0}）。")]
    GuardRejected(String),
    #[error("无效的港美股 Yahoo 代码：{0}")]
    InvalidSymbol(String),
    #[error("无效的 Yahoo Finance 查询参数：{0}")]
    InvalidParameter(String),
    #[error("Yahoo Finance 请求超时。")]
    Timeout,
    #[error("连接 Yahoo Finance 失败（{0}）。")]
    Network(String),
    #[error("Yahoo Finance 返回 HTTP {0}。")]
    HttpStatus(u16),
    #[error("Yahoo Finance 响应解析失败（{0}）。")]
    Decode(String),
    #[error("Yahoo Finance 返回了错误标的（请求 {expected}，实际 {actual}）。")]
    WrongInstrument { expected: String, actual: String },
    #[error("Yahoo Finance 返回了非日线数据（{0}）。")]
    WrongGranularity(String),
    #[error("Yahoo Finance 图表错误：{code}: {description}")]
    ProviderError { code: String, description: String },
    #[error("Yahoo Finance 交易所时区无效：{0}")]
    InvalidTimezone(String),
    #[error("Yahoo Finance 未返回有效的日线数据。")]
    NoData,
}

#[derive(Deserialize)]
struct YahooChartEnvelope {
    chart: YahooChartBody,
}

#[derive(Deserialize)]
struct YahooChartBody {
    error: Option<YahooChartApiError>,
    #[serde(default)]
    result: Option<Vec<YahooChartResult>>,
}

#[derive(Deserialize)]
struct YahooChartApiError {
    #[serde(default)]
    code: String,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
struct YahooChartResult {
    meta: YahooChartMeta,
    #[serde(default)]
    timestamp: Vec<i64>,
    indicators: YahooIndicators,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct YahooChartMeta {
    #[serde(default)]
    symbol: String,
    #[serde(default)]
    data_granularity: String,
    #[serde(default)]
    exchange_timezone_name: String,
    #[serde(default)]
    first_trade_date: Option<i64>,
    #[serde(default)]
    chart_previous_close: Option<f64>,
    #[serde(default)]
    previous_close: Option<f64>,
}

#[derive(Deserialize)]
struct YahooIndicators {
    #[serde(default)]
    quote: Vec<YahooQuoteSeries>,
}

#[derive(Deserialize)]
struct YahooQuoteSeries {
    #[serde(default)]
    open: Vec<Option<f64>>,
    #[serde(default)]
    high: Vec<Option<f64>>,
    #[serde(default)]
    low: Vec<Option<f64>>,
    #[serde(default)]
    close: Vec<Option<f64>>,
    #[serde(default)]
    volume: Vec<Option<f64>>,
}

pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(12))
        .retry(reqwest::retry::never())
        .build()
}

/// Strict 3-condition guard (`PHASE3-DESIGN.md` §1.1 #3 & legacy `supportsYahooDailyFallback`):
/// Yahoo Finance is ONLY permitted when:
/// 1. `market ∈ {HK, US}` (and `kind == "stock"`),
/// 2. `period == Day ("101")`, and
/// 3. `requested_adjust == Adjust::None`.
pub fn supports_yahoo_fallback(
    instrument: &Instrument,
    period: KlinePeriod,
    requested_adjust: Adjust,
) -> bool {
    matches!(instrument.market.as_ref(), "HK" | "US")
        && instrument.kind == "stock"
        && period == KlinePeriod::Day
        && requested_adjust == Adjust::None
}

/// Converts a stock code into a Yahoo Finance ticker matching legacy `yahooSymbol`:
/// - `00700.HK` -> `0700.HK`, `hk02513` -> `2513.HK`, `hk10000` -> `10000.HK`
/// - `AAPL.US` / `gb_aapl` / `USO` / `HKD.US` / `BRK-B.US` -> `AAPL` / `USO` / `HKD` / `BRK-B`
pub fn yahoo_symbol(raw_code: &str) -> Result<String, YahooError> {
    let original = raw_code.trim();
    let upper = original.to_ascii_uppercase();

    let candidate = if let Some(hk) = upper.strip_suffix(".HK") {
        return yahoo_hk_symbol(hk);
    } else if let Some(us) = upper.strip_suffix(".US") {
        us
    } else if let Some(us) = upper.strip_prefix("GB_") {
        us
    } else if let Some(hk) = upper.strip_prefix("HK") {
        return yahoo_hk_symbol(hk);
    } else if original.starts_with("us") && upper.len() > 2 {
        &upper[2..]
    } else {
        upper.as_str()
    };

    if is_valid_yahoo_us_symbol(candidate) {
        Ok(candidate.to_string())
    } else {
        Err(YahooError::InvalidSymbol(format!(
            "不支持的港美股代码「{raw_code}」"
        )))
    }
}

fn yahoo_hk_symbol(code: &str) -> Result<String, YahooError> {
    if code.is_empty() || code.len() > 5 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err(YahooError::InvalidSymbol(format!("无效港股代码「{code}」")));
    }
    let stripped = code.trim_start_matches('0');
    if stripped.is_empty() {
        return Err(YahooError::InvalidSymbol("无效港股代码".into()));
    }
    Ok(format!("{stripped:0>4}.HK"))
}

fn is_valid_yahoo_us_symbol(sym: &str) -> bool {
    let bytes = sym.as_bytes();
    if bytes.is_empty() || bytes.len() > 20 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    let all_allowed = bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'-');
    let has_alpha = bytes.iter().any(|b| b.is_ascii_alphabetic());
    all_allowed && has_alpha
}

pub fn yahoo_symbol_for_instrument(instrument: &Instrument) -> Result<String, YahooError> {
    match instrument.market.as_ref() {
        "HK" => yahoo_hk_symbol(instrument.symbol.as_ref()),
        "US" => {
            // Class shares like `BRK.B` map to `BRK-B` on Yahoo Finance.
            let normalized = instrument.symbol.replace('.', "-");
            yahoo_symbol(&format!("{normalized}.US"))
        }
        other => Err(YahooError::GuardRejected(format!("不支持市场 {other}"))),
    }
}

pub async fn fetch_daily_kline(
    client: &Client,
    instrument: &Instrument,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    requested_adjust: Adjust,
) -> Result<DailyKLinePage, YahooError> {
    fetch_daily_kline_with_base_url(
        client,
        DEFAULT_BASE_URL,
        instrument,
        period,
        limit,
        before,
        requested_adjust,
    )
    .await
}

pub(crate) async fn fetch_daily_kline_with_base_url(
    client: &Client,
    base_url: &str,
    instrument: &Instrument,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    requested_adjust: Adjust,
) -> Result<DailyKLinePage, YahooError> {
    if !supports_yahoo_fallback(instrument, period, requested_adjust) {
        return Err(YahooError::GuardRejected(format!(
            "market={}, kind={}, period={}, adjust={}",
            instrument.market,
            instrument.kind,
            period.code(),
            requested_adjust.as_str()
        )));
    }
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(YahooError::InvalidParameter(
            "K线数量必须在 1 至 5000 之间。".into(),
        ));
    }

    let symbol = yahoo_symbol_for_instrument(instrument)?;
    let cutoff_date = before.map(|c| c.as_date());
    let end_time: DateTime<Utc> = match cutoff_date {
        Some(day) => {
            let midnight = day
                .and_hms_opt(0, 0, 0)
                .ok_or_else(|| YahooError::InvalidParameter("无效截止日期".into()))?;
            // +48h covers both exchange timezones and Yahoo's exclusive `period2`.
            DateTime::<Utc>::from_naive_utc_and_offset(midnight, Utc) + ChronoDuration::hours(48)
        }
        None => Utc::now() + ChronoDuration::hours(24),
    };
    let start_time = end_time - ChronoDuration::days((limit as i64) * 3 + 30);

    let url = format!(
        "{}/v8/finance/chart/{}",
        base_url.trim_end_matches('/'),
        symbol
    );
    let resp = client
        .get(&url)
        .query(&[
            ("interval", "1d"),
            ("period1", &start_time.timestamp().to_string()),
            ("period2", &end_time.timestamp().to_string()),
        ])
        .header(header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                YahooError::Timeout
            } else {
                YahooError::Network(e.to_string())
            }
        })?;
    if !resp.status().is_success() {
        return Err(YahooError::HttpStatus(resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| YahooError::Network(e.to_string()))?;

    let host = url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .map(str::to_string);
    parse_chart_response(&bytes, instrument, limit, cutoff_date, host)
}

pub fn parse_chart_response(
    bytes: &[u8],
    instrument: &Instrument,
    limit: usize,
    cutoff_date: Option<NaiveDate>,
    host: Option<String>,
) -> Result<DailyKLinePage, YahooError> {
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(YahooError::InvalidParameter(
            "K线数量必须在 1 至 5000 之间。".into(),
        ));
    }
    let parsed: YahooChartEnvelope =
        serde_json::from_slice(bytes).map_err(|e| YahooError::Decode(e.to_string()))?;
    if let Some(err) = parsed.chart.error {
        return Err(YahooError::ProviderError {
            code: err.code,
            description: err.description,
        });
    }
    let Some(results) = parsed.chart.result else {
        return Err(YahooError::NoData);
    };
    let Some(result) = results.first() else {
        return Err(YahooError::NoData);
    };
    let expected = yahoo_symbol_for_instrument(instrument)?;
    let actual = result.meta.symbol.trim();
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err(YahooError::WrongInstrument {
            expected,
            actual: actual.to_string(),
        });
    }
    if result.meta.data_granularity != "1d" {
        return Err(YahooError::WrongGranularity(
            result.meta.data_granularity.clone(),
        ));
    }
    let Some(quote) = result.indicators.quote.first() else {
        return Err(YahooError::NoData);
    };

    let tz_name = result.meta.exchange_timezone_name.trim();
    if tz_name.is_empty() {
        return Err(YahooError::InvalidTimezone(String::new()));
    }
    let tz = Tz::from_str(tz_name).map_err(|_| YahooError::InvalidTimezone(tz_name.to_string()))?;

    type OhlcvTuple = (f64, f64, f64, f64, f64);
    let mut by_date: BTreeMap<NaiveDate, OhlcvTuple> = BTreeMap::new();
    for (idx, &ts) in result.timestamp.iter().enumerate() {
        let (
            Some(Some(open)),
            Some(Some(high)),
            Some(Some(low)),
            Some(Some(close)),
            Some(Some(volume)),
        ) = (
            quote.open.get(idx),
            quote.high.get(idx),
            quote.low.get(idx),
            quote.close.get(idx),
            quote.volume.get(idx),
        )
        else {
            continue;
        };
        if !(*open > 0.0
            && *high > 0.0
            && *low > 0.0
            && *close > 0.0
            && *volume >= 0.0
            && *high >= *low
            && open.is_finite()
            && high.is_finite()
            && low.is_finite()
            && close.is_finite()
            && volume.is_finite())
        {
            continue;
        }
        let Some(utc_dt) = DateTime::<Utc>::from_timestamp(ts, 0) else {
            continue;
        };
        let local_date = utc_dt.with_timezone(&tz).date_naive();
        if cutoff_date.is_some_and(|cut| local_date > cut) {
            continue;
        }
        by_date.insert(local_date, (*open, *high, *low, *close, *volume));
    }

    if by_date.is_empty() {
        if cutoff_date.is_some() {
            return Ok(DailyKLinePage {
                code: instrument.ts_code(),
                instrument_key: instrument.storage_key(),
                name: instrument.name.to_string(),
                source: SOURCE_ID.to_string(),
                source_label: SOURCE_LABEL.to_string(),
                host,
                period: DAILY_PERIOD_CODE.to_string(),
                bar_time_format: "date".to_string(),
                volume_unit: "股".to_string(),
                price_decimals: instrument.price_decimals,
                timezone: tz_name.to_string(),
                synthetic: false,
                requested_adjust: Adjust::None,
                actual_adjust: Adjust::None,
                latest_trading_date: None,
                oldest_trading_date: None,
                next_before_date: None,
                next_before_cursor: None,
                has_more: false,
                bars: Vec::new(),
            });
        }
        return Err(YahooError::NoData);
    }

    let entries: Vec<(NaiveDate, OhlcvTuple)> = by_date.into_iter().collect();
    let price_decimals = detect_price_decimals(
        instrument.price_decimals,
        instrument.market.as_ref(),
        entries
            .iter()
            .flat_map(|(_, (o, h, l, c, _))| [*o, *h, *l, *c]),
    );

    let total_matching = entries.len();
    let start_idx = total_matching.saturating_sub(limit);
    let selected = &entries[start_idx..];

    let mut bars = Vec::with_capacity(selected.len());
    for (rel_idx, &(date, (open, high, low, close, volume))) in selected.iter().enumerate() {
        let abs_idx = start_idx + rel_idx;
        let prev_close = if abs_idx > 0 {
            Some(entries[abs_idx - 1].1.3)
        } else {
            None
        };
        let (change_value, change_percent, amplitude) =
            match prev_close.filter(|price| *price > 0.0) {
                Some(prev) => (
                    Some(round_ties_even(close - prev, price_decimals)),
                    Some(round_ties_even((close - prev) / prev * 100.0, 2)),
                    Some(round_ties_even((high - low) / prev * 100.0, 2)),
                ),
                None => (None, None, None),
            };
        bars.push(DailyBar {
            trading_date: date.format("%Y-%m-%d").to_string(),
            open: round_ties_even(open, price_decimals),
            high: round_ties_even(high, price_decimals),
            low: round_ties_even(low, price_decimals),
            close: round_ties_even(close, price_decimals),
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

    let oldest_date = selected.first().map(|(d, _)| *d);
    let latest_date = selected.last().map(|(d, _)| *d);

    let first_trade_local_date = result
        .meta
        .first_trade_date
        .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0))
        .map(|dt| dt.with_timezone(&tz).date_naive());
    let has_more = if total_matching > limit {
        true
    } else if let (Some(oldest), Some(first_trade)) = (oldest_date, first_trade_local_date) {
        oldest > first_trade
    } else {
        total_matching >= limit
    };

    let next_cursor = if has_more {
        oldest_date
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .and_then(|dt| next_before_cursor(dt, KlinePeriod::Day))
    } else {
        None
    };

    Ok(DailyKLinePage {
        code: instrument.ts_code(),
        instrument_key: instrument.storage_key(),
        name: instrument.name.to_string(),
        source: SOURCE_ID.to_string(),
        source_label: SOURCE_LABEL.to_string(),
        host,
        period: DAILY_PERIOD_CODE.to_string(),
        bar_time_format: "date".to_string(),
        volume_unit: "股".to_string(),
        price_decimals,
        timezone: tz_name.to_string(),
        synthetic: false,
        requested_adjust: Adjust::None,
        actual_adjust: Adjust::None,
        latest_trading_date: latest_date.map(|d| d.format("%Y-%m-%d").to_string()),
        oldest_trading_date: oldest_date.map(|d| d.format("%Y-%m-%d").to_string()),
        next_before_date: next_cursor.clone(),
        next_before_cursor: next_cursor,
        has_more,
        bars,
    })
}

/// Maps overseas global index codes (`100.*`) to Yahoo Finance index tickers for intraday fallback
/// when EastMoney `trends2` is blocked by WAF.
pub fn yahoo_global_index_symbol(symbol: &str) -> Option<&'static str> {
    match symbol.trim().to_ascii_uppercase().as_str() {
        "100.NDX" => Some("^NDX"),
        "100.SPX" => Some("^GSPC"),
        "100.DJIA" => Some("^DJI"),
        "100.IXIC" => Some("^IXIC"),
        "100.HSI" => Some("^HSI"),
        "100.HSTECH" => Some("^HSTECH"),
        "100.HSCEI" => Some("^HSCE"),
        "100.N225" => Some("^N225"),
        "100.KS11" => Some("^KS11"),
        "100.FTSE" => Some("^FTSE"),
        "100.GDAXI" => Some("^GDAXI"),
        "100.FCHI" => Some("^FCHI"),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct YahooMinutePoint {
    pub date: String,
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub volume: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct YahooMinuteReply {
    pub pre_close: f64,
    pub timezone: String,
    pub points: Vec<YahooMinutePoint>,
}

pub fn parse_global_index_minute_response(
    bytes: &[u8],
    instrument: &Instrument,
) -> Result<YahooMinuteReply, YahooError> {
    if instrument.market != "GLOBAL" {
        return Err(YahooError::GuardRejected(
            "仅允许海外全局指数使用 Yahoo 1m 分时兜底。".into(),
        ));
    }
    let env: YahooChartEnvelope =
        serde_json::from_slice(bytes).map_err(|e| YahooError::Decode(e.to_string()))?;
    if let Some(err) = env.chart.error {
        return Err(YahooError::ProviderError {
            code: err.code,
            description: err.description,
        });
    }
    let Some(result) = env.chart.result.and_then(|mut v| v.pop()) else {
        return Err(YahooError::NoData);
    };
    let tz_name = if result.meta.exchange_timezone_name.trim().is_empty() {
        instrument.timezone.to_string()
    } else {
        result.meta.exchange_timezone_name.trim().to_string()
    };
    let tz = Tz::from_str(&tz_name).map_err(|_| YahooError::InvalidTimezone(tz_name.clone()))?;
    let pre_close = result
        .meta
        .previous_close
        .or(result.meta.chart_previous_close)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(0.0);

    let Some(quote) = result.indicators.quote.into_iter().next() else {
        return Err(YahooError::NoData);
    };

    let mut points = Vec::with_capacity(result.timestamp.len());
    let mut running_pv = 0.0f64;
    let mut running_v = 0.0f64;
    let mut current_date = String::new();
    let mut running_sum = 0.0f64;
    let mut running_cnt = 0usize;

    for (idx, ts) in result.timestamp.iter().copied().enumerate() {
        let Some(price) = quote
            .close
            .get(idx)
            .copied()
            .flatten()
            .filter(|v| v.is_finite() && *v > 0.0)
        else {
            continue;
        };
        let Some(utc_dt) = DateTime::<Utc>::from_timestamp(ts, 0) else {
            continue;
        };
        let local_dt = utc_dt.with_timezone(&tz);
        let date = local_dt.format("%Y-%m-%d").to_string();
        let time = local_dt.format("%H:%M").to_string();
        if date != current_date {
            current_date = date.clone();
            running_pv = 0.0;
            running_v = 0.0;
            running_sum = 0.0;
            running_cnt = 0;
        }
        let vol = quote
            .volume
            .get(idx)
            .copied()
            .flatten()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0)
            .round() as u64;
        running_pv += price * (vol as f64);
        running_v += vol as f64;
        running_sum += price;
        running_cnt += 1;
        let avg = if running_v > 0.0 {
            running_pv / running_v
        } else {
            running_sum / (running_cnt as f64)
        };
        points.push(YahooMinutePoint {
            date,
            time,
            price,
            avg,
            volume: vol,
        });
    }

    if points.is_empty() {
        return Err(YahooError::NoData);
    }

    Ok(YahooMinuteReply {
        pre_close,
        timezone: tz_name,
        points,
    })
}

pub async fn fetch_global_index_timeshare(
    client: &Client,
    instrument: &Instrument,
    days: u8,
) -> Result<YahooMinuteReply, YahooError> {
    if instrument.market != "GLOBAL" {
        return Err(YahooError::GuardRejected(
            "仅允许海外全局指数使用 Yahoo 1m 分时兜底。".into(),
        ));
    }
    let Some(ticker) = yahoo_global_index_symbol(instrument.symbol.as_ref()) else {
        return Err(YahooError::InvalidSymbol(instrument.symbol.to_string()));
    };
    let range = if days <= 1 { "1d" } else { "5d" };
    let encoded_ticker = ticker.replace('^', "%5E");
    let url =
        format!("{DEFAULT_BASE_URL}/v8/finance/chart/{encoded_ticker}?interval=1m&range={range}");
    let resp = client
        .get(&url)
        .header(header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                YahooError::Timeout
            } else {
                YahooError::Network(e.to_string())
            }
        })?;
    if !resp.status().is_success() {
        return Err(YahooError::HttpStatus(resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| YahooError::Network(e.to_string()))?;
    parse_global_index_minute_response(&bytes, instrument)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPTURED_HK_JSON: &[u8] = include_bytes!("../tests/fixtures/yahoo-0700.HK.json");
    const CAPTURED_US_JSON: &[u8] = include_bytes!("../tests/fixtures/yahoo-AAPL.json");

    #[test]
    fn normalizes_yahoo_hk_and_us_symbols_matching_legacy_tests() {
        let valid = [
            ("00700.HK", "0700.HK"),
            ("hk02513", "2513.HK"),
            ("hk10000", "10000.HK"),
            ("AAPL.US", "AAPL"),
            ("gb_aapl", "AAPL"),
            ("USO", "USO"),
            ("HKD.US", "HKD"),
            ("BRK-B.US", "BRK-B"),
        ];
        for (input, expected) in valid {
            assert_eq!(yahoo_symbol(input).unwrap(), expected, "input={input}");
        }
        for invalid in ["", "HK0", "HKABC", "AAPL/other", "000001"] {
            assert!(
                yahoo_symbol(invalid).is_err(),
                "expected error for {invalid}"
            );
        }
    }

    #[test]
    fn enforces_three_condition_yahoo_fallback_guard() {
        let us = Instrument::lookup("AAPL.US").unwrap();
        let hk = Instrument::lookup("00700.HK").unwrap();
        let a_share = Instrument::lookup("600519.SH").unwrap();
        let csi = Instrument::lookup("930599.CSI").unwrap();
        let global = Instrument::lookup("100.NDX").unwrap();

        assert!(supports_yahoo_fallback(&us, KlinePeriod::Day, Adjust::None));
        assert!(supports_yahoo_fallback(&hk, KlinePeriod::Day, Adjust::None));

        // Condition 3: reject qfq/hfq
        assert!(!supports_yahoo_fallback(&us, KlinePeriod::Day, Adjust::Qfq));
        assert!(!supports_yahoo_fallback(&hk, KlinePeriod::Day, Adjust::Hfq));
        // Condition 2: reject non-daily periods
        assert!(!supports_yahoo_fallback(
            &us,
            KlinePeriod::Min5,
            Adjust::None
        ));
        assert!(!supports_yahoo_fallback(
            &hk,
            KlinePeriod::Week,
            Adjust::None
        ));
        // Condition 1: reject non-HK/US markets
        assert!(!supports_yahoo_fallback(
            &a_share,
            KlinePeriod::Day,
            Adjust::None
        ));
        assert!(!supports_yahoo_fallback(
            &csi,
            KlinePeriod::Day,
            Adjust::None
        ));
        assert!(!supports_yahoo_fallback(
            &global,
            KlinePeriod::Day,
            Adjust::None
        ));
    }

    #[test]
    fn replays_captured_yahoo_hk_and_us_responses_and_handles_inclusive_cutoffs_and_errors() {
        let hk = Instrument::lookup("00700.HK").unwrap();
        let us = Instrument::lookup("AAPL.US").unwrap();

        let hk_page = parse_chart_response(
            CAPTURED_HK_JSON,
            &hk,
            20,
            None,
            Some("query1.finance.yahoo.com".into()),
        )
        .unwrap();
        assert_eq!(hk_page.source, "yahoo");
        assert_eq!(hk_page.instrument_key, "HK:stock:00700");
        assert_eq!(hk_page.timezone, "Asia/Hong_Kong");
        assert_eq!(hk_page.volume_unit, "股");
        assert_eq!(hk_page.bars.len(), 20);
        assert!(hk_page.has_more);
        let hk_last = hk_page.bars.last().unwrap();
        assert_eq!(hk_last.trading_date, "2026-11-27");
        assert_eq!(hk_last.close, 352.0);
        assert_eq!(hk_last.volume, 35_593_334.0);

        let us_page = parse_chart_response(
            CAPTURED_US_JSON,
            &us,
            15,
            None,
            Some("query1.finance.yahoo.com".into()),
        )
        .unwrap();
        assert_eq!(us_page.timezone, "America/New_York");
        assert_eq!(us_page.bars.len(), 15);
        assert_eq!(us_page.bars.last().unwrap().trading_date, "2026-11-25");
        assert_eq!(us_page.bars.last().unwrap().close, 355.58);

        // Inclusive date cutoff + null bar skip (matching legacy TestYahooDailyKLine)
        let synthetic = br#"{"chart":{"result":[{"meta":{"symbol":"AAPL","dataGranularity":"1d","exchangeTimezoneName":"America/New_York"},"timestamp":[1767364200,1767623400,1767709800],"indicators":{"quote":[{"open":[10,11,null],"high":[12,13,14],"low":[9,10,11],"close":[11,12,13],"volume":[100,200,300]}]}}],"error":null}}"#;
        let cut = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let page = parse_chart_response(synthetic, &us, 1, Some(cut), None).unwrap();
        assert_eq!(page.bars.len(), 1);
        assert_eq!(page.bars[0].trading_date, "2026-01-05");
        assert_eq!(page.bars[0].close, 12.0);
        assert_eq!(page.bars[0].volume, 200.0);
        assert_eq!(page.bars[0].change_value, Some(1.0));
        assert!(page.has_more);

        // Error handling
        assert!(matches!(
            parse_chart_response(b"{", &us, 10, None, None),
            Err(YahooError::Decode(_))
        ));
        assert!(matches!(
            parse_chart_response(b"{}", &us, 10, None, None),
            Err(YahooError::Decode(_))
        ));
        assert!(matches!(
            parse_chart_response(
                br#"{"chart":{"error":{"code":"Not Found","description":"No data"}}}"#,
                &us,
                10,
                None,
                None
            ),
            Err(YahooError::ProviderError { .. })
        ));
        assert!(matches!(
            parse_chart_response(
                br#"{"chart":{"result":[{"meta":{"symbol":"AAPL","dataGranularity":"1d","exchangeTimezoneName":"Mars/Olympus"},"timestamp":[1767364200],"indicators":{"quote":[{"open":[10],"high":[12],"low":[9],"close":[11],"volume":[100]}]}}]}}"#,
                &us,
                10,
                None,
                None
            ),
            Err(YahooError::InvalidTimezone(_))
        ));
    }

    #[test]
    fn rejects_different_tickers_and_non_daily_granularity_in_yahoo_replies() {
        let hk = Instrument::lookup("00700.HK").unwrap();
        let us = Instrument::lookup("AAPL.US").unwrap();
        assert_eq!(
            parse_chart_response(CAPTURED_US_JSON, &hk, 5, None, None).unwrap_err(),
            YahooError::WrongInstrument {
                expected: "0700.HK".into(),
                actual: "AAPL".into(),
            }
        );

        let mut response: serde_json::Value = serde_json::from_slice(CAPTURED_US_JSON).unwrap();
        response["chart"]["result"][0]["meta"]["dataGranularity"] = "5m".into();
        let bytes = serde_json::to_vec(&response).unwrap();
        assert_eq!(
            parse_chart_response(&bytes, &us, 5, None, None).unwrap_err(),
            YahooError::WrongGranularity("5m".into())
        );
    }

    #[test]
    fn replays_captured_yahoo_global_index_minute_fixture() {
        const NDX_1M: &[u8] = include_bytes!("../tests/fixtures/yahoo-minute-ndx.json");
        let ndx = Instrument::lookup("100.NDX").unwrap();
        let reply = parse_global_index_minute_response(NDX_1M, &ndx).unwrap();
        assert_eq!(reply.timezone, "America/New_York");
        assert!((reply.pre_close - 26214.168).abs() < 1e-2);
        assert!(reply.points.len() >= 380);
        assert_eq!(reply.points[0].time, "09:30");
    }

    #[tokio::test]
    #[ignore = "makes read-only HTTPS requests to Yahoo Finance"]
    async fn live_yahoo_hk_and_us_daily_kline() {
        let http = client().unwrap();
        for code in ["AAPL.US", "00700.HK"] {
            let inst = Instrument::lookup(code).unwrap();
            let page = fetch_daily_kline(&http, &inst, KlinePeriod::Day, 5, None, Adjust::None)
                .await
                .unwrap();
            assert!(!page.bars.is_empty() && page.bars.len() <= 5);
            println!(
                "yahoo {code} -> {} bars, latest={:?}",
                page.bars.len(),
                page.latest_trading_date
            );
        }
    }
}
