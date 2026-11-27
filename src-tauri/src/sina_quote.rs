use std::{
    collections::{HashMap, HashSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::{DateTime, Datelike, NaiveDateTime, TimeZone};
use chrono_tz::{America, Asia, Tz};
use encoding_rs::GB18030;
use reqwest::{Client, Request, header};
use thiserror::Error;

use crate::{
    alerts::{TradingPhase, us_trading_phase},
    instrument::Instrument,
    tencent::{BatchQuoteResult, ExtendedQuote, Quote},
};

pub const SOURCE_LABEL: &str = "新浪美股";
const ENDPOINT: &str = "http://hq.sinajs.cn/";
const REFERER: &str = "https://finance.sina.com.cn/";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/119.0.0.0 Safari/537.36 Edg/119.0.0.0";
const BATCH_CHUNK_SIZE: usize = 100;

#[derive(Debug, Error, PartialEq)]
pub enum SinaQuoteError {
    #[error("新浪美股行情未返回该标的的报价。")]
    NoQuote,
    #[error("新浪美股行情的 GB18030 解码失败。")]
    Encoding,
    #[error("新浪美股行情返回了错误的标的代码。")]
    WrongCode,
    #[error("新浪美股行情的报价字段格式异常。")]
    Fields,
    #[error("该标的不属于新浪美股实时报价覆盖范围。")]
    UnsupportedMarket,
}

pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .retry(reqwest::retry::never())
        .build()
}

fn build_request(client: &Client, codes_csv: &str, timestamp: u64) -> reqwest::Result<Request> {
    let url = format!("{ENDPOINT}rn={timestamp}&list={codes_csv}");
    client
        .get(&url)
        .header(header::HOST, "hq.sinajs.cn")
        .header(header::REFERER, REFERER)
        .header(header::USER_AGENT, USER_AGENT)
        .build()
}

pub(crate) async fn fetch_fund_record(client: &Client, code: &str) -> Result<Vec<String>, String> {
    let response = client
        .get(format!("https://hq.sinajs.cn/list={code}"))
        .header(header::REFERER, REFERER)
        .header(header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| format!("新浪基金行情请求失败：{}", error.without_url()))?;
    let bytes = response
        .bytes()
        .await
        .map_err(|error| error.without_url().to_string())?;
    parse_fund_record(&bytes, code).ok_or_else(|| "新浪未返回有效的基金行情。".into())
}

pub(crate) fn parse_fund_record(bytes: &[u8], code: &str) -> Option<Vec<String>> {
    let text = GB18030.decode_without_bom_handling_and_without_replacement(bytes)?;
    let (key, value) = text.trim().split_once('=')?;
    if key.trim_end().strip_prefix("var hq_str_")? != code {
        return None;
    }
    let quoted = value
        .trim()
        .trim_end_matches(';')
        .strip_prefix('"')?
        .strip_suffix('"')?;
    if quoted.is_empty() {
        return None;
    }
    Some(
        quoted
            .split(',')
            .map(|field| field.trim().to_owned())
            .collect(),
    )
}

pub async fn fetch(client: &Client, instrument: &Instrument) -> Result<Quote, String> {
    if instrument.market != "US" {
        return Err(SinaQuoteError::UnsupportedMarket.to_string());
    }
    let code = instrument
        .sina_code()
        .ok_or_else(|| SinaQuoteError::UnsupportedMarket.to_string())?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("读取系统时间失败（{error}）。"))?
        .as_secs();
    let req = build_request(client, &code, timestamp)
        .map_err(|error| format!("构造新浪美股请求失败（{error}）。"))?;
    let response = client.execute(req).await.map_err(|error| {
        if error.is_timeout() {
            "新浪美股行情请求超时，请重试。".to_string()
        } else {
            format!("连接新浪美股行情失败（{error}）。")
        }
    })?;
    if !response.status().is_success() {
        return Err(format!(
            "新浪美股行情返回 HTTP {}。",
            response.status().as_u16()
        ));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("读取新浪美股响应失败（{error}）。"))?;
    parse_single(&bytes, instrument).map_err(|error| error.to_string())
}

