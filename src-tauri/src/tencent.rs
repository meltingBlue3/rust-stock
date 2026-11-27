use std::{
    collections::{HashMap, HashSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::{NaiveDateTime, TimeZone, Utc};
use encoding_rs::GB18030;
use reqwest::{Client, Request, header};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::{instrument::Instrument, sina_quote};

const ENDPOINT: &str = "http://qt.gtimg.cn/";
const REFERER: &str = "https://gu.qq.com/";
const GLOBAL_INDEX_RANK_URL: &str =
    "https://proxy.finance.qq.com/ifzqgtimg/appstock/app/rank/indexRankDetail2";
const GLOBAL_INDEX_REFERER: &str = "https://stockapp.finance.qq.com/mstats";
const MINUTE_QUERY_URL: &str = "https://web.ifzq.gtimg.cn/appstock/app/minute/query";
const US_MINUTE_QUERY_URL: &str = "https://web.ifzq.gtimg.cn/appstock/app/UsMinute/query";
const EASTMONEY_SNAPSHOT_URL: &str = "https://push2.eastmoney.com/api/qt/stock/get";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/119.0.0.0 Safari/537.36 Edg/119.0.0.0";
const BATCH_CHUNK_SIZE: usize = 100;

#[derive(Clone, Serialize, Debug, PartialEq)]
pub struct BookLevel {
    pub price: Option<f64>,
    pub lots: Option<f64>,
}

#[derive(Clone, Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtendedQuote {
    pub session: &'static str,
    pub label: &'static str,
    pub price: f64,
    pub change: Option<f64>,
    pub change_percent: Option<f64>,
    pub time: String,
    pub trading_date: Option<String>,
    pub exchange_time: Option<String>,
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
    pub trading_date: Option<String>,
    pub time: Option<String>,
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
    pub currency: String,
    pub price_decimals: u8,
    pub volume_unit: String,
    pub timezone: String,
    pub has_orderbook: bool,
    pub extended_quote: Option<ExtendedQuote>,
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
    #[error("该标的不支持腾讯实时行情接口。")]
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

pub async fn fetch(client: &Client, instrument: &Instrument) -> Result<Quote, String> {
    let code = instrument
        .tencent_code()
        .ok_or_else(|| ParseError::UnsupportedMarket.to_string())?;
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
    for instrument in instruments {
        if instrument.tencent_code().is_none() {
            continue;
        }
        if seen.insert(instrument.storage_key()) {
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
            .filter_map(Instrument::tencent_code)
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

/// Fetches global index quotes from Tencent `indexRankDetail2` and supplements indices
/// that also have direct `qt.gtimg.cn` codes (`100.NDX`, `100.HSTECH`, `100.HSCEI`, etc.)
/// so full OHLC and timestamps are returned where available.
pub async fn fetch_global_indices_detailed(
    client: &Client,
    instruments: &[Instrument],
) -> Result<BatchQuoteResult, String> {
    let mut unique = Vec::new();
    let mut seen = HashSet::new();
    for inst in instruments {
        if inst.market == "GLOBAL" && seen.insert(inst.storage_key()) {
            unique.push(inst.clone());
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
    let mut by_key: HashMap<String, Quote> = HashMap::new();
    let mut errors: Vec<String> = Vec::new();

    // 1. Direct Tencent qt.gtimg.cn for global indices with full OHLC + timestamps (HSI/HSTECH/HSCEI/NDX/DJI/IXIC/INX)
    let tx_supported: Vec<Instrument> = unique
        .iter()
        .filter(|i| i.tencent_code().is_some())
        .cloned()
        .collect();
    if !tx_supported.is_empty() {
        match fetch_batch_detailed(client, &tx_supported).await {
            Ok(batch) => {
                for q in batch.quotes {
                    by_key.insert(q.storage_key(), q);
                }
            }
            Err(err) => errors.push(err),
        }
    }

    // 2. Tencent `indexRankDetail2` covers European/Asian global indices (N225/KS11/FTSE/GDAXI/FCHI)
    //    and acts as fallback for DJI/IXIC/SPX/HSI.
    let need_rank: Vec<Instrument> = unique
        .iter()
        .filter(|i| !by_key.contains_key(&i.storage_key()) && i.global_rank_code().is_some())
        .cloned()
        .collect();
    if !need_rank.is_empty() {
        match fetch_global_rank_json(client, &need_rank).await {
            Ok(quotes) => {
                for q in quotes {
                    by_key.entry(q.storage_key()).or_insert(q);
                }
            }
            Err(err) => errors.push(err),
        }
    }

    let mut ordered = Vec::with_capacity(by_key.len());
    for inst in &unique {
        if let Some(q) = by_key.remove(&inst.storage_key()) {
            ordered.push(q);
        }
    }

    if ordered.is_empty() && !errors.is_empty() {
        return Err(errors.join("；"));
    }

    let returned_keys: HashSet<String> = ordered.iter().map(Quote::storage_key).collect();
    let missing_keys: Vec<String> = requested_keys
        .iter()
        .filter(|k| !returned_keys.contains(*k))
        .cloned()
        .collect();
    let partial_error = if !missing_keys.is_empty() {
        Some(if errors.is_empty() {
            format!("{} 只海外指数暂未返回报价。", missing_keys.len())
        } else {
            errors.join("；")
        })
    } else {
        None
    };

    Ok(BatchQuoteResult {
        quotes: ordered,
        requested_keys,
        missing_keys,
        partial_error,
    })
}

async fn fetch_global_rank_json(
    client: &Client,
    instruments: &[Instrument],
) -> Result<Vec<Quote>, String> {
    let resp = client
        .get(GLOBAL_INDEX_RANK_URL)
        .header(header::REFERER, GLOBAL_INDEX_REFERER)
        .header(header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("连接腾讯全球指数接口失败（{e}）。"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "腾讯全球指数接口返回 HTTP {}。",
            resp.status().as_u16()
        ));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取腾讯全球指数响应失败（{e}）。"))?;
    parse_global_indices_rank(&bytes, instruments).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct GlobalRankResponse {
    data: Option<HashMap<String, Value>>,
}

#[derive(Deserialize)]
struct GlobalRankRow {
    #[serde(default)]
    code: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    zxj: String,
    #[serde(default)]
    zdf: String,
}

pub fn parse_global_indices_rank(
    bytes: &[u8],
    expected: &[Instrument],
) -> Result<Vec<Quote>, ParseError> {
    let parsed: GlobalRankResponse =
        serde_json::from_slice(bytes).map_err(|_| ParseError::Fields)?;
    let Some(regions) = parsed.data else {
        return Err(ParseError::NoQuote);
    };

    let mut rows_by_code: HashMap<String, GlobalRankRow> = HashMap::new();
    for val in regions.values() {
        let Some(arr) = val.as_array() else {
            continue;
        };
        for item in arr {
            if let Ok(row) = serde_json::from_value::<GlobalRankRow>(item.clone()) {
                let code_key = row.code.trim().to_ascii_uppercase();
                if !code_key.is_empty() {
                    rows_by_code.entry(code_key).or_insert(row);
                }
            }
        }
    }

    let mut quotes = Vec::new();
    for inst in expected {
        let Some(rank_code) = inst.global_rank_code() else {
            continue;
        };
        let Some(row) = rows_by_code.get(rank_code) else {
            continue;
        };
        let Ok(price) = row.zxj.trim().parse::<f64>() else {
            continue;
        };
        if !price.is_finite() || price <= 0.0 {
            continue;
        }
        let change_percent = row.zdf.trim().parse::<f64>().ok().filter(|v| v.is_finite());
        let previous_close = change_percent.and_then(|pct| {
            let denom = 1.0 + pct / 100.0;
            (denom > 0.0).then(|| ((price / denom) * 100.0).round() / 100.0)
        });
        let change = previous_close.map(|prev| ((price - prev) * 100.0).round() / 100.0);

        quotes.push(Quote {
            code: inst.symbol.to_string(),
            ts_code: inst.ts_code(),
            market: inst.market.to_string(),
            kind: inst.kind.to_string(),
            symbol: inst.symbol.to_string(),
            name: if row.name.trim().is_empty() {
                inst.name.to_string()
            } else {
                row.name.trim().to_string()
            },
            source: "腾讯全球指数",
            // The ranking endpoint does not provide an exchange timestamp.
            trading_date: None,
            time: None,
            price: (price * 100.0).round() / 100.0,
            previous_close,
            open: None,
            high: None,
            low: None,
            change,
            change_percent,
            volume_ratio: None,
            bids: Vec::new(),
            asks: Vec::new(),
            currency: String::new(),
            price_decimals: 2,
            volume_unit: String::new(),
            timezone: inst.timezone.to_string(),
            has_orderbook: false,
            extended_quote: None,
        });
    }

    if quotes.is_empty() {
        return Err(ParseError::NoQuote);
    }
    Ok(quotes)
}

#[derive(Deserialize)]
struct EastMoneySnapshotResp {
    #[serde(default)]
    rc: i64,
    data: Option<EastMoneySnapshotData>,
}

#[derive(Deserialize)]
struct EastMoneySnapshotData {
    #[serde(default)]
    f43: Option<f64>,
    #[serde(default)]
    f44: Option<f64>,
    #[serde(default)]
    f45: Option<f64>,
    #[serde(default)]
    f46: Option<f64>,
    #[serde(default)]
    f57: String,
    #[serde(default)]
    f58: String,
    #[serde(default)]
    f60: Option<f64>,
    #[serde(default)]
    f86: Option<i64>,
    #[serde(default)]
    f169: Option<f64>,
    #[serde(default)]
    f170: Option<f64>,
}

pub fn parse_eastmoney_csi_snapshot(
    bytes: &[u8],
    instrument: &Instrument,
) -> Result<Quote, ParseError> {
    let parsed: EastMoneySnapshotResp =
        serde_json::from_slice(bytes).map_err(|_| ParseError::Fields)?;
    if parsed.rc != 0 {
        return Err(ParseError::NoQuote);
    }
    let Some(data) = parsed.data else {
        return Err(ParseError::NoQuote);
    };
    if !data.f57.is_empty() && data.f57.trim() != instrument.symbol.as_ref() {
        return Err(ParseError::WrongCode);
    }
    let scale = |v: Option<f64>| {
        v.filter(|x| x.is_finite())
            .map(|x| ((x / 100.0) * 100.0).round() / 100.0)
    };
    let price = scale(data.f43).ok_or(ParseError::Fields)?;
    let previous_close = scale(data.f60);
    let open = scale(data.f46);
    let high = scale(data.f44);
    let low = scale(data.f45);
    let change = scale(data.f169);
    let change_percent = data
        .f170
        .filter(|x| x.is_finite())
        .map(|x| (x * 10.0).round() / 1_000.0);
    let dt_bj = data
        .f86
        .and_then(|ts| Utc.timestamp_opt(ts, 0).single())
        .map(|ts| ts.with_timezone(&chrono_tz::Asia::Shanghai));

    Ok(Quote {
        code: instrument.eastmoney_secid(),
        ts_code: instrument.ts_code(),
        market: instrument.market.to_string(),
        kind: instrument.kind.to_string(),
        symbol: instrument.symbol.to_string(),
        name: if data.f58.trim().is_empty() {
            instrument.name.to_string()
        } else {
            data.f58.trim().to_string()
        },
        source: "东财快照",
        trading_date: dt_bj.map(|t| t.format("%Y-%m-%d").to_string()),
        time: dt_bj.map(|t| t.format("%H:%M:%S").to_string()),
        price,
        previous_close,
        open,
        high,
        low,
        change,
        change_percent,
        volume_ratio: None,
        bids: Vec::new(),
        asks: Vec::new(),
        currency: String::new(),
        price_decimals: 2,
        volume_unit: "手".to_string(),
        timezone: "Asia/Shanghai".to_string(),
        has_orderbook: false,
        extended_quote: None,
    })
}

async fn fetch_csi_snapshot(client: &Client, instrument: &Instrument) -> Result<Quote, String> {
    let secid = instrument.eastmoney_secid();
    let resp = client
        .get(EASTMONEY_SNAPSHOT_URL)
        .timeout(Duration::from_secs(5))
        .query(&[
            ("secid", secid.as_str()),
            ("fields", "f43,f44,f45,f46,f57,f58,f60,f86,f169,f170"),
        ])
        .header(header::REFERER, "https://quote.eastmoney.com")
        .header(header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("连接东财中证指数快照失败（{e}）。"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "东财中证指数快照返回 HTTP {}。",
            resp.status().as_u16()
        ));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取东财中证指数快照失败（{e}）。"))?;
    parse_eastmoney_csi_snapshot(&bytes, instrument).map_err(|e| e.to_string())
}

/// Unified multi-market single-instrument real-time quote router:
/// - `SH / SZ / BJ / HK` -> Tencent `qt.gtimg.cn` (`sh/sz/bj/r_hk`)
/// - `US` -> Sina `hq.sinajs.cn` (`gb_*`, with pre/post-market fields)
/// - `GLOBAL` (`100.*`) -> Tencent `qt.gtimg.cn` + `indexRankDetail2`
/// - `CSI` (`.CSI`) -> EastMoney snapshot (`90.*`)
pub async fn fetch_any(client: &Client, instrument: &Instrument) -> Result<Quote, String> {
    match instrument.market.as_ref() {
        "SH" | "SZ" | "BJ" | "HK" => fetch(client, instrument).await,
        "US" => sina_quote::fetch(client, instrument).await,
        "GLOBAL" => {
            let batch =
                fetch_global_indices_detailed(client, std::slice::from_ref(instrument)).await?;
            batch
                .quotes
                .into_iter()
                .next()
                .ok_or_else(|| "海外指数暂未返回报价。".to_string())
        }
        "CSI" => fetch_csi_snapshot(client, instrument).await,
        other => Err(format!("暂不支持市场「{other}」的实时报价。")),
    }
}

/// Unified multi-market concurrent batch quote router (`monitor.rs` & `quote_batch`):
/// Splits instruments into Tencent (`SH/SZ/BJ/HK`), Sina (`US`), Global (`100.*`), and CSI (`.CSI`),
/// executes active groups concurrently via `tokio::join!`, isolates single-group failures into
/// `partial_error`, and returns quotes strictly in requested order.
pub async fn fetch_any_batch_detailed(
    client: &Client,
    instruments: &[Instrument],
) -> Result<BatchQuoteResult, String> {
    let mut unique = Vec::with_capacity(instruments.len());
    let mut seen = HashSet::with_capacity(instruments.len());
    for inst in instruments {
        if seen.insert(inst.storage_key()) {
            unique.push(inst.clone());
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

    let mut tx_group = Vec::new();
    let mut us_group = Vec::new();
    let mut global_group = Vec::new();
    let mut csi_group = Vec::new();

    for inst in &unique {
        match inst.market.as_ref() {
            "SH" | "SZ" | "BJ" | "HK" => tx_group.push(inst.clone()),
            "US" => us_group.push(inst.clone()),
            "GLOBAL" => global_group.push(inst.clone()),
            "CSI" => csi_group.push(inst.clone()),
            _ => {}
        }
    }

    let tx_fut = async {
        if tx_group.is_empty() {
            Ok(BatchQuoteResult {
                quotes: Vec::new(),
                requested_keys: Vec::new(),
                missing_keys: Vec::new(),
                partial_error: None,
            })
        } else {
            fetch_batch_detailed(client, &tx_group).await
        }
    };
    let us_fut = async {
        if us_group.is_empty() {
            Ok(BatchQuoteResult {
                quotes: Vec::new(),
                requested_keys: Vec::new(),
                missing_keys: Vec::new(),
                partial_error: None,
            })
        } else {
            sina_quote::fetch_batch_detailed(client, &us_group).await
        }
    };
    let global_fut = async {
        if global_group.is_empty() {
            Ok(BatchQuoteResult {
                quotes: Vec::new(),
                requested_keys: Vec::new(),
                missing_keys: Vec::new(),
                partial_error: None,
            })
        } else {
            fetch_global_indices_detailed(client, &global_group).await
        }
    };
    let csi_fut = async {
        let mut quotes = Vec::new();
        let mut errs = Vec::new();
        for inst in &csi_group {
            match fetch_csi_snapshot(client, inst).await {
                Ok(q) => quotes.push(q),
                Err(e) => errs.push(e),
            }
        }
        (quotes, errs)
    };

    let (tx_res, us_res, global_res, (csi_quotes, csi_errs)) =
        tokio::join!(tx_fut, us_fut, global_fut, csi_fut);

    let mut by_key: HashMap<String, Quote> = HashMap::with_capacity(unique.len());
    let mut group_errors: Vec<String> = Vec::new();

    for res in [tx_res, us_res, global_res] {
        match res {
            Ok(batch) => {
                if let Some(err) = batch.partial_error {
                    group_errors.push(err);
                }
                for q in batch.quotes {
                    by_key.insert(q.storage_key(), q);
                }
            }
            Err(err) => group_errors.push(err),
        }
    }
    for q in csi_quotes {
        by_key.insert(q.storage_key(), q);
    }
    group_errors.extend(csi_errs);

    let mut ordered = Vec::with_capacity(by_key.len());
    for inst in &unique {
        if let Some(q) = by_key.remove(&inst.storage_key()) {
            ordered.push(q);
        }
    }

    if ordered.is_empty() && !group_errors.is_empty() {
        return Err(group_errors.join("；"));
    }

    let returned_keys: HashSet<String> = ordered.iter().map(Quote::storage_key).collect();
    let missing_keys: Vec<String> = requested_keys
        .iter()
        .filter(|key| !returned_keys.contains(*key))
        .cloned()
        .collect();
    let partial_error = if !group_errors.is_empty() {
        Some(group_errors.join("；"))
    } else if !missing_keys.is_empty() {
        Some(format!(
            "本轮批量刷新有 {} 只标的未返回报价。",
            missing_keys.len()
        ))
    } else {
        None
    };

    Ok(BatchQuoteResult {
        quotes: ordered,
        requested_keys,
        missing_keys,
        partial_error,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct TencentMinutePoint {
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub volume: u64,
    pub amount: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TencentMinuteReply {
    pub date: String,
    pub name: String,
    pub pre_close: f64,
    pub points: Vec<TencentMinutePoint>,
}

/// Returns candidate `(endpoint_url, query_code)` pairs for Tencent intraday minute query.
pub fn tencent_minute_candidates(instrument: &Instrument) -> Vec<(&'static str, String)> {
    match instrument.market.as_ref() {
        "SH" | "SZ" | "BJ" => vec![(
            MINUTE_QUERY_URL,
            format!(
                "{}{}",
                instrument.market.to_ascii_lowercase(),
                instrument.symbol
            ),
        )],
        "HK" => vec![(MINUTE_QUERY_URL, format!("hk{}", instrument.symbol))],
        "US" => {
            let sym = instrument.symbol.to_ascii_uppercase();
            vec![
                (US_MINUTE_QUERY_URL, format!("us{sym}.OQ")),
                (US_MINUTE_QUERY_URL, format!("us{sym}.N")),
                (US_MINUTE_QUERY_URL, format!("us{sym}.AM")),
            ]
        }
        "GLOBAL" => match instrument.symbol.to_ascii_uppercase().as_str() {
            "100.HSI" => vec![(MINUTE_QUERY_URL, "hkHSI".to_string())],
            "100.HSTECH" => vec![(MINUTE_QUERY_URL, "hkHSTECH".to_string())],
            "100.HSCEI" => vec![(MINUTE_QUERY_URL, "hkHSCEI".to_string())],
            "100.NDX" => vec![(US_MINUTE_QUERY_URL, "us.NDX".to_string())],
            "100.IXIC" => vec![(US_MINUTE_QUERY_URL, "us.IXIC".to_string())],
            "100.DJIA" => vec![(US_MINUTE_QUERY_URL, "us.DJI".to_string())],
            "100.SPX" => vec![(US_MINUTE_QUERY_URL, "us.INX".to_string())],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub fn parse_minute_response(
    bytes: &[u8],
    instrument: &Instrument,
) -> Result<TencentMinuteReply, ParseError> {
    let candidates = tencent_minute_candidates(instrument);
    if candidates.is_empty() {
        return Err(ParseError::UnsupportedMarket);
    }
    parse_minute_response_for_codes(
        bytes,
        instrument,
        candidates.iter().map(|(_, code)| code.as_str()),
    )
}

fn parse_minute_response_for_codes<'a>(
    bytes: &[u8],
    instrument: &Instrument,
    codes: impl IntoIterator<Item = &'a str>,
) -> Result<TencentMinuteReply, ParseError> {
    let root: Value = serde_json::from_slice(bytes).map_err(|_| ParseError::Fields)?;
    if root.get("code").and_then(Value::as_i64).unwrap_or(-1) != 0 {
        return Err(ParseError::NoQuote);
    }
    let Some(data_map) = root.get("data").and_then(Value::as_object) else {
        return Err(ParseError::NoQuote);
    };
    let Some((code, entry)) = codes
        .into_iter()
        .find_map(|code| data_map.get(code).map(|entry| (code, entry)))
    else {
        return Err(ParseError::WrongCode);
    };
    let Some(data_obj) = entry.get("data") else {
        return Err(ParseError::NoQuote);
    };
    let raw_date = data_obj
        .get("date")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let date = if raw_date.len() == 8 && raw_date.bytes().all(|b| b.is_ascii_digit()) {
        format!(
            "{}-{}-{}",
            &raw_date[0..4],
            &raw_date[4..6],
            &raw_date[6..8]
        )
    } else {
        raw_date.to_string()
    };

    if chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").is_err() {
        return Err(ParseError::NoQuote);
    }

    let qt_arr = entry
        .get("qt")
        .and_then(|q| q.get(code))
        .and_then(Value::as_array);
    let name = qt_arr
        .and_then(|arr| arr.get(1))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(instrument.name.as_ref())
        .to_string();
    let pre_close = qt_arr
        .and_then(|arr| arr.get(4))
        .and_then(Value::as_str)
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(0.0);

    let Some(lines) = data_obj.get("data").and_then(Value::as_array) else {
        return Err(ParseError::NoQuote);
    };

    // A-share/BJ/ETF cumulative volume is in hands (100 shares); HK/US/indices are in shares or index units.
    let vol_to_units =
        if matches!(instrument.market.as_ref(), "SH" | "SZ" | "BJ") && instrument.kind != "index" {
            100.0
        } else {
            1.0
        };

    let mut points = Vec::with_capacity(lines.len());
    let mut prev_cum_vol: u64 = 0;
    let mut prev_cum_amt: f64 = 0.0;
    let mut running_pv: f64 = 0.0;
    let mut running_v: f64 = 0.0;

    for raw_line in lines {
        let Some(line) = raw_line.as_str() else {
            continue;
        };
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let hhmm = parts[0];
        if hhmm.len() != 4 || !hhmm.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let time = format!("{}:{}", &hhmm[0..2], &hhmm[2..4]);
        let Ok(price) = parts[1].parse::<f64>() else {
            continue;
        };
        if !price.is_finite() || price <= 0.0 {
            continue;
        }
        let cum_vol = parts[2].parse::<u64>().unwrap_or(prev_cum_vol);
        let delta_vol = cum_vol.saturating_sub(prev_cum_vol);
        prev_cum_vol = cum_vol.max(prev_cum_vol);

        let cum_amt_opt = parts
            .get(3)
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0);
        let (delta_amt, avg) = if let Some(cum_amt) = cum_amt_opt {
            let d_amt = (cum_amt - prev_cum_amt).max(0.0);
            prev_cum_amt = cum_amt.max(prev_cum_amt);
            let denom = (cum_vol as f64) * vol_to_units;
            let vwap = if denom > 0.0 && cum_amt > 0.0 {
                let candidate = cum_amt / denom;
                // Guard against index amount/vol unit mismatch (e.g. HSI amount vs index volume)
                if candidate > price * 0.5 && candidate < price * 1.5 {
                    candidate
                } else {
                    price
                }
            } else {
                price
            };
            (d_amt, vwap)
        } else {
            running_pv += price * (delta_vol as f64);
            running_v += delta_vol as f64;
            let vwap = if running_v > 0.0 {
                running_pv / running_v
            } else {
                price
            };
            (price * (delta_vol as f64), vwap)
        };

        points.push(TencentMinutePoint {
            time,
            price,
            avg,
            volume: delta_vol,
            amount: delta_amt,
        });
    }

    if points.is_empty() {
        return Err(ParseError::NoQuote);
    }

    Ok(TencentMinuteReply {
        date,
        name,
        pre_close,
        points,
    })
}

pub async fn fetch_minute_timeshare(
    client: &Client,
    instrument: &Instrument,
) -> Result<TencentMinuteReply, String> {
    let candidates = tencent_minute_candidates(instrument);
    if candidates.is_empty() {
        return Err(ParseError::UnsupportedMarket.to_string());
    }
    let mut last_err: Option<String> = None;
    for (url, code) in candidates {
        let resp = match client
            .get(url)
            .query(&[("code", code.as_str())])
            .header(header::REFERER, REFERER)
            .header(header::USER_AGENT, USER_AGENT)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(format!("连接腾讯分时接口失败（{e}）。"));
                continue;
            }
        };
        if !resp.status().is_success() {
            last_err = Some(format!(
                "腾讯分时接口返回 HTTP {}。",
                resp.status().as_u16()
            ));
            continue;
        }
        let bytes = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => {
                last_err = Some(format!("读取腾讯分时响应失败（{e}）。"));
                continue;
            }
        };
        match parse_minute_response_for_codes(&bytes, instrument, [code.as_str()]) {
            Ok(reply) => return Ok(reply),
            Err(err) => last_err = Some(err.to_string()),
        }
    }
    Err(last_err.unwrap_or_else(|| "腾讯分时接口未返回数据。".to_string()))
}

fn parse_single(bytes: &[u8], instrument: &Instrument) -> Result<Quote, ParseError> {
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

    let by_key: HashMap<String, &Instrument> = expected
        .iter()
        .filter_map(|inst| Some((format!("v_{}", inst.tencent_code()?), inst)))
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
            parsed_by_key.insert(instrument.storage_key(), quote);
        }
    }

    if parsed_by_key.is_empty() {
        return Err(ParseError::NoQuote);
    }

    // Preserve requested order.
    let mut ordered = Vec::with_capacity(parsed_by_key.len());
    for inst in expected {
        if let Some(quote) = parsed_by_key.remove(&inst.storage_key()) {
            ordered.push(quote);
        }
    }
    Ok(ordered)
}

fn parse_tencent_datetime(raw: &str) -> Result<NaiveDateTime, ParseError> {
    let trimmed = raw.trim();
    if trimmed.len() == 14 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return NaiveDateTime::parse_from_str(trimmed, "%Y%m%d%H%M%S")
            .map_err(|_| ParseError::Fields);
    }
    // HK format: `2026/11/27 16:09:04` or legacy `2025/04/29\n14:14:52`;
    // US index format: `2026-11-25 17:15:59`.
    let normalized = trimmed
        .replace('/', "-")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    NaiveDateTime::parse_from_str(&normalized, "%Y-%m-%d %H:%M:%S").map_err(|_| ParseError::Fields)
}

fn has_third_decimal_digit(value: f64) -> bool {
    value.is_finite() && ((value * 1000.0).round() as i64).abs() % 10 != 0
}

fn expected_wire_symbol(instrument: &Instrument) -> String {
    if instrument.market == "GLOBAL" {
        match instrument.symbol.to_ascii_uppercase().as_str() {
            "100.HSI" => "HSI".to_string(),
            "100.HSTECH" => "HSTECH".to_string(),
            "100.HSCEI" => "HSCEI".to_string(),
            "100.DJIA" => "DJI".to_string(),
            "100.SPX" => "INX".to_string(),
            "100.NDX" => "NDX".to_string(),
            "100.IXIC" => "IXIC".to_string(),
            other => other.trim_start_matches("100.").to_string(),
        }
    } else {
        instrument.symbol.to_string()
    }
}

fn parse_record(record: &str, instrument: &Instrument) -> Result<Quote, ParseError> {
    let code = instrument
        .tencent_code()
        .ok_or(ParseError::UnsupportedMarket)?;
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
    let wire_sym = fields[2].trim_start_matches('.');
    if !wire_sym.eq_ignore_ascii_case(&expected_wire_symbol(instrument)) {
        return Err(ParseError::WrongCode);
    }

    let datetime = parse_tencent_datetime(fields[30])?;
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
    let open = number(5)?;
    let high = number(33)?;
    let low = number(34)?;

    let has_orderbook = instrument.has_orderbook();
    let (bids, asks) = if has_orderbook {
        (book(9)?, book(19)?)
    } else {
        (Vec::new(), Vec::new())
    };

    // HK Tencent field [49] is 52-week low, NOT volume ratio; only SH/SZ/BJ expose volume ratio at [49].
    let volume_ratio = if matches!(instrument.market.as_ref(), "SH" | "SZ" | "BJ") {
        number(49)?
    } else {
        None
    };

    let price_decimals = if instrument.kind == "etf" {
        3
    } else if instrument.market == "HK" && instrument.kind == "stock" {
        let needs_3 = [Some(price), previous_close, open, high, low]
            .into_iter()
            .flatten()
            .any(has_third_decimal_digit);
        if needs_3 { 3 } else { 2 }
    } else {
        instrument.price_decimals
    };
    let round_scale = 10_f64.powi(i32::from(price_decimals));

    // Legacy watchlist derives its change from these prices in order: price -> ask1 -> bid1 -> previous_close.
    let ask1 = asks.first().and_then(|l| l.price);
    let bid1 = bids.first().and_then(|l| l.price);
    let comparison_price = [Some(price), ask1, bid1, previous_close]
        .into_iter()
        .flatten()
        .find(|p| *p > 0.0);
    let change_pair = comparison_price.zip(previous_close.filter(|p| *p > 0.0));

    Ok(Quote {
        code,
        ts_code: instrument.ts_code(),
        market: instrument.market.to_string(),
        kind: instrument.kind.to_string(),
        symbol: instrument.symbol.to_string(),
        name: fields[1].into(),
        source: "腾讯行情",
        trading_date: Some(datetime.format("%Y-%m-%d").to_string()),
        time: Some(datetime.format("%H:%M:%S").to_string()),
        price,
        previous_close,
        open,
        high,
        low,
        change: change_pair
            .map(|(curr, close)| ((curr - close) * round_scale).round() / round_scale),
        change_percent: change_pair
            .map(|(curr, close)| (((curr - close) / close) * 100_000.0).round() / 1_000.0),
        volume_ratio,
        bids,
        asks,
        currency: instrument.currency.to_string(),
        price_decimals,
        volume_unit: instrument.volume_unit.to_string(),
        timezone: instrument.timezone.to_string(),
        has_orderbook,
        extended_quote: None,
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
    // Captured live multi-market GB18030 batch (SZ, BJ, HK 00700/02202, SH/SZ/BJ indices, SH/SZ ETFs).
    const MULTIMARKET_SAMPLE_BYTES: &[u8] =
        include_bytes!("../tests/fixtures/tencent-multimarket-batch.gb18030");
    // Captured live Tencent `indexRankDetail2` global indices JSON.
    const GLOBAL_INDICES_JSON: &[u8] =
        include_bytes!("../tests/fixtures/tencent-global-indices.json");

    #[test]
    fn replays_legacy_request_and_response() {
        for input in ["002241.SZ", "sz002241", "002241", "歌尔股份", "gegf"] {
            let instrument = Instrument::lookup(input).unwrap();
            assert_eq!(instrument.symbol, "002241");
            assert_eq!(instrument.tencent_code().as_deref(), Some("sz002241"));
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

        let quote = parse_single(SAMPLE_BYTES, &SAMPLE).unwrap();
        assert_eq!(quote.code, "sz002241");
        assert_eq!(quote.ts_code, "002241.SZ");
        assert_eq!(quote.name, "歌尔股份");
        assert_eq!(quote.trading_date.as_deref(), Some("2025-05-09"));
        assert_eq!(quote.time.as_deref(), Some("09:42:09"));
        assert_eq!(quote.price, 21.92);
        assert_eq!(quote.effective_price(), Some(21.92));
        assert_eq!(quote.previous_close, Some(22.27));
        assert_eq!(quote.open, Some(22.14));
        assert_eq!(quote.high, Some(22.16));
        assert_eq!(quote.low, Some(21.84));
        assert_eq!(quote.volume_ratio, Some(2.57));
        assert_eq!(quote.change, Some(-0.35));
        assert_eq!(quote.change_percent, Some(-1.572));
        assert_eq!(quote.currency, "CNY");
        assert_eq!(quote.price_decimals, 2);
        assert_eq!(quote.volume_unit, "手");
        assert!(quote.has_orderbook);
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
    fn replays_multimarket_gb18030_batch_for_bj_hk_indices_and_etfs() {
        let instruments = vec![
            Instrument::lookup("002241.SZ").unwrap(),
            Instrument::lookup("920799.BJ").unwrap(),
            Instrument::lookup("00700.HK").unwrap(),
            Instrument::lookup("02202.HK").unwrap(),
            Instrument::lookup("000001.SH").unwrap(),
            Instrument::lookup("399006.SZ").unwrap(),
            Instrument::lookup("899050.BJ").unwrap(),
            Instrument::lookup("510300.SH").unwrap(),
            Instrument::lookup("159915.SZ").unwrap(),
        ];

        let quotes = parse_batch(MULTIMARKET_SAMPLE_BYTES, &instruments).unwrap();
        assert_eq!(quotes.len(), 9);

        // BJ stock: 艾融软件 (920799.BJ) has 5-level book & volume_ratio
        let bj = &quotes[1];
        assert_eq!(bj.storage_key(), "BJ:stock:920799");
        assert_eq!(bj.code, "bj920799");
        assert_eq!(bj.name, "艾融软件");
        assert_eq!(bj.price, 29.51);
        assert_eq!(bj.previous_close, Some(22.70));
        assert_eq!(bj.change, Some(6.81));
        assert_eq!(bj.change_percent, Some(30.0));
        assert_eq!(bj.volume_ratio, Some(2.82));
        assert_eq!(bj.currency, "CNY");
        assert!(bj.has_orderbook);
        assert_eq!(bj.bids.len(), 5);

        // HK stock: 腾讯控股 (00700.HK) uses r_hk prefix, slash timestamp, no A-share 5-level book, no misread [49]
        let hk_tx = &quotes[2];
        assert_eq!(hk_tx.storage_key(), "HK:stock:00700");
        assert_eq!(hk_tx.code, "r_hk00700");
        assert_eq!(hk_tx.name, "腾讯控股");
        assert_eq!(hk_tx.trading_date.as_deref(), Some("2026-11-27"));
        assert_eq!(hk_tx.time.as_deref(), Some("16:09:04"));
        assert_eq!(hk_tx.price, 352.0);
        assert_eq!(hk_tx.currency, "HKD");
        assert_eq!(hk_tx.price_decimals, 2);
        assert_eq!(hk_tx.volume_unit, "股");
        assert_eq!(hk_tx.timezone, "Asia/Hong_Kong");
        assert_eq!(hk_tx.volume_ratio, None);
        assert!(!hk_tx.has_orderbook);
        assert!(hk_tx.bids.is_empty());

        // HK stock with 3-decimal tick: 万科企业 (02202.HK, open=1.745, high=1.825)
        let hk_vanke = &quotes[3];
        assert_eq!(hk_vanke.storage_key(), "HK:stock:02202");
        assert_eq!(hk_vanke.name, "万科企业");
        assert_eq!(hk_vanke.price, 1.81);
        assert_eq!(hk_vanke.open, Some(1.745));
        assert_eq!(hk_vanke.price_decimals, 3);
        assert_eq!(hk_vanke.volume_ratio, None);

        // SH index: 上证指数 (000001.SH) isolated from 000001.SZ, no currency, no orderbook
        let sh_idx = &quotes[4];
        assert_eq!(sh_idx.storage_key(), "SH:index:000001");
        assert_eq!(sh_idx.name, "上证指数");
        assert_eq!(sh_idx.price, 3606.49);
        assert_eq!(sh_idx.currency, "");
        assert!(!sh_idx.has_orderbook);
        assert!(sh_idx.bids.is_empty());

        // BJ index: 北证50 (899050.BJ)
        let bj_idx = &quotes[6];
        assert_eq!(bj_idx.storage_key(), "BJ:index:899050");
        assert_eq!(bj_idx.price, 851.79);
        assert!(!bj_idx.has_orderbook);

        // On-exchange ETF: 沪深300ETF (510300.SH) has 3-decimal precision + 5-level orderbook
        let etf_sh = &quotes[7];
        assert_eq!(etf_sh.storage_key(), "SH:etf:510300");
        assert_eq!(etf_sh.price, 4.162);
        assert_eq!(etf_sh.previous_close, Some(3.959));
        assert_eq!(etf_sh.change, Some(0.203));
        assert_eq!(etf_sh.price_decimals, 3);
        assert_eq!(etf_sh.currency, "CNY");
        assert!(etf_sh.has_orderbook);
        assert_eq!(etf_sh.bids.len(), 5);

        let etf_sz = &quotes[8];
        assert_eq!(etf_sz.storage_key(), "SZ:etf:159915");
        assert_eq!(etf_sz.price, 2.471);
        assert_eq!(etf_sz.price_decimals, 3);

        // Legacy newline-separated HK timestamp (`2025/04/29\n14:14:52`) from go-stock TestParseTxStockData
        let hk_legacy = Instrument::lookup("09660.HK").unwrap();
        let legacy_hk_str = "v_r_hk09660=\"100~地平线机器人-W~09660~6.340~5.690~5.800~210980204.0~0~0~6.340~0~0~0~0~0~0~0~0~0~6.340~0~0~0~0~0~0~0~0~0~210980204.0~2025/04/29\n14:14:52~0.650~11.42~6.450~5.710~6.340~210980204.0~1295585259.040~0~33.03~~0~0~13.01~702.2123~836.8986~HORIZONROBOT-W~0.00~10.380~3.320~1.00~-53.74~0~0~0~0~0~33.03~6.50~1.90~600~76.11~19.85~GP~19.70~11.51~0.63~-17.23~46.76~13200293682.00~11075904412.00~33.03~0.000~6.141~58.90~HKD~1~30\";";
        let legacy_hk_bytes = GB18030.encode(legacy_hk_str).0;
        let q_legacy = parse_single(&legacy_hk_bytes, &hk_legacy).unwrap();
        assert_eq!(q_legacy.trading_date.as_deref(), Some("2025-04-29"));
        assert_eq!(q_legacy.time.as_deref(), Some("14:14:52"));
        assert_eq!(q_legacy.price, 6.34);
        assert_eq!(q_legacy.volume_ratio, None);
    }

    #[test]
    fn replays_captured_global_indices_rank_and_csi_snapshot() {
        let djia = Instrument::lookup("100.DJIA").unwrap();
        let hsi = Instrument::lookup("100.HSI").unwrap();
        let n225 = Instrument::lookup("100.N225").unwrap();
        let ftse = Instrument::lookup("100.FTSE").unwrap();

        let quotes =
            parse_global_indices_rank(GLOBAL_INDICES_JSON, &[djia, hsi, n225, ftse]).unwrap();
        assert_eq!(quotes.len(), 4);
        assert_eq!(quotes[0].ts_code, "100.DJIA");
        assert_eq!(quotes[0].price, 50182.95);
        assert_eq!(quotes[0].change_percent, Some(0.33));
        assert_eq!(quotes[0].timezone, "America/New_York");
        assert_eq!(quotes[1].ts_code, "100.HSI");
        assert_eq!(quotes[1].price, 22694.77);
        assert_eq!(quotes[2].ts_code, "100.N225");
        assert_eq!(quotes[3].ts_code, "100.FTSE");

        // EastMoney CSI snapshot replay
        let csi = Instrument::lookup("930599.CSI").unwrap();
        let csi_json = r#"{"rc":0,"data":{"f43":421854,"f44":423680,"f45":416810,"f46":417200,"f57":"930599","f58":"中证高端装备","f60":416520,"f86":1795761110,"f169":5334,"f170":128}}"#.as_bytes();
        let q_csi = parse_eastmoney_csi_snapshot(csi_json, &csi).unwrap();
        assert_eq!(q_csi.storage_key(), "CSI:index:930599");
        assert_eq!(q_csi.price, 4218.54);
        assert_eq!(q_csi.previous_close, Some(4165.20));
        assert_eq!(q_csi.change, Some(53.34));
        assert_eq!(q_csi.change_percent, Some(1.28));
        assert!(q_csi.trading_date.is_some() && q_csi.time.is_some());
        let no_time = br#"{"rc":0,"data":{"f43":421854,"f57":"930599"}}"#;
        let undated = parse_eastmoney_csi_snapshot(no_time, &csi).unwrap();
        assert_eq!(undated.trading_date, None);
        assert_eq!(undated.time, None);
    }

    #[test]
    fn distinguishes_no_quote_bad_bytes_and_wrong_code() {
        assert_eq!(
            parse_single(b"v_sz002241=\"\";", &SAMPLE).unwrap_err(),
            ParseError::NoQuote
        );
        assert_eq!(
            parse_single(b"\x81", &SAMPLE).unwrap_err(),
            ParseError::Encoding
        );
        let sh_inst = Instrument::lookup("600519.SH").unwrap();
        assert_eq!(
            parse_single(SAMPLE_BYTES, &sh_inst).unwrap_err(),
            ParseError::WrongCode
        );
        let other_sz = Instrument::lookup("000001.SZ").unwrap();
        assert_eq!(
            parse_single(SAMPLE_BYTES, &other_sz).unwrap_err(),
            ParseError::WrongCode
        );
        // US stock is rejected from Tencent parser cleanly
        let us_inst = Instrument::lookup("AAPL.US").unwrap();
        assert_eq!(
            parse_single(SAMPLE_BYTES, &us_inst).unwrap_err(),
            ParseError::UnsupportedMarket
        );
    }

    #[test]
    fn keeps_blank_and_zero_prices_distinct() {
        let text = GB18030.decode_without_bom_handling(SAMPLE_BYTES).0;
        let adjusted = text.replace("~21.92~22.27~22.14~", "~0.00~22.27~~");
        let encoded = GB18030.encode(&adjusted).0;
        let quote = parse_single(&encoded, &SAMPLE).unwrap();
        assert_eq!(quote.open, None);
        assert_eq!(quote.price, 0.0);
        assert_eq!(quote.effective_price(), Some(21.92));
        assert_eq!(quote.change, Some(-0.35));
        assert_eq!(quote.high, Some(22.16));

        let zero_all = text
            .replace("~21.92~22.27~22.14~", "~0.00~22.27~0.00~")
            .replace("~21.91~25~", "~0.00~0~")
            .replace("~21.92~86~", "~0.00~0~");
        let zero_encoded = GB18030.encode(&zero_all).0;
        let zero_quote = parse_single(&zero_encoded, &SAMPLE).unwrap();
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

        let quotes = parse_batch(&encoded, &[SAMPLE.clone(), pingan, moutai.clone()]).unwrap();
        assert_eq!(quotes.len(), 2);
        assert_eq!(quotes[0].ts_code, "002241.SZ");
        assert_eq!(quotes[0].price, 21.92);
        assert_eq!(quotes[1].ts_code, "600519.SH");
        assert_eq!(quotes[1].name, "贵州茅台");
        assert_eq!(quotes[1].price, 1548.60);
        assert_eq!(quotes[1].change, Some(24.80));
        assert_eq!(quotes[1].volume_ratio, Some(1.12));

        let live_replay = parse_batch(BATCH_SAMPLE_BYTES, &[SAMPLE.clone(), moutai]).unwrap();
        assert_eq!(live_replay.len(), 2);
        assert_eq!(live_replay[0].ts_code, "002241.SZ");
        assert_eq!(live_replay[0].name, "歌尔股份");
        assert!(live_replay[0].price > 0.0);
        assert_eq!(live_replay[1].ts_code, "600519.SH");
        assert_eq!(live_replay[1].name, "贵州茅台");
        assert!(live_replay[1].price > 0.0);
    }

    #[test]
    fn replays_captured_tencent_minute_and_usminute_fixtures() {
        const MIN_SZ: &[u8] = include_bytes!("../tests/fixtures/tencent-minute-sz002241.json");
        const MIN_HK: &[u8] = include_bytes!("../tests/fixtures/tencent-minute-hk00700.json");
        const MIN_US: &[u8] = include_bytes!("../tests/fixtures/tencent-usminute-aapl.json");
        const MIN_HSI: &[u8] = include_bytes!("../tests/fixtures/tencent-minute-hsi.json");
        const MIN_IXIC: &[u8] = include_bytes!("../tests/fixtures/tencent-usminute-ixic.json");

        let sz = parse_minute_response(MIN_SZ, &SAMPLE).unwrap();
        assert_eq!(sz.date, "2026-11-27");
        assert!((sz.pre_close - 21.61).abs() < 1e-3);
        assert_eq!(sz.points[0].time, "09:30");
        assert_eq!(sz.points[1].time, "09:31");
        assert!((sz.points[1].price - 21.48).abs() < 1e-3);
        assert!((sz.points[1].avg - 21.647).abs() < 1e-2);
        assert_eq!(sz.points[1].volume, 13020 - 1673);

        let hk_inst = Instrument::lookup("00700.HK").unwrap();
        let hk = parse_minute_response(MIN_HK, &hk_inst).unwrap();
        assert_eq!(hk.date, "2026-11-27");
        assert!((hk.pre_close - 341.0).abs() < 1e-2);
        assert!(hk.points.len() >= 330);

        let us_inst = Instrument::lookup("AAPL.US").unwrap();
        let us = parse_minute_response(MIN_US, &us_inst).unwrap();
        assert_eq!(us.date, "2026-11-25");
        assert!((us.pre_close - 354.07).abs() < 1e-2);
        assert_eq!(us.points.len(), 391);
        assert!((us.points.last().unwrap().price - 355.58).abs() < 1e-2);

        let hsi_inst = Instrument::lookup("100.HSI").unwrap();
        let hsi = parse_minute_response(MIN_HSI, &hsi_inst).unwrap();
        assert!((hsi.pre_close - 22226.88).abs() < 1e-2);
        assert!(hsi.points.len() >= 330);

        let ixic_inst = Instrument::lookup("100.IXIC").unwrap();
        let ixic = parse_minute_response(MIN_IXIC, &ixic_inst).unwrap();
        assert!((ixic.pre_close - 23733.54).abs() < 1e-2);
        assert_eq!(ixic.points.len(), 391);
    }

    #[test]
    fn minute_parser_rejects_a_different_symbol_and_selects_the_requested_key() {
        let cn = include_bytes!("../tests/fixtures/tencent-minute-sz002241.json");
        let hk = include_bytes!("../tests/fixtures/tencent-minute-hk00700.json");
        let instrument = Instrument::lookup("00700.HK").unwrap();
        assert!(matches!(
            parse_minute_response(cn, &instrument),
            Err(ParseError::WrongCode)
        ));
        let mut combined: Value = serde_json::from_slice(cn).unwrap();
        let hk_data: Value = serde_json::from_slice(hk).unwrap();
        // A lexically earlier, unrelated key must never win.
        combined["data"]["aa-unrelated"] = combined["data"]["sz002241"].clone();
        combined["data"]["hk00700"] = hk_data["data"]["hk00700"].clone();
        let selected =
            parse_minute_response(&serde_json::to_vec(&combined).unwrap(), &instrument).unwrap();
        assert_eq!(selected, parse_minute_response(hk, &instrument).unwrap());
    }

    #[tokio::test]
    #[ignore = "makes a read-only request to Tencent"]
    async fn live_tencent_quote() {
        let quote = fetch(&client().unwrap(), &SAMPLE).await.unwrap();
        assert_eq!(quote.code, "sz002241");
        println!("{quote:#?}");
    }

    #[tokio::test]
    #[ignore = "makes a read-only batch request to Tencent"]
    async fn live_tencent_batch_quote() {
        let moutai = Instrument::lookup("600519.SH").unwrap();
        let catl = Instrument::lookup("300750.SZ").unwrap();
        let quotes = fetch_batch(&client().unwrap(), &[SAMPLE.clone(), moutai, catl])
            .await
            .unwrap();
        assert_eq!(quotes.len(), 3);
        println!("{quotes:#?}");
    }

    #[tokio::test]
    #[ignore = "makes a read-only multi-market batch request across Tencent and Sina"]
    async fn live_multimarket_batch_quote() {
        let instruments = vec![
            Instrument::lookup("002241.SZ").unwrap(),
            Instrument::lookup("920799.BJ").unwrap(),
            Instrument::lookup("00700.HK").unwrap(),
            Instrument::lookup("AAPL.US").unwrap(),
            Instrument::lookup("000001.SH").unwrap(),
            Instrument::lookup("510300.SH").unwrap(),
            Instrument::lookup("100.NDX").unwrap(),
            Instrument::lookup("100.HSI").unwrap(),
        ];
        let batch = fetch_any_batch_detailed(&client().unwrap(), &instruments)
            .await
            .unwrap();
        assert_eq!(batch.quotes.len(), instruments.len());
        println!("{batch:#?}");
    }
}
