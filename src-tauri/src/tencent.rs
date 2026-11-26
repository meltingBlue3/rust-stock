use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::NaiveDateTime;
use encoding_rs::GB18030;
use reqwest::{Client, Request, header};
use serde::Serialize;
use thiserror::Error;

use crate::instrument::Instrument;

const ENDPOINT: &str = "http://qt.gtimg.cn/";
const REFERER: &str = "https://gu.qq.com/";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/119.0.0.0 Safari/537.36 Edg/119.0.0.0";

#[derive(Serialize, Debug, PartialEq)]
pub(crate) struct BookLevel {
    pub price: Option<f64>,
    pub lots: Option<f64>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Quote {
    pub code: String,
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

#[derive(Debug, Error, PartialEq)]
enum ParseError {
    #[error("腾讯行情未返回该标的的报价。")]
    NoQuote,
    #[error("腾讯行情的 GB18030 解码失败。")]
    Encoding,
    #[error("腾讯行情返回了错误的标的代码。")]
    WrongCode,
    #[error("腾讯行情的报价字段格式异常。")]
    Fields,
}

pub(crate) fn client() -> reqwest::Result<Client> {
    Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .retry(reqwest::retry::never())
        .build()
}

fn request(client: &Client, code: &str, timestamp: u64) -> reqwest::Result<Request> {
    let timestamp = timestamp.to_string();
    client
        .get(ENDPOINT)
        .query(&[("_", timestamp.as_str()), ("q", code)])
        .header(header::HOST, "qt.gtimg.cn")
        .header(header::REFERER, REFERER)
        .header(header::USER_AGENT, USER_AGENT)
        .build()
}

pub(crate) async fn fetch(client: &Client, instrument: Instrument) -> Result<Quote, String> {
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
    parse(&bytes, &code, instrument.symbol).map_err(|error| error.to_string())
}

fn parse(bytes: &[u8], code: &str, symbol: &str) -> Result<Quote, ParseError> {
    let text = GB18030
        .decode_without_bom_handling_and_without_replacement(bytes)
        .ok_or(ParseError::Encoding)?;
    let record = text
        .split(';')
        .map(str::trim)
        .find(|record| !record.is_empty())
        .ok_or(ParseError::NoQuote)?;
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
    if fields[2] != symbol {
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
        code: code.into(),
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

        let quote = parse(SAMPLE_BYTES, "sz002241", "002241").unwrap();
        assert_eq!(quote.code, "sz002241");
        assert_eq!(quote.name, "歌尔股份");
        assert_eq!(quote.trading_date, "2025-05-09");
        assert_eq!(quote.time, "09:42:09");
        assert_eq!(quote.price, 21.92);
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
            parse(b"v_sz002241=\"\";", "sz002241", "002241").unwrap_err(),
            ParseError::NoQuote
        );
        assert_eq!(
            parse(b"\x81", "sz002241", "002241").unwrap_err(),
            ParseError::Encoding
        );
        assert_eq!(
            parse(SAMPLE_BYTES, "sh002241", "002241").unwrap_err(),
            ParseError::WrongCode
        );
        assert_eq!(
            parse(SAMPLE_BYTES, "sz002241", "002242").unwrap_err(),
            ParseError::WrongCode
        );
    }

    #[test]
    fn keeps_blank_and_zero_prices_distinct() {
        let text = GB18030.decode_without_bom_handling(SAMPLE_BYTES).0;
        let adjusted = text.replace("~21.92~22.27~22.14~", "~0.00~22.27~~");
        let encoded = GB18030.encode(&adjusted).0;
        let quote = parse(&encoded, "sz002241", "002241").unwrap();
        assert_eq!(quote.open, None);
        assert_eq!(quote.price, 0.0);
        assert_eq!(quote.change, Some(-0.35));
        assert_eq!(quote.high, Some(22.16));
    }

    #[tokio::test]
    #[ignore = "makes a read-only request to Tencent"]
    async fn live_tencent_quote() {
        let quote = fetch(&client().unwrap(), SAMPLE).await.unwrap();
        assert_eq!(quote.code, "sz002241");
        println!("{quote:#?}");
    }
}