pub async fn fetch_batch_detailed(
    client: &Client,
    instruments: &[Instrument],
) -> Result<BatchQuoteResult, String> {
    let mut unique = Vec::with_capacity(instruments.len());
    let mut seen = HashSet::with_capacity(instruments.len());
    for instrument in instruments {
        if instrument.market != "US" {
            continue;
        }
        let key = instrument.storage_key();
        if seen.insert(key) {
            unique.push(instrument.clone());
        }
    }
    if unique.is_empty() {
        return Ok(BatchQuoteResult {
            quotes: Vec::new(),
            requested_keys: Vec::new(),
            missing_keys: Vec::new(),
            partial_error: None,
        });
    }

    let requested_keys: Vec<String> = unique.iter().map(Instrument::storage_key).collect();
    let mut all_quotes = Vec::with_capacity(unique.len());
    let mut last_error: Option<String> = None;

    for chunk in unique.chunks(BATCH_CHUNK_SIZE) {
        let codes_csv = chunk
            .iter()
            .filter_map(Instrument::sina_code)
            .collect::<Vec<_>>()
            .join(",");
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("读取系统时间失败（{error}）。"))?
            .as_secs();
        let req = build_request(client, &codes_csv, timestamp)
            .map_err(|error| format!("构造新浪美股批量请求失败（{error}）。"))?;
        let response = match client.execute(req).await {
            Ok(resp) => resp,
            Err(error) => {
                last_error = Some(if error.is_timeout() {
                    "新浪美股行情请求超时，请重试。".to_string()
                } else {
                    format!("连接新浪美股行情失败（{error}）。")
                });
                continue;
            }
        };
        if !response.status().is_success() {
            last_error = Some(format!(
                "新浪美股行情返回 HTTP {}。",
                response.status().as_u16()
            ));
            continue;
        }
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => {
                last_error = Some(format!("读取新浪美股响应失败（{error}）。"));
                continue;
            }
        };
        match parse_batch(&bytes, chunk) {
            Ok(mut quotes) => all_quotes.append(&mut quotes),
            Err(error) => {
                last_error = Some(error.to_string());
            }
        }
    }

    if all_quotes.is_empty()
        && let Some(err) = last_error
    {
        return Err(err);
    }

    let returned_keys: HashSet<String> = all_quotes.iter().map(Quote::storage_key).collect();
    let missing_keys: Vec<String> = requested_keys
        .iter()
        .filter(|key| !returned_keys.contains(*key))
        .cloned()
        .collect();
    let partial_error = if !missing_keys.is_empty() {
        Some(last_error.unwrap_or_else(|| {
            format!(
                "本轮美股批量刷新有 {} 只标的未返回报价。",
                missing_keys.len()
            )
        }))
    } else {
        last_error
    };

    Ok(BatchQuoteResult {
        quotes: all_quotes,
        requested_keys,
        missing_keys,
        partial_error,
    })
}

pub fn parse_single(bytes: &[u8], instrument: &Instrument) -> Result<Quote, SinaQuoteError> {
    if instrument.market != "US" {
        return Err(SinaQuoteError::UnsupportedMarket);
    }
    let text = GB18030
        .decode_without_bom_handling_and_without_replacement(bytes)
        .ok_or(SinaQuoteError::Encoding)?;
    let record = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or(SinaQuoteError::NoQuote)?;
    parse_us_record(record, instrument)
}

pub fn parse_batch(bytes: &[u8], expected: &[Instrument]) -> Result<Vec<Quote>, SinaQuoteError> {
    let text = GB18030
        .decode_without_bom_handling_and_without_replacement(bytes)
        .ok_or(SinaQuoteError::Encoding)?;

    let by_code: HashMap<String, &Instrument> = expected
        .iter()
        .filter_map(|inst| Some((inst.sina_code()?.to_ascii_lowercase(), inst)))
        .collect();

    let mut parsed_by_code: HashMap<String, Quote> = HashMap::with_capacity(expected.len());
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some((lhs, _)) = line.split_once('=') else {
            continue;
        };
        let Some((_, raw_code)) = lhs.trim().split_once("hq_str_") else {
            continue;
        };
        let code_lower = raw_code.trim().to_ascii_lowercase();
        let Some(&instrument) = by_code.get(&code_lower) else {
            continue;
        };
        if let Ok(quote) = parse_us_record(line, instrument) {
            parsed_by_code.insert(code_lower, quote);
        }
    }

    if parsed_by_code.is_empty() {
        return Err(SinaQuoteError::NoQuote);
    }

    let mut ordered = Vec::with_capacity(parsed_by_code.len());
    for inst in expected {
        if let Some(code) = inst.sina_code()
            && let Some(quote) = parsed_by_code.remove(&code.to_ascii_lowercase())
        {
            ordered.push(quote);
        }
    }
    Ok(ordered)
}

fn parse_opt_signed(fields: &[&str], index: usize) -> Option<f64> {
    let raw = fields.get(index)?.trim();
    if raw.is_empty() || raw == "--" {
        return None;
    }
    let val: f64 = raw.parse().ok()?;
    val.is_finite().then_some(val)
}

