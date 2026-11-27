use std::{
    collections::{HashMap, HashSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::NaiveDateTime;
use encoding_rs::GB18030;
use reqwest::{Client, Request, header};
use serde::Serialize;
use thiserror::Error;

use crate::instrument::Instrument;

const ENDPOINT: &str = "http://qt.gtimg.cn/";
const REFERER: &str = "https://gu.qq.com/";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/119.0.0.0 Safari/537.36 Edg/119.0.0.0";
const BATCH_CHUNK_SIZE: usize = 100;

#[derive(Clone, Serialize, Debug, PartialEq)]
pub struct BookLevel {
    pub price: Option<f64>,
    pub lots: Option<f64>,
}

#[derive(Clone, Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub code: String,
    pub ts_code: String,
    pub market: String,
    pub kind: String,
    pub symbol: String,
    pub name: String,
    pub source: &'static str,
    pub trading_date: String,
    pub time: String,
    pub price: f64,
    pub previous_close: Option<f64>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub change: Option<f64>,
    pub change_percent: Option<f64>,
    pub volume_ratio: Option<f64>,
    pub bids: Vec<BookLevel>,
    pub asks: Vec<BookLevel>,
}

impl Quote {
    /// Legacy effective price for alert evaluation: `price > 0 ? price : ask1 > 0 ? ask1 : bid1`.
    /// Intentionally does not fall back to `previous_close` so stale/zero auction ticks never falsely trigger alerts.
    pub fn effective_price(&self) -> Option<f64> {
        let ask1 = self.asks.first().and_then(|level| level.price);
        let bid1 = self.bids.first().and_then(|level| level.price);
        [Some(self.price), ask1, bid1]
            .into_iter()
            .flatten()
            .find(|price| price.is_finite() && *price > 0.0)
    }

    pub fn storage_key(&self) -> String {
        format!("{}:{}:{}", self.market, self.kind, self.symbol)
    }
}

#[derive(Debug, Error, PartialEq)]
pub enum ParseError {
    #[error("腾讯行情未返回该标的的报价。")]
    NoQuote,
    #[error("腾讯行情的 GB18030 解码失败。")]
    Encoding,
    #[error("腾讯行情返回了错误的标的代码。")]
    WrongCode,
    #[error("腾讯行情的报价字段格式异常。")]
    Fields,
}

pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .retry(reqwest::retry::never())
        .build()
}

fn request(client: &Client, codes_csv: &str, timestamp: u64) -> reqwest::Result<Request> {
    let timestamp = timestamp.to_string();
    client
        .get(ENDPOINT)
        .query(&[("_", timestamp.as_str()), ("q", codes_csv)])
        .header(header::HOST, "qt.gtimg.cn")
        .header(header::REFERER, REFERER)
        .header(header::USER_AGENT, USER_AGENT)
        .build()
}

pub async fn fetch(client: &Client, instrument: Instrument) -> Result<Quote, String> {
    let code = instrument.tencent_code();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("读取系统时间失败（{error}）。"))?
        .as_secs();
    let request = request(client, &code, timestamp)
        .map_err(|error| format!("构造腾讯行情请求失败（{error}）。"))?;
    let response = client.execute(request).await.map_err(|error| {
        if error.is_timeout() {
            "腾讯行情请求超时，请重试。".to_string()
        } else {
            format!("连接腾讯行情失败（{error}）。")
        }
    })?;
    if !response.status().is_success() {
        return Err(format!(
            "腾讯行情返回 HTTP {}。",
            response.status().as_u16()
        ));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("读取腾讯行情响应失败（{error}）。"))?;
    parse_single(&bytes, instrument).map_err(|error| error.to_string())
}

#[derive(Clone, Debug, PartialEq)]
pub struct BatchQuoteResult {
    pub quotes: Vec<Quote>,
    pub requested_keys: Vec<String>,
    pub missing_keys: Vec<String>,
    pub partial_error: Option<String>,
}

pub async fn fetch_batch(
    client: &Client,
    instruments: &[Instrument],
) -> Result<Vec<Quote>, String> {
    fetch_batch_detailed(client, instruments)
        .await
        .map(|batch| batch.quotes)
}