fn parse_opt_nonneg(fields: &[&str], index: usize) -> Result<Option<f64>, SinaQuoteError> {
    let Some(raw) = fields
        .get(index)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if raw == "--" {
        return Ok(None);
    }
    let val: f64 = raw.parse().map_err(|_| SinaQuoteError::Fields)?;
    if !val.is_finite() || val < 0.0 {
        return Err(SinaQuoteError::Fields);
    }
    Ok(Some(val))
}

/// Converts Sina's Beijing wall-clock timestamp (`fields[3]`, e.g. `2026-11-27 18:02:41`)
/// into US Eastern (`America/New_York`) automatically honoring EST/EDT DST.
fn convert_sina_cst_to_et(raw: &str) -> Result<DateTime<Tz>, SinaQuoteError> {
    let naive = NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S")
        .map_err(|_| SinaQuoteError::Fields)?;
    Asia::Shanghai
        .from_local_datetime(&naive)
        .single()
        .map(|time| time.with_timezone(&America::New_York))
        .ok_or(SinaQuoteError::Fields)
}

// Sina regular and extended timestamps omit the year. Use the feed update to
// resolve it, including the previous December for quotes served in January.
fn parse_sina_trade_time(raw: &str, reference: DateTime<Tz>) -> Option<DateTime<Tz>> {
    let (wall_time, zone) = raw.trim().rsplit_once(' ')?;
    let parse = |year| {
        NaiveDateTime::parse_from_str(&format!("{year} {wall_time}"), "%Y %b %d %I:%M%p").ok()
    };
    let time = match parse(reference.year()) {
        Some(time) if time.date() <= reference.date_naive() => time,
        _ => parse(reference.year() - 1)?,
    };
    let local = America::New_York.from_local_datetime(&time).single()?;
    (local <= reference && local.format("%Z").to_string() == zone).then_some(local)
}

fn parse_us_record(record: &str, instrument: &Instrument) -> Result<Quote, SinaQuoteError> {
    let expected_code = instrument
        .sina_code()
        .ok_or(SinaQuoteError::UnsupportedMarket)?;
    let (lhs, rhs) = record.split_once('=').ok_or(SinaQuoteError::Fields)?;
    let Some((_, actual_code)) = lhs.trim().split_once("hq_str_") else {
        return Err(SinaQuoteError::WrongCode);
    };
    if !actual_code.trim().eq_ignore_ascii_case(&expected_code) {
        return Err(SinaQuoteError::WrongCode);
    }

    let payload = rhs
        .trim()
        .trim_end_matches(';')
        .trim()
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or(SinaQuoteError::Fields)?;
    if payload.trim().is_empty() {
        return Err(SinaQuoteError::NoQuote);
    }

    let fields: Vec<&str> = payload.split(',').map(str::trim).collect();
    // Legacy ParseUSStockData requires >= 35 fields (field[26] = prev close when len >= 36, else last).
    if fields.len() < 35 || fields[0].is_empty() {
        return Err(SinaQuoteError::Fields);
    }

    let price = parse_opt_nonneg(&fields, 1)?.ok_or(SinaQuoteError::Fields)?;
    let prev_close_idx = if fields.len() >= 36 {
        26
    } else {
        fields.len() - 1
    };
    let previous_close = parse_opt_nonneg(&fields, prev_close_idx)?;
    let open = parse_opt_nonneg(&fields, 5)?;
    let high = parse_opt_nonneg(&fields, 6)?;
    let low = parse_opt_nonneg(&fields, 7)?;

    let update_time = convert_sina_cst_to_et(fields[3])?;
    let regular_time = parse_sina_trade_time(fields[25], update_time).map(|time| {
        if time.timestamp() / 60 == update_time.timestamp() / 60 {
            update_time
        } else {
            time
        }
    });

    let computed_pair = if price > 0.0 {
        previous_close
            .filter(|p| *p > 0.0)
            .map(|prev| (price, prev))
    } else {
        None
    };
    let change = parse_opt_signed(&fields, 4)
        .map(|v| (v * 100.0).round() / 100.0)
        .or_else(|| computed_pair.map(|(p, prev)| ((p - prev) * 100.0).round() / 100.0));
    let change_percent = parse_opt_signed(&fields, 2).or_else(|| {
        computed_pair.map(|(p, prev)| (((p - prev) / prev) * 100_000.0).round() / 1_000.0)
    });

    let ext_price = parse_opt_nonneg(&fields, 21)?.filter(|p| *p > 0.0);
    let extended_quote = ext_price.map(|ext_p| {
        let ext_time = fields.get(24).copied().unwrap_or("").trim().to_string();
        let exchange_time = parse_sina_trade_time(&ext_time, update_time);
        let (session, label) = match exchange_time.map(|t| us_trading_phase(t, false)) {
            Some(TradingPhase::PreMarket) => ("pre", "盘前"),
            Some(TradingPhase::PostMarket) => ("post", "盘后"),
            _ => ("extended", "盘前/盘后"),
        };
        let ext_change_pct = parse_opt_signed(&fields, 22);
        let ext_change = parse_opt_signed(&fields, 23)
            .map(|v| (v * 100.0).round() / 100.0)
            .or_else(|| {
                if price > 0.0 {
                    Some(((ext_p - price) * 100.0).round() / 100.0)
                } else {
                    None
                }
            });
        ExtendedQuote {
            session,
            label,
            price: (ext_p * 100.0).round() / 100.0,
            change: ext_change,
            change_percent: ext_change_pct,
            time: ext_time,
            trading_date: exchange_time.map(|t| t.format("%Y-%m-%d").to_string()),
            exchange_time: exchange_time.map(|t| t.format("%H:%M:%S").to_string()),
        }
    });

    Ok(Quote {
        code: expected_code,
        ts_code: instrument.ts_code(),
        market: instrument.market.to_string(),
        kind: instrument.kind.to_string(),
        symbol: instrument.symbol.to_string(),
        name: fields[0].to_string(),
        source: SOURCE_LABEL,
        trading_date: regular_time.map(|t| t.format("%Y-%m-%d").to_string()),
        time: regular_time.map(|t| t.format("%H:%M:%S").to_string()),
        price: (price * 100.0).round() / 100.0,
        previous_close: previous_close.map(|v| (v * 100.0).round() / 100.0),
        open: open.map(|v| (v * 100.0).round() / 100.0),
        high: high.map(|v| (v * 100.0).round() / 100.0),
        low: low.map(|v| (v * 100.0).round() / 100.0),
        change,
        change_percent,
        volume_ratio: None,
        bids: Vec::new(),
        asks: Vec::new(),
        currency: "USD".to_string(),
        price_decimals: 2,
        volume_unit: "股".to_string(),
        timezone: "America/New_York".to_string(),
        has_orderbook: false,
        extended_quote,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPTURED_US_BATCH: &[u8] = include_bytes!("../tests/fixtures/sina-us-batch.gb18030");

    #[test]
    fn replays_captured_sina_us_batch_with_pre_market_and_est_conversion() {
        let aapl = Instrument::lookup("AAPL.US").unwrap();
        let nvda = Instrument::lookup("NVDA.US").unwrap();
        let tsla = Instrument::lookup("TSLA.US").unwrap();
        let baba = Instrument::lookup("BABA.US").unwrap();

        let req = build_request(&client().unwrap(), "gb_aapl,gb_nvda", 1764237761).unwrap();
        assert_eq!(
            req.url().as_str(),
            "http://hq.sinajs.cn/rn=1764237761&list=gb_aapl,gb_nvda"
        );
        assert_eq!(req.headers()[header::HOST], "hq.sinajs.cn");
        assert_eq!(req.headers()[header::REFERER], REFERER);

        let quotes = parse_batch(CAPTURED_US_BATCH, &[aapl, nvda, tsla, baba]).unwrap();
        assert_eq!(quotes.len(), 4);

        // AAPL: 2026-11-27 18:02:41 CST -> 2026-11-27 05:02:41 EST (winter, UTC-5)
        let q_aapl = &quotes[0];
        assert_eq!(q_aapl.ts_code, "AAPL.US");
        assert_eq!(q_aapl.code, "gb_aapl");
        assert_eq!(q_aapl.name, "苹果");
        assert_eq!(q_aapl.source, "新浪美股");
        assert_eq!(q_aapl.currency, "USD");
        assert_eq!(q_aapl.volume_unit, "股");
        assert_eq!(q_aapl.timezone, "America/New_York");
        assert!(!q_aapl.has_orderbook);
        assert_eq!(q_aapl.trading_date.as_deref(), Some("2026-11-25"));
        assert_eq!(q_aapl.time.as_deref(), Some("16:00:00"));
        assert_eq!(q_aapl.price, 355.58);
        assert_eq!(q_aapl.previous_close, Some(354.07));
        assert_eq!(q_aapl.change, Some(1.51));
        assert_eq!(q_aapl.change_percent, Some(0.43));
        let ext = q_aapl.extended_quote.as_ref().unwrap();
        assert_eq!(ext.session, "pre");
        assert_eq!(ext.label, "盘前");
        assert_eq!(ext.price, 359.20);
        assert_eq!(ext.change_percent, Some(1.02));
        assert_eq!(ext.time, "Nov 27 05:02AM EST");
        assert_eq!(ext.trading_date.as_deref(), Some("2026-11-27"));
        assert_eq!(ext.exchange_time.as_deref(), Some("05:02:00"));

        assert_eq!(quotes[1].ts_code, "NVDA.US");
        assert_eq!(quotes[1].price, 149.30);
        assert_eq!(quotes[1].change_percent, Some(-3.91));
        assert_eq!(quotes[1].extended_quote.as_ref().unwrap().price, 155.0);

        assert_eq!(quotes[2].ts_code, "TSLA.US");
        assert_eq!(quotes[3].ts_code, "BABA.US");
    }

    #[test]
    fn replays_legacy_regular_and_after_hours_us_records_with_edt_and_est() {
        let tsla = Instrument::lookup("TSLA.US").unwrap();
        // Legacy TestParseFullSingleStockData regular-hours TSLA sample (no extended quote)
        let regular_raw = "var hq_str_gb_tsla = \"特斯拉,268.8472,-5.55,2025-03-04 22:52:56,-15.8028,270.9300,278.2800,268.1000,488.5400,138.8030,23618295,88214389,864751599149,2.23,120.550000,0.00,0.00,0.00,0.00,3216517037,61,0.0000,0.00,0.00,,Mar 04 09:52AM EST,284.6500,0,1,2025,6458502467.0000,0.0000,0.0000,0.0000,0.0000,284.6500\";";
        let encoded = GB18030.encode(regular_raw).0;
        let q = parse_single(&encoded, &tsla).unwrap();
        assert_eq!(q.trading_date.as_deref(), Some("2025-03-04"));
        assert_eq!(q.time.as_deref(), Some("09:52:56"));
        assert_eq!(q.price, 268.85);
        assert_eq!(q.previous_close, Some(284.65));
        assert_eq!(q.extended_quote, None);

        // Summer EDT after-hours sample: 2026-07-16 05:15:00 CST -> 2026-07-15 17:15:00 EDT (UTC-4, previous calendar day!)
        let goog = Instrument::lookup("GOOG.US").unwrap();
        let after_raw = "var hq_str_gb_goog=\"谷歌,170.2100,-2.57,2026-07-16 05:15:00,-4.4900,175.9400,176.5900,169.7520,208.7000,130.9500,25930485,17083496,2074859900000,8.13,20.940000,0.00,0.00,0.20,0.00,12190000000,71,170.2000,-0.01,-0.01,Jul 15 05:15PM EDT,Jul 15 04:00PM EDT,174.7000,2917444,1,2026,4456143849.0000,176.1200,163.7039,496605933.1411,170.2100,174.7000\";";
        let after_bytes = GB18030.encode(after_raw).0;
        let q_after = parse_single(&after_bytes, &goog).unwrap();
        assert_eq!(q_after.trading_date.as_deref(), Some("2026-07-15"));
        assert_eq!(q_after.time.as_deref(), Some("16:00:00"));
        let ext = q_after.extended_quote.unwrap();
        assert_eq!(ext.session, "post");
        assert_eq!(ext.label, "盘后");
        assert_eq!(ext.price, 170.20);
        assert_eq!(ext.exchange_time.as_deref(), Some("17:15:00"));
        assert_eq!(ext.change_percent, Some(-0.01));

        // Rejects empty quote, wrong code, and non-US instruments
        assert_eq!(
            parse_single(b"var hq_str_gb_tsla=\"\";", &tsla).unwrap_err(),
            SinaQuoteError::NoQuote
        );
        assert_eq!(
            parse_single(&encoded, &goog).unwrap_err(),
            SinaQuoteError::WrongCode
        );
        let cn = Instrument::lookup("002241.SZ").unwrap();
        assert_eq!(
            parse_single(&encoded, &cn).unwrap_err(),
            SinaQuoteError::UnsupportedMarket
        );
    }

    #[tokio::test]
    #[ignore = "makes a read-only batch request to Sina US quotes"]
    async fn live_sina_us_batch_quote() {
        let aapl = Instrument::lookup("AAPL.US").unwrap();
        let nvda = Instrument::lookup("NVDA.US").unwrap();
        let batch = fetch_batch_detailed(&client().unwrap(), &[aapl, nvda])
            .await
            .unwrap();
        assert_eq!(batch.quotes.len(), 2);
        println!("{batch:#?}");
    }
}