pub async fn fetch_batch_detailed(
    client: &Client,
    instruments: &[Instrument],
) -> Result<BatchQuoteResult, String> {
    let mut unique = Vec::with_capacity(instruments.len());
    let mut seen = HashSet::with_capacity(instruments.len());
    for &instrument in instruments {
        if seen.insert((instrument.market, instrument.kind, instrument.symbol)) {
            unique.push(instrument);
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

    let requested_keys: Vec<String> = unique.iter().map(|i| i.storage_key()).collect();
    let mut all_quotes = Vec::with_capacity(unique.len());
    let mut last_error: Option<String> = None;

    for chunk in unique.chunks(BATCH_CHUNK_SIZE) {
        let codes_csv = chunk
            .iter()
            .map(|inst| inst.tencent_code())
            .collect::<Vec<_>>()
            .join(",");
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("读取系统时间失败（{error}）。"))?
            .as_secs();
        let req = request(client, &codes_csv, timestamp)
            .map_err(|error| format!("构造腾讯批量行情请求失败（{error}）。"))?;
        let response = match client.execute(req).await {
            Ok(resp) => resp,
            Err(error) => {
                last_error = Some(if error.is_timeout() {
                    "腾讯行情请求超时，请重试。".to_string()
                } else {
                    format!("连接腾讯行情失败（{error}）。")
                });
                continue;
            }
        };
        if !response.status().is_success() {
            last_error = Some(format!(
                "腾讯行情返回 HTTP {}。",
                response.status().as_u16()
            ));
            continue;
        }
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => {
                last_error = Some(format!("读取腾讯行情响应失败（{error}）。"));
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
    let partial_error =
        if !missing_keys.is_empty() {
            Some(last_error.unwrap_or_else(|| {
                format!("本轮批量刷新有 {} 只标的未返回报价。", missing_keys.len())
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

fn parse_single(bytes: &[u8], instrument: Instrument) -> Result<Quote, ParseError> {
    let text = GB18030
        .decode_without_bom_handling_and_without_replacement(bytes)
        .ok_or(ParseError::Encoding)?;
    let record = text
        .split(';')
        .map(str::trim)
        .find(|record| !record.is_empty())
        .ok_or(ParseError::NoQuote)?;
    parse_record(record, instrument)
}

pub fn parse_batch(bytes: &[u8], expected: &[Instrument]) -> Result<Vec<Quote>, ParseError> {
    let text = GB18030
        .decode_without_bom_handling_and_without_replacement(bytes)
        .ok_or(ParseError::Encoding)?;

    let by_key: HashMap<String, Instrument> = expected
        .iter()
        .map(|&inst| (format!("v_{}", inst.tencent_code()), inst))
        .collect();

    let mut parsed_by_key: HashMap<String, Quote> = HashMap::with_capacity(expected.len());
    for record in text.split(';').map(str::trim).filter(|r| !r.is_empty()) {
        let Some((key, _)) = record.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let Some(&instrument) = by_key.get(key) else {
            continue;
        };
        if let Ok(quote) = parse_record(record, instrument) {
            parsed_by_key.insert(instrument.tencent_code(), quote);
        }
    }

    if parsed_by_key.is_empty() {
        return Err(ParseError::NoQuote);
    }

    // Preserve requested order.
    let mut ordered = Vec::with_capacity(parsed_by_key.len());
    for inst in expected {
        if let Some(quote) = parsed_by_key.remove(&inst.tencent_code()) {
            ordered.push(quote);
        }
    }
    Ok(ordered)
}

fn parse_record(record: &str, instrument: Instrument) -> Result<Quote, ParseError> {
    let code = instrument.tencent_code();
    let (key, values) = record.split_once('=').ok_or(ParseError::Fields)?;
    if key.trim() != format!("v_{code}") {
        return Err(ParseError::WrongCode);
    }
    let values = values
        .trim()
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .ok_or(ParseError::Fields)?;
    if matches!(values.trim(), "" | "none") {
        return Err(ParseError::NoQuote);
    }

    // Empty slots are significant, including the tick trade summary at index 29.
    let fields: Vec<_> = values.split('~').map(str::trim).collect();
    if fields.len() < 35 || fields[1].is_empty() {
        return Err(ParseError::Fields);
    }
    if fields[2] != instrument.symbol {
        return Err(ParseError::WrongCode);
    }
    let datetime = fields[30];
    if datetime.len() != 14 || !datetime.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ParseError::Fields);
    }
    let datetime =
        NaiveDateTime::parse_from_str(datetime, "%Y%m%d%H%M%S").map_err(|_| ParseError::Fields)?;
    let number = |index: usize| -> Result<Option<f64>, ParseError> {
        let Some(value) = fields.get(index).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let number: f64 = value.parse().map_err(|_| ParseError::Fields)?;
        if !number.is_finite() || number < 0.0 {
            return Err(ParseError::Fields);
        }
        Ok(Some(number))
    };
    let book = |first| {
        (first..first + 10)
            .step_by(2)
            .map(|index| {
                Ok(BookLevel {
                    price: number(index)?,
                    lots: number(index + 1)?,
                })
            })
            .collect::<Result<Vec<_>, ParseError>>()
    };

    let price = number(3)?.ok_or(ParseError::Fields)?;
    let previous_close = number(4)?;
    let bids = book(9)?;
    let asks = book(19)?;
    // The legacy watchlist derives its change from these prices, in this order.
    let comparison_price = [Some(price), asks[0].price, bids[0].price, previous_close]
        .into_iter()
        .flatten()
        .find(|price| *price > 0.0);
    let change = comparison_price.zip(previous_close.filter(|price| *price > 0.0));

    Ok(Quote {
        code,
        ts_code: instrument.ts_code(),
        market: instrument.market.to_string(),
        kind: instrument.kind.to_string(),
        symbol: instrument.symbol.to_string(),
        name: fields[1].into(),
        source: "腾讯行情",
        trading_date: datetime.format("%Y-%m-%d").to_string(),
        time: datetime.format("%H:%M:%S").to_string(),
        price,
        previous_close,
        open: number(5)?,
        high: number(33)?,
        low: number(34)?,
        change: change.map(|(price, close)| ((price - close) * 100.0).round() / 100.0),
        change_percent: change
            .map(|(price, close)| (((price - close) / close) * 100_000.0).round() / 1_000.0),
        volume_ratio: number(49)?,
        bids,
        asks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::SAMPLE;

    // Legacy TestParseTxStockData active SZ case, encoded to GB18030.
    const SAMPLE_BYTES: &[u8] = include_bytes!("../tests/fixtures/tencent-sz002241.gb18030");
    // Captured live multi-stock batch GB18030 response (`sz002241,sh600519`).
    const BATCH_SAMPLE_BYTES: &[u8] =
        include_bytes!("../tests/fixtures/tencent-batch-sz002241-sh600519.gb18030");

    #[test]
    fn replays_legacy_request_and_response() {
        for input in ["002241.SZ", "sz002241", "002241", "歌尔股份", "gegf"] {
            let instrument = Instrument::lookup(input).unwrap();
            assert_eq!(instrument.symbol, "002241");
            assert_eq!(instrument.tencent_code(), "sz002241");
        }
        let request = request(&client().unwrap(), "sz002241", 1746754929).unwrap();
        assert_eq!(request.method(), reqwest::Method::GET);
        assert_eq!(
            request.url().as_str(),
            "http://qt.gtimg.cn/?_=1746754929&q=sz002241"
        );
        assert_eq!(request.headers()[header::HOST], "qt.gtimg.cn");
        assert_eq!(request.headers()[header::REFERER], REFERER);
        assert_eq!(request.headers()[header::USER_AGENT], USER_AGENT);

        let quote = parse_single(SAMPLE_BYTES, SAMPLE).unwrap();
        assert_eq!(quote.code, "sz002241");
        assert_eq!(quote.ts_code, "002241.SZ");
        assert_eq!(quote.name, "歌尔股份");
        assert_eq!(quote.trading_date, "2025-05-09");
        assert_eq!(quote.time, "09:42:09");
        assert_eq!(quote.price, 21.92);
        assert_eq!(quote.effective_price(), Some(21.92));
        assert_eq!(quote.previous_close, Some(22.27));
        assert_eq!(quote.open, Some(22.14));
        assert_eq!(quote.high, Some(22.16));
        assert_eq!(quote.low, Some(21.84));
        assert_eq!(quote.volume_ratio, Some(2.57));
        assert_eq!(quote.change, Some(-0.35));
        assert_eq!(quote.change_percent, Some(-1.572));
        let price_and_lots = |levels: &[BookLevel]| -> Vec<_> {
            levels
                .iter()
                .map(|level| (level.price.unwrap(), level.lots.unwrap()))
                .collect()
        };
        assert_eq!(
            price_and_lots(&quote.bids),
            [
                (21.91, 25.0),
                (21.90, 961.0),
                (21.89, 257.0),
                (21.88, 748.0),
                (21.87, 665.0)
            ]
        );
        assert_eq!(
            price_and_lots(&quote.asks),
            [
                (21.92, 86.0),
                (21.93, 168.0),
                (21.94, 556.0),
                (21.95, 171.0),
                (21.96, 85.0)
            ]
        );
    }

    #[test]
    fn distinguishes_no_quote_bad_bytes_and_wrong_code() {
        assert_eq!(
            parse_single(b"v_sz002241=\"\";", SAMPLE).unwrap_err(),
            ParseError::NoQuote
        );
        assert_eq!(
            parse_single(b"\x81", SAMPLE).unwrap_err(),
            ParseError::Encoding
        );
        let sh_inst = Instrument::lookup("600519.SH").unwrap();
        assert_eq!(
            parse_single(SAMPLE_BYTES, sh_inst).unwrap_err(),
            ParseError::WrongCode
        );
        let other_sz = Instrument::lookup("000001.SZ").unwrap();
        assert_eq!(
            parse_single(SAMPLE_BYTES, other_sz).unwrap_err(),
            ParseError::WrongCode
        );
    }

    #[test]
    fn keeps_blank_and_zero_prices_distinct() {
        let text = GB18030.decode_without_bom_handling(SAMPLE_BYTES).0;
        let adjusted = text.replace("~21.92~22.27~22.14~", "~0.00~22.27~~");
        let encoded = GB18030.encode(&adjusted).0;
        let quote = parse_single(&encoded, SAMPLE).unwrap();
        assert_eq!(quote.open, None);
        assert_eq!(quote.price, 0.0);
        // Effective price falls back to ask1 (21.92) when price is 0.00
        assert_eq!(quote.effective_price(), Some(21.92));
        assert_eq!(quote.change, Some(-0.35));
        assert_eq!(quote.high, Some(22.16));

        // When price, ask1, and bid1 are all 0.00, effective_price is None (does NOT fall back to prevClose)
        let zero_all = text
            .replace("~21.92~22.27~22.14~", "~0.00~22.27~0.00~")
            .replace("~21.91~25~", "~0.00~0~")
            .replace("~21.92~86~", "~0.00~0~");
        let zero_encoded = GB18030.encode(&zero_all).0;
        let zero_quote = parse_single(&zero_encoded, SAMPLE).unwrap();
        assert_eq!(zero_quote.effective_price(), None);
        assert_eq!(zero_quote.change, Some(0.0));
    }

    #[test]
    fn parses_multi_stock_batch_gb18030_and_skips_empty_slots() {
        let moutai = Instrument::lookup("600519.SH").unwrap();
        let pingan = Instrument::lookup("000001.SZ").unwrap();
        let sz_text = GB18030.decode_without_bom_handling(SAMPLE_BYTES).0;
        let sh_record = "v_sh600519=\"1~贵州茅台~600519~1548.60~1523.80~1528.00~21000~11000~10000~1548.50~5~1548.40~8~1548.30~12~1548.20~3~1548.10~6~1548.60~4~1548.70~9~1548.80~7~1548.90~11~1549.00~20~~20261127101501~24.80~1.63~1556.00~1525.10~1548.60/21000/3240000000~21000~324000~0.17~22.50~~1556.00~1525.10~2.03~19450.00~19450.00~8.50~1676.18~1371.42~1.12~0~1542.00~22.50~22.10\";";
        let empty_record = "v_sz000001=\"\";";
        let combined = format!("{sh_record}\n{empty_record}\n{sz_text}");
        let encoded = GB18030.encode(&combined).0;

        let req = request(&client().unwrap(), "sz002241,sz000001,sh600519", 1746754929).unwrap();
        assert_eq!(
            req.url().as_str(),
            "http://qt.gtimg.cn/?_=1746754929&q=sz002241%2Csz000001%2Csh600519"
        );

        let quotes = parse_batch(&encoded, &[SAMPLE, pingan, moutai]).unwrap();
        assert_eq!(quotes.len(), 2);
        // Preserves requested order: 002241.SZ then 600519.SH (000001.SZ skipped as NoQuote)
        assert_eq!(quotes[0].ts_code, "002241.SZ");
        assert_eq!(quotes[0].price, 21.92);
        assert_eq!(quotes[1].ts_code, "600519.SH");
        assert_eq!(quotes[1].name, "贵州茅台");
        assert_eq!(quotes[1].price, 1548.60);
        assert_eq!(quotes[1].change, Some(24.80));
        assert_eq!(quotes[1].volume_ratio, Some(1.12));

        // Replay captured live multi-stock GB18030 batch response
        let live_replay = parse_batch(BATCH_SAMPLE_BYTES, &[SAMPLE, moutai]).unwrap();
        assert_eq!(live_replay.len(), 2);
        assert_eq!(live_replay[0].ts_code, "002241.SZ");
        assert_eq!(live_replay[0].name, "歌尔股份");
        assert!(live_replay[0].price > 0.0);
        assert_eq!(live_replay[1].ts_code, "600519.SH");
        assert_eq!(live_replay[1].name, "贵州茅台");
        assert!(live_replay[1].price > 0.0);
    }

    #[tokio::test]
    #[ignore = "makes a read-only request to Tencent"]
    async fn live_tencent_quote() {
        let quote = fetch(&client().unwrap(), SAMPLE).await.unwrap();
        assert_eq!(quote.code, "sz002241");
        println!("{quote:#?}");
    }

    #[tokio::test]
    #[ignore = "makes a read-only batch request to Tencent"]
    async fn live_tencent_batch_quote() {
        let moutai = Instrument::lookup("600519.SH").unwrap();
        let catl = Instrument::lookup("300750.SZ").unwrap();
        let quotes = fetch_batch(&client().unwrap(), &[SAMPLE, moutai, catl])
            .await
            .unwrap();
        assert_eq!(quotes.len(), 3);
        println!("{quotes:#?}");
    }
}
