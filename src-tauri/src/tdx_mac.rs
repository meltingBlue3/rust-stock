use std::{
    collections::{BTreeMap, btree_map::Entry},
    future::Future,
    io::Read,
    ops::AsyncFnMut,
    time::{Duration, Instant},
};

use chrono::{NaiveDate, NaiveDateTime};
use encoding_rs::GB18030;
use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    task::JoinSet,
    time::timeout,
};

use crate::{
    instrument::Instrument,
    kline::{KlineCutoff, KlinePeriod, KlineWindow, format_bar_time, paginate_bars},
};

pub const SOURCE_ID: &str = "tdx-mac";
pub const SOURCE_LABEL: &str = "通达信 MAC";
pub const DAILY_PERIOD_CODE: &str = "101";
pub const DEFAULT_INITIAL_LIMIT: usize = 800;
pub const DEFAULT_PAGE_LIMIT: usize = 400;

/// Built-in TDX MAC main hosts from locked gotdx (`v0.0.0-20261104115407-efb26be10d62`).
pub const MAC_HOSTS: &[(&str, &str)] = &[
    ("行情主站1", "121.36.248.138:7709"),
    ("行情主站2", "123.60.47.136:7709"),
    ("行情主站3", "121.37.207.165:7709"),
];

const KMSG_MACSYMBOLBARS: u16 = 0x122e;
const KMSG_MACTRANSACTIONS: u16 = 0x122f;
const KMSG_MACTICKCHARTS: u16 = 0x123e;
const KLINE_TYPE_DAILY: u16 = 4;
const MAC_REQUEST_PAGE_SIZE: u16 = 700;
pub const MAC_TX_PAGE_SIZE: u16 = 1000;
pub const MAX_FULL_TICKS: usize = 50_000;
const MAX_DEEP_BARS: usize = 8000;
const REQUEST_FRAME_BYTES: usize = 58;
const REQUEST_BODY_BYTES: u16 = 48;
const RESPONSE_HEADER_BYTES: usize = 16;
const PAYLOAD_HEADER_BYTES: usize = 33;
const BAR_RECORD_BYTES: usize = 36;
const SUMMARY_BYTES: usize = 120;
const MAX_MESSAGE_BYTES: usize = 1 << 15;
const MAX_UNZIP_RATIO: usize = 8;
const MAX_UNZIP_BYTES: usize = MAX_MESSAGE_BYTES * MAX_UNZIP_RATIO;
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const IO_TIMEOUT: Duration = Duration::from_secs(8);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Market {
    Sz = 0,
    Sh = 1,
    Bj = 2,
}

impl Market {
    pub fn code_u16(self) -> u16 {
        self as u16
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Sz => "SZ",
            Self::Sh => "SH",
            Self::Bj => "BJ",
        }
    }

    pub fn from_code(code: &str) -> Result<Self, MacError> {
        match code.trim().to_ascii_uppercase().as_str() {
            "SZ" => Ok(Self::Sz),
            "SH" | "SS" => Ok(Self::Sh),
            "BJ" => Ok(Self::Bj),
            other => Err(MacError::UnsupportedMarket(other.to_string())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Adjust {
    None = 0,
    Qfq = 1,
    Hfq = 2,
}

impl Adjust {
    pub fn code_u16(self) -> u16 {
        self as u16
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Qfq => "qfq",
            Self::Hfq => "hfq",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "不复权",
            Self::Qfq => "前复权",
            Self::Hfq => "后复权",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MacClientConfig {
    pub hosts: Vec<String>,
    pub probe_timeout: Duration,
    pub io_timeout: Duration,
    pub request_timeout: Duration,
}

impl Default for MacClientConfig {
    fn default() -> Self {
        Self {
            hosts: MAC_HOSTS
                .iter()
                .map(|(_, addr)| (*addr).to_string())
                .collect(),
            probe_timeout: PROBE_TIMEOUT,
            io_timeout: IO_TIMEOUT,
            request_timeout: REQUEST_TIMEOUT,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacSymbolBarsRequest {
    pub market: Market,
    pub symbol: String,
    pub period: u16,
    pub times: u16,
    pub start: u32,
    pub count: u16,
    pub adjust: Adjust,
}

impl MacSymbolBarsRequest {
    pub fn daily(
        market: Market,
        symbol: impl Into<String>,
        start: u32,
        count: u16,
        adjust: Adjust,
    ) -> Self {
        Self::for_period(market, symbol, KLINE_TYPE_DAILY, start, count, adjust)
    }

    pub fn for_period(
        market: Market,
        symbol: impl Into<String>,
        period: u16,
        start: u32,
        count: u16,
        adjust: Adjust,
    ) -> Self {
        Self {
            market,
            symbol: symbol.into(),
            period,
            times: 1,
            start,
            count,
            adjust,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResponseHeader {
    pub i1: u32,
    pub i2: u8,
    pub seq_id: u32,
    pub i3: u8,
    pub method: u16,
    pub zip_size: u16,
    pub unzip_size: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawMacBar {
    pub trading_date: NaiveDate,
    pub datetime: NaiveDateTime,
    pub raw_ymd: u32,
    pub raw_seconds: u32,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub amount: f64,
    pub volume: f64,
    pub float_shares: f64,
    pub pre_close: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MacSymbolBarsReply {
    pub market: u16,
    pub code: String,
    pub period: u8,
    pub start: u32,
    pub name: String,
    pub decimal: u8,
    pub bars: Vec<RawMacBar>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyBar {
    pub trading_date: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub amount: f64,
    pub turnover_rate: Option<f64>,
    pub change_value: Option<f64>,
    pub change_percent: Option<f64>,
    pub amplitude: Option<f64>,
    pub volume_ratio: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyKLinePage {
    pub code: String,
    pub instrument_key: String,
    pub name: String,
    pub source: String,
    pub source_label: String,
    pub host: Option<String>,
    pub period: String,
    pub bar_time_format: String,
    pub volume_unit: String,
    pub price_decimals: u8,
    pub timezone: String,
    pub synthetic: bool,
    pub requested_adjust: Adjust,
    pub actual_adjust: Adjust,
    pub latest_trading_date: Option<String>,
    pub oldest_trading_date: Option<String>,
    pub next_before_date: Option<String>,
    pub next_before_cursor: Option<String>,
    pub has_more: bool,
    pub bars: Vec<DailyBar>,
}

#[derive(Debug, Error, PartialEq)]
pub enum MacError {
    #[error("通达信 MAC 主站不支持市场「{0}」。")]
    UnsupportedMarket(String),
    #[error("无效的通达信 MAC 查询参数：{0}")]
    InvalidParameter(String),
    #[error("无效的截止日期「{0}」，请使用 YYYY-MM-DD 或 YYYYMMDD 格式。")]
    InvalidDate(String),
    #[error("通达信 MAC 请求超时。")]
    Timeout,
    #[error("连接通达信 MAC 主站失败（{0}）。")]
    Connect(String),
    #[error("通达信 MAC 网络读写失败（{0}）。")]
    Io(String),
    #[error("通达信 MAC 返回了不匹配的命令码（期望 0x{expected:04x}，实际 0x{actual:04x}）。")]
    WrongMethod { expected: u16, actual: u16 },
    #[error("通达信 MAC 响应帧超出安全大小上限。")]
    FrameTooLarge,
    #[error("通达信 MAC 响应解压失败（{0}）。")]
    Decompress(String),
    #[error("通达信 MAC 响应数据不完整。")]
    Truncated,
    #[error(
        "通达信 MAC 返回了错误的标的（期望市场 {expected_market} 代码 {expected_symbol}，实际市场 {actual_market} 代码 {actual_symbol}）。"
    )]
    WrongInstrument {
        expected_market: u16,
        expected_symbol: String,
        actual_market: u16,
        actual_symbol: String,
    },
    #[error("通达信 MAC 返回了不匹配的周期（期望 {expected}，实际 {actual}）。")]
    WrongPeriod { expected: u16, actual: u8 },
    #[error("通达信 MAC 返回了不匹配的交易日（期望 {expected}，实际 {actual}）。")]
    WrongTradeDate { expected: String, actual: String },
    #[error("通达信 MAC 返回了不匹配的分页偏移（期望 {expected}，实际 {actual}）。")]
    WrongOffset { expected: u32, actual: u32 },
    #[error("通达信 MAC 在偏移 {start} 返回了全量重复的历史分片。")]
    DuplicatePage { start: u32 },
    #[error("通达信 MAC 返回了异常的 K 线记录。")]
    InvalidRecord,
    #[error("通达信 MAC 未返回该标的的日 K 数据。")]
    NoData,
}

/// Encodes a `KMSG_MACSYMBOLBARS` (`0x122e`) request frame matching locked `gotdx`.
///
/// `gotdx` increments `Count` by 1 on the wire so the first returned bar acts as the
/// previous-close reference for the first usable bar and is discarded during parsing.
pub fn encode_symbol_bars_request(
    request: &MacSymbolBarsRequest,
) -> Result<[u8; REQUEST_FRAME_BYTES], MacError> {
    let symbol = request.symbol.trim();
    if symbol.is_empty() || !symbol.is_ascii() || symbol.len() > 22 {
        return Err(MacError::InvalidParameter(format!(
            "标的代码「{}」长度须为 1..=22 字节的 ASCII 字符。",
            request.symbol
        )));
    }
    let wire_count = request
        .count
        .checked_add(1)
        .ok_or_else(|| MacError::InvalidParameter("单页请求条数溢出。".into()))?;
    let times = if request.times == 0 { 1 } else { request.times };

    let mut frame = [0u8; REQUEST_FRAME_BYTES];
    // exReqHeader (10 bytes): head=0x01, customize=0, packet_type=0x01, len1=48, len2=48.
    frame[0] = 0x01;
    frame[5] = 0x01;
    frame[6..8].copy_from_slice(&REQUEST_BODY_BYTES.to_le_bytes());
    frame[8..10].copy_from_slice(&REQUEST_BODY_BYTES.to_le_bytes());
    // Method (2 bytes): 0x122e.
    frame[10..12].copy_from_slice(&KMSG_MACSYMBOLBARS.to_le_bytes());
    // MACSymbolBarsRequest payload (46 bytes).
    frame[12..14].copy_from_slice(&request.market.code_u16().to_le_bytes());
    frame[14..14 + symbol.len()].copy_from_slice(symbol.as_bytes());
    frame[36..38].copy_from_slice(&request.period.to_le_bytes());
    frame[38..40].copy_from_slice(&times.to_le_bytes());
    frame[40..44].copy_from_slice(&request.start.to_le_bytes());
    frame[44..46].copy_from_slice(&wire_count.to_le_bytes());
    frame[46..48].copy_from_slice(&request.adjust.code_u16().to_le_bytes());
    // Protocol default flags matching gotdx: Flag1=1, Flag2=1, Flag3=0, Flag4=1.
    frame[48] = 1;
    frame[49] = 1;
    frame[50] = 0;
    frame[51] = 1;
    Ok(frame)
}

pub fn decode_response_header(bytes: &[u8]) -> Result<ResponseHeader, MacError> {
    decode_response_header_for(bytes, KMSG_MACSYMBOLBARS)
}

pub fn decode_response_header_for(
    bytes: &[u8],
    expected_method: u16,
) -> Result<ResponseHeader, MacError> {
    if bytes.len() < RESPONSE_HEADER_BYTES {
        return Err(MacError::Truncated);
    }
    let header = ResponseHeader {
        i1: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        i2: bytes[4],
        seq_id: u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]),
        i3: bytes[9],
        method: u16::from_le_bytes([bytes[10], bytes[11]]),
        zip_size: u16::from_le_bytes([bytes[12], bytes[13]]),
        unzip_size: u16::from_le_bytes([bytes[14], bytes[15]]),
    };
    if header.method != expected_method {
        return Err(MacError::WrongMethod {
            expected: expected_method,
            actual: header.method,
        });
    }
    if usize::from(header.zip_size) > MAX_MESSAGE_BYTES {
        return Err(MacError::FrameTooLarge);
    }
    if header.zip_size != header.unzip_size && usize::from(header.unzip_size) > MAX_UNZIP_BYTES {
        return Err(MacError::FrameTooLarge);
    }
    Ok(header)
}

pub fn decompress_body(header: ResponseHeader, body: &[u8]) -> Result<Vec<u8>, MacError> {
    if body.len() != usize::from(header.zip_size) {
        return Err(MacError::Truncated);
    }
    if header.zip_size == header.unzip_size {
        return Ok(body.to_vec());
    }
    let mut decoder = ZlibDecoder::new(body).take((MAX_UNZIP_BYTES + 1) as u64);
    let mut out = Vec::with_capacity(usize::from(header.unzip_size));
    decoder
        .read_to_end(&mut out)
        .map_err(|error| MacError::Decompress(error.to_string()))?;
    if out.len() > MAX_UNZIP_BYTES {
        return Err(MacError::FrameTooLarge);
    }
    Ok(out)
}

/// Decodes a complete raw MAC TCP response frame (`16-byte RespHeader + zip_size body`).
pub fn decode_raw_frame(
    frame: &[u8],
    expected_market: Market,
    expected_symbol: &str,
    expected_period: u16,
    expected_start: u32,
) -> Result<MacSymbolBarsReply, MacError> {
    let header = decode_response_header(frame)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(MacError::Truncated);
    }
    let body = &frame[RESPONSE_HEADER_BYTES..expected_len];
    let payload = decompress_body(header, body)?;
    parse_symbol_bars_payload(
        &payload,
        expected_market,
        expected_symbol,
        expected_period,
        expected_start,
    )
}

pub fn parse_symbol_bars_payload(
    data: &[u8],
    expected_market: Market,
    expected_symbol: &str,
    expected_period: u16,
    expected_start: u32,
) -> Result<MacSymbolBarsReply, MacError> {
    if data.len() < PAYLOAD_HEADER_BYTES {
        return Err(MacError::Truncated);
    }
    let market = u16::from_le_bytes([data[0], data[1]]);
    let code = decode_gbk_field(&data[2..14]);
    let period = data[24];
    let raw_count = u16::from_le_bytes([data[27], data[28]]);
    let start = u32::from_le_bytes([data[29], data[30], data[31], data[32]]);

    validate_reply_metadata(
        market,
        &code,
        period,
        start,
        raw_count > 0,
        expected_market,
        expected_symbol,
        expected_period,
        expected_start,
    )?;

    let records_bytes = usize::from(raw_count) * BAR_RECORD_BYTES;
    if PAYLOAD_HEADER_BYTES + records_bytes > data.len() {
        return Err(MacError::Truncated);
    }

    let mut pos = PAYLOAD_HEADER_BYTES;
    let mut prev_close: Option<f64> = None;
    let mut bars = Vec::with_capacity(usize::from(raw_count).saturating_sub(1));

    for idx in 0..raw_count {
        let raw_ymd = read_u32_le(data, pos)?;
        let raw_seconds = read_u32_le(data, pos + 4)?;
        let trading_date = parse_packed_ymd(raw_ymd)?;
        let datetime = parse_mac_datetime(trading_date, raw_seconds)?;
        let open = read_f32_as_f64_le(data, pos + 8)?;
        let high = read_f32_as_f64_le(data, pos + 12)?;
        let low = read_f32_as_f64_le(data, pos + 16)?;
        let close = read_f32_as_f64_le(data, pos + 20)?;
        let amount = read_f32_as_f64_le(data, pos + 24)?;
        let volume = read_f32_as_f64_le(data, pos + 28)?;
        let float_shares = read_f32_as_f64_le(data, pos + 32)?;
        pos += BAR_RECORD_BYTES;

        let bar_pre_close = prev_close;
        prev_close = Some(close);
        // The first returned bar is the extra reference bar requested by `count + 1`.
        if idx == 0 {
            continue;
        }
        bars.push(RawMacBar {
            trading_date,
            datetime,
            raw_ymd,
            raw_seconds,
            open,
            high,
            low,
            close,
            amount,
            volume,
            float_shares,
            pre_close: bar_pre_close,
        });
    }

    let (name, decimal) = if pos + SUMMARY_BYTES <= data.len() {
        let name = decode_gbk_field(&data[pos..pos + 44]);
        let raw_decimal = data[pos + 44];
        let decimal = if (1..=6).contains(&raw_decimal) {
            raw_decimal
        } else {
            2
        };
        (name, decimal)
    } else {
        (String::new(), 2)
    };

    Ok(MacSymbolBarsReply {
        market,
        code,
        period,
        start,
        name,
        decimal,
        bars,
    })
}

#[allow(clippy::too_many_arguments)]
fn validate_reply_metadata(
    actual_market: u16,
    actual_code: &str,
    actual_period: u8,
    actual_start: u32,
    has_records: bool,
    expected_market: Market,
    expected_symbol: &str,
    expected_period: u16,
    expected_start: u32,
) -> Result<(), MacError> {
    if !has_records && actual_code.is_empty() {
        return Ok(());
    }
    if actual_market != expected_market.code_u16()
        || !actual_code.eq_ignore_ascii_case(expected_symbol)
    {
        return Err(MacError::WrongInstrument {
            expected_market: expected_market.code_u16(),
            expected_symbol: expected_symbol.to_string(),
            actual_market,
            actual_symbol: actual_code.to_string(),
        });
    }
    if u16::from(actual_period) != expected_period {
        return Err(MacError::WrongPeriod {
            expected: expected_period,
            actual: actual_period,
        });
    }
    if actual_start != expected_start {
        return Err(MacError::WrongOffset {
            expected: expected_start,
            actual: actual_start,
        });
    }
    Ok(())
}

/// Parses daily cutoff date strings (`YYYY-MM-DD`, `YYYYMMDD`, or timestamp forms)
/// without slicing across UTF-8 character boundaries.
pub fn parse_cutoff_date(input: &str) -> Result<NaiveDate, MacError> {
    let trimmed = input.trim();
    if trimmed.is_empty() || !trimmed.is_ascii() {
        return Err(MacError::InvalidDate(input.to_string()));
    }
    if trimmed.len() == 10 {
        return NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
            .map_err(|_| MacError::InvalidDate(input.to_string()));
    }
    if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return NaiveDate::parse_from_str(trimmed, "%Y%m%d")
            .map_err(|_| MacError::InvalidDate(input.to_string()));
    }
    if trimmed.len() == 14 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return NaiveDateTime::parse_from_str(trimmed, "%Y%m%d%H%M%S")
            .map(|dt| dt.date())
            .map_err(|_| MacError::InvalidDate(input.to_string()));
    }
    for format in [
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%dT%H:%M:%S",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, format) {
            return Ok(dt.date());
        }
    }
    Err(MacError::InvalidDate(input.to_string()))
}

pub async fn exchange_symbol_bars<S>(
    stream: &mut S,
    request: &MacSymbolBarsRequest,
) -> Result<MacSymbolBarsReply, MacError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let req_bytes = encode_symbol_bars_request(request)?;
    stream
        .write_all(&req_bytes)
        .await
        .map_err(|error| MacError::Io(error.to_string()))?;

    let mut header_bytes = [0u8; RESPONSE_HEADER_BYTES];
    stream
        .read_exact(&mut header_bytes)
        .await
        .map_err(|error| MacError::Io(error.to_string()))?;
    let header = decode_response_header(&header_bytes)?;

    let mut body = vec![0u8; usize::from(header.zip_size)];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|error| MacError::Io(error.to_string()))?;

    let payload = decompress_body(header, &body)?;
    parse_symbol_bars_payload(
        &payload,
        request.market,
        &request.symbol,
        request.period,
        request.start,
    )
}

struct MacPaginator {
    market: Market,
    symbol: String,
    instrument_key: String,
    period: KlinePeriod,
    base_period: KlinePeriod,
    tdx_period: u16,
    agg_factor: usize,
    adjust: Adjust,
    effective_limit: usize,
    needed_raw_matching: usize,
    before: Option<KlineCutoff>,
    host: Option<String>,
    by_dt: BTreeMap<NaiveDateTime, RawMacBar>,
    offset: u32,
    name: String,
    decimal: u8,
    saw_any_bar: bool,
    server_exhausted: bool,
}

impl MacPaginator {
    #[allow(clippy::too_many_arguments)]
    fn new(
        market: Market,
        symbol: &str,
        instrument_key: String,
        period: KlinePeriod,
        adjust: Adjust,
        limit: usize,
        before: Option<KlineCutoff>,
        host: Option<String>,
    ) -> Result<Self, MacError> {
        if limit == 0 {
            return Err(MacError::InvalidParameter("请求条数必须大于 0。".into()));
        }
        let (base_period, tdx_period, agg_factor) = period.resolve_tdx_plan();
        let effective_limit = limit.min(MAX_DEEP_BARS);
        let needed_raw_matching = effective_limit
            .saturating_mul(agg_factor)
            .min(MAX_DEEP_BARS);
        Ok(Self {
            market,
            symbol: symbol.trim().to_string(),
            instrument_key,
            period,
            base_period,
            tdx_period,
            agg_factor,
            adjust,
            effective_limit,
            needed_raw_matching,
            before,
            host,
            by_dt: BTreeMap::new(),
            offset: 0,
            name: String::new(),
            decimal: 2,
            saw_any_bar: false,
            server_exhausted: false,
        })
    }

    fn offset(&self) -> u32 {
        self.offset
    }

    fn tdx_period(&self) -> u16 {
        self.tdx_period
    }

    /// Consumes one chunk reply and returns `Ok(true)` if pagination should continue.
    fn push_reply(&mut self, reply: MacSymbolBarsReply) -> Result<bool, MacError> {
        validate_reply_metadata(
            reply.market,
            &reply.code,
            reply.period,
            reply.start,
            !reply.bars.is_empty(),
            self.market,
            &self.symbol,
            self.tdx_period,
            self.offset,
        )?;
        if self.name.is_empty() && !reply.name.is_empty() {
            self.name = reply.name;
        }
        if (1..=6).contains(&reply.decimal) {
            self.decimal = reply.decimal;
        }

        let page_len = reply.bars.len();
        if page_len == 0 {
            self.server_exhausted = true;
            return Ok(false);
        }
        self.saw_any_bar = true;

        let mut added = 0usize;
        for bar in reply.bars {
            if let Entry::Vacant(slot) = self.by_dt.entry(bar.datetime) {
                slot.insert(bar);
                added += 1;
            }
        }
        if added == 0 {
            return Err(MacError::DuplicatePage { start: self.offset });
        }

        self.offset = self.offset.saturating_add(page_len as u32);

        let matching = match self.before {
            Some(cutoff) => self
                .by_dt
                .keys()
                .filter(|&&dt| cutoff.matches_datetime(dt))
                .count(),
            None => self.by_dt.len(),
        };
        Ok(matching <= self.needed_raw_matching && self.by_dt.len() < MAX_DEEP_BARS)
    }

    fn finish(self) -> Result<DailyKLinePage, MacError> {
        if !self.saw_any_bar {
            return Err(MacError::NoData);
        }

        let all_sorted: Vec<RawMacBar> = self.by_dt.into_values().collect();
        let volume_unit = match self.period {
            KlinePeriod::Week
            | KlinePeriod::Month
            | KlinePeriod::Quarter
            | KlinePeriod::HalfYear
            | KlinePeriod::Year => "手",
            _ => "股",
        };
        let actual_adjust = if self.period.is_minute() {
            Adjust::None
        } else {
            self.adjust
        };

        let mut converted: Vec<(NaiveDateTime, DailyBar)> = Vec::with_capacity(all_sorted.len());
        for (idx, raw) in all_sorted.iter().enumerate() {
            let prev_close = if idx > 0 {
                Some(all_sorted[idx - 1].close)
            } else {
                raw.pre_close
            };
            converted.push((
                raw.datetime,
                convert_bar(raw, prev_close, self.decimal, self.base_period),
            ));
        }

        let KlineWindow {
            bars,
            oldest: oldest_dt,
            latest: latest_dt,
            next_cursor,
        } = paginate_bars(
            converted,
            self.period,
            self.agg_factor,
            self.decimal,
            self.effective_limit,
            self.before,
            self.server_exhausted,
        );
        let has_more = next_cursor.is_some();

        Ok(DailyKLinePage {
            code: format!("{}.{}", self.symbol, self.market.suffix()),
            instrument_key: self.instrument_key,
            name: self.name,
            source: SOURCE_ID.to_string(),
            source_label: SOURCE_LABEL.to_string(),
            host: self.host,
            period: self.period.code().to_string(),
            bar_time_format: self.period.bar_time_format().to_string(),
            volume_unit: volume_unit.to_string(),
            price_decimals: self.decimal,
            timezone: "Asia/Shanghai".to_string(),
            synthetic: false,
            requested_adjust: self.adjust,
            actual_adjust,
            latest_trading_date: latest_dt.map(|dt| format_bar_time(dt, self.period)),
            oldest_trading_date: oldest_dt.map(|dt| format_bar_time(dt, self.period)),
            next_before_date: next_cursor.clone(),
            next_before_cursor: next_cursor,
            has_more,
            bars,
        })
    }
}

fn infer_instrument_key(market: Market, symbol: &str) -> String {
    Instrument::from_parts(market.suffix(), symbol)
        .map(|inst| inst.storage_key())
        .unwrap_or_else(|| format!("{}:stock:{}", market.suffix(), symbol.trim()))
}

/// Paginates daily MAC bars backwards from newest (`start = 0`), advancing `start` by each
/// page's actual returned bar count (typically 699 rather than 700) to match legacy `go-stock`
/// without gaps or duplicates.
pub async fn paginate_daily_bars<F>(
    market: Market,
    symbol: &str,
    adjust: Adjust,
    limit: usize,
    before: Option<NaiveDate>,
    host: Option<String>,
    fetch_chunk: F,
) -> Result<DailyKLinePage, MacError>
where
    F: AsyncFnMut(u32, u16) -> Result<MacSymbolBarsReply, MacError>,
{
    paginate_period_bars(
        market,
        symbol,
        infer_instrument_key(market, symbol),
        KlinePeriod::Day,
        adjust,
        limit,
        before.map(KlineCutoff::Date),
        host,
        fetch_chunk,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn paginate_period_bars<F>(
    market: Market,
    symbol: &str,
    instrument_key: String,
    period: KlinePeriod,
    adjust: Adjust,
    limit: usize,
    before: Option<KlineCutoff>,
    host: Option<String>,
    mut fetch_chunk: F,
) -> Result<DailyKLinePage, MacError>
where
    F: AsyncFnMut(u32, u16) -> Result<MacSymbolBarsReply, MacError>,
{
    let mut paginator = MacPaginator::new(
        market,
        symbol,
        instrument_key,
        period,
        adjust,
        limit,
        before,
        host,
    )?;
    loop {
        let reply = fetch_chunk(paginator.offset(), MAC_REQUEST_PAGE_SIZE).await?;
        if !paginator.push_reply(reply)? {
            break;
        }
    }
    paginator.finish()
}

pub async fn probe_reachable_hosts(hosts: &[String], probe_timeout: Duration) -> Vec<String> {
    let mut set = JoinSet::new();
    for addr in hosts {
        let addr = addr.clone();
        set.spawn(async move {
            let started = Instant::now();
            match timeout(probe_timeout, TcpStream::connect(&addr)).await {
                Ok(Ok(stream)) => {
                    drop(stream);
                    Some((started.elapsed(), addr))
                }
                _ => None,
            }
        });
    }

    let mut reachable = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(Some(item)) = joined {
            reachable.push(item);
        }
    }
    reachable.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    reachable.into_iter().map(|(_, addr)| addr).collect()
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_kline_with_connector<C, Fut, S>(
    market: Market,
    symbol: &str,
    instrument_key: String,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
    config: &MacClientConfig,
    connect: C,
) -> Result<DailyKLinePage, MacError>
where
    C: FnMut(String) -> Fut,
    Fut: Future<Output = Result<S, MacError>>,
    S: AsyncRead + AsyncWrite + Unpin,
{
    if limit == 0 {
        return Err(MacError::InvalidParameter("请求条数必须大于 0。".into()));
    }
    if config.hosts.is_empty() {
        return Err(MacError::Connect("未配置通达信 MAC 主站地址。".into()));
    }
    let deadline = Instant::now() + config.request_timeout;
    fetch_kline_from_candidates_with(
        &config.hosts,
        market,
        symbol,
        instrument_key,
        period,
        limit,
        before,
        adjust,
        deadline,
        config.io_timeout,
        connect,
    )
    .await
}

pub async fn fetch_daily_kline(
    market: Market,
    symbol: &str,
    limit: usize,
    adjust: Adjust,
    config: &MacClientConfig,
) -> Result<DailyKLinePage, MacError> {
    fetch_kline_inner(
        market,
        symbol,
        infer_instrument_key(market, symbol),
        KlinePeriod::Day,
        limit,
        None,
        adjust,
        config,
    )
    .await
}

pub async fn fetch_daily_kline_before(
    market: Market,
    symbol: &str,
    limit: usize,
    before: &str,
    adjust: Adjust,
    config: &MacClientConfig,
) -> Result<DailyKLinePage, MacError> {
    let cutoff = parse_cutoff_date(before)?;
    fetch_kline_inner(
        market,
        symbol,
        infer_instrument_key(market, symbol),
        KlinePeriod::Day,
        limit,
        Some(KlineCutoff::Date(cutoff)),
        adjust,
        config,
    )
    .await
}

pub async fn fetch_kline(
    instrument: &Instrument,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
    config: &MacClientConfig,
) -> Result<DailyKLinePage, MacError> {
    let market = Market::from_code(instrument.market.as_ref())?;
    let mut page = fetch_kline_inner(
        market,
        instrument.symbol.as_ref(),
        instrument.storage_key(),
        period,
        limit,
        before,
        adjust,
        config,
    )
    .await?;
    if page.name.is_empty() {
        page.name = instrument.name.to_string();
    }
    Ok(page)
}

#[allow(clippy::too_many_arguments)]
async fn fetch_kline_inner(
    market: Market,
    symbol: &str,
    instrument_key: String,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
    config: &MacClientConfig,
) -> Result<DailyKLinePage, MacError> {
    if limit == 0 {
        return Err(MacError::InvalidParameter("请求条数必须大于 0。".into()));
    }
    if config.hosts.is_empty() {
        return Err(MacError::Connect("未配置通达信 MAC 主站地址。".into()));
    }

    let deadline = Instant::now() + config.request_timeout;
    let candidates = if config.hosts.len() == 1 {
        config.hosts.clone()
    } else {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(MacError::Timeout);
        }
        let probe_budget = config
            .probe_timeout
            .min(remaining / 3)
            .max(Duration::from_millis(1));
        let probed = probe_reachable_hosts(&config.hosts, probe_budget).await;
        if probed.is_empty() {
            config.hosts.iter().take(3).cloned().collect()
        } else {
            probed
        }
    };

    fetch_kline_from_candidates_with(
        &candidates,
        market,
        symbol,
        instrument_key,
        period,
        limit,
        before,
        adjust,
        deadline,
        config.io_timeout,
        |addr| async move {
            let stream = TcpStream::connect(&addr)
                .await
                .map_err(|error| MacError::Connect(format!("{addr}: {error}")))?;
            let _ = stream.set_nodelay(true);
            Ok(stream)
        },
    )
    .await
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn fetch_daily_from_candidates_with<C, Fut, S>(
    candidates: &[String],
    market: Market,
    symbol: &str,
    limit: usize,
    before: Option<NaiveDate>,
    adjust: Adjust,
    deadline: Instant,
    io_timeout: Duration,
    connect: C,
) -> Result<DailyKLinePage, MacError>
where
    C: FnMut(String) -> Fut,
    Fut: Future<Output = Result<S, MacError>>,
    S: AsyncRead + AsyncWrite + Unpin,
{
    fetch_kline_from_candidates_with(
        candidates,
        market,
        symbol,
        infer_instrument_key(market, symbol),
        KlinePeriod::Day,
        limit,
        before.map(KlineCutoff::Date),
        adjust,
        deadline,
        io_timeout,
        connect,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn fetch_kline_from_candidates_with<C, Fut, S>(
    candidates: &[String],
    market: Market,
    symbol: &str,
    instrument_key: String,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
    deadline: Instant,
    io_timeout: Duration,
    mut connect: C,
) -> Result<DailyKLinePage, MacError>
where
    C: FnMut(String) -> Fut,
    Fut: Future<Output = Result<S, MacError>>,
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut last_error: Option<MacError> = None;
    let total_candidates = candidates.len();

    for (idx, addr) in candidates.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_error.unwrap_or(MacError::Timeout));
        }
        let remaining_hosts = (total_candidates - idx) as u32;
        let host_budget = (remaining / remaining_hosts)
            .min(io_timeout)
            .max(Duration::from_millis(1));

        let connect_fut = connect(addr.clone());
        let key_clone = instrument_key.clone();
        let attempt = async move {
            let mut stream = connect_fut.await?;
            fetch_kline_from_stream(
                &mut stream,
                addr,
                market,
                symbol,
                key_clone,
                period,
                limit,
                before,
                adjust,
                host_budget,
            )
            .await
        };

        match timeout(host_budget, attempt).await {
            Ok(Ok(page)) => return Ok(page),
            Ok(Err(error)) => {
                last_error = Some(error);
            }
            Err(_) => {
                last_error = Some(MacError::Timeout);
            }
        }
    }

    Err(last_error.unwrap_or_else(|| MacError::Connect("无可用的通达信 MAC 主站。".into())))
}

#[allow(clippy::too_many_arguments)]
async fn fetch_kline_from_stream<S>(
    stream: &mut S,
    addr: &str,
    market: Market,
    symbol: &str,
    instrument_key: String,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
    io_timeout: Duration,
) -> Result<DailyKLinePage, MacError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let symbol_owned = symbol.trim().to_string();
    let wire_adjust = if period.is_minute() {
        Adjust::None
    } else {
        adjust
    };
    let mut paginator = MacPaginator::new(
        market,
        &symbol_owned,
        instrument_key,
        period,
        adjust,
        limit,
        before,
        Some(addr.to_string()),
    )?;
    loop {
        let req = MacSymbolBarsRequest::for_period(
            market,
            symbol_owned.clone(),
            paginator.tdx_period(),
            paginator.offset(),
            MAC_REQUEST_PAGE_SIZE,
            wire_adjust,
        );
        let reply = timeout(io_timeout, exchange_symbol_bars(stream, &req))
            .await
            .map_err(|_| MacError::Timeout)??;
        if !paginator.push_reply(reply)? {
            break;
        }
    }
    paginator.finish()
}

fn convert_bar(
    raw: &RawMacBar,
    prev_close: Option<f64>,
    decimal: u8,
    period: KlinePeriod,
) -> DailyBar {
    let turnover_rate = if raw.float_shares > 0.0 && raw.volume > 0.0 {
        let rate = round_half_away_2(raw.volume / (raw.float_shares * 10_000.0) * 100.0);
        (rate > 0.0 && rate <= 1000.0).then_some(rate)
    } else {
        None
    };

    let (change_value, change_percent, amplitude) = match prev_close.filter(|price| *price > 0.0) {
        Some(prev) => (
            Some(round_ties_even(raw.close - prev, decimal)),
            Some(round_ties_even((raw.close - prev) / prev * 100.0, 2)),
            Some(round_ties_even((raw.high - raw.low) / prev * 100.0, 2)),
        ),
        None => (None, None, None),
    };

    DailyBar {
        trading_date: format_bar_time(raw.datetime, period),
        open: round_ties_even(raw.open, decimal),
        high: round_ties_even(raw.high, decimal),
        low: round_ties_even(raw.low, decimal),
        close: round_ties_even(raw.close, decimal),
        volume: normalize_zero(raw.volume.round_ties_even()),
        amount: round_ties_even(raw.amount, 2),
        turnover_rate,
        change_value,
        change_percent,
        amplitude,
        volume_ratio: None,
    }
}

/// Fills 5-day volume ratio starting at index 5 (`cur_vol / avg(prev 5 positive vols)`),
/// matching legacy `FetchKLineWithFallback`'s `fillVolumeRatio`.
pub(crate) fn fill_volume_ratio(bars: &mut [DailyBar]) {
    if bars.len() < 6 {
        return;
    }
    for i in 5..bars.len() {
        let cur_vol = bars[i].volume;
        if cur_vol <= 0.0 {
            continue;
        }
        let mut sum = 0.0;
        let mut valid_days = 0usize;
        for prev in &bars[i - 5..i] {
            if prev.volume > 0.0 {
                sum += prev.volume;
                valid_days += 1;
            }
        }
        if valid_days > 0 {
            let avg = sum / valid_days as f64;
            if avg > 0.0 {
                bars[i].volume_ratio = Some(round_ties_even(cur_vol / avg, 2));
            }
        }
    }
}

fn decode_gbk_field(bytes: &[u8]) -> String {
    let (decoded, _) = GB18030.decode_without_bom_handling(bytes);
    decoded
        .replace('\0', "")
        .trim_end_matches('\u{FFFD}')
        .trim_matches(|ch: char| ch.is_control())
        .to_string()
}

fn parse_packed_ymd(ymd: u32) -> Result<NaiveDate, MacError> {
    let year = i32::try_from(ymd / 10_000).map_err(|_| MacError::InvalidRecord)?;
    let month = (ymd % 10_000) / 100;
    let day = ymd % 100;
    if !(1990..=2100).contains(&year) {
        return Err(MacError::InvalidRecord);
    }
    NaiveDate::from_ymd_opt(year, month, day).ok_or(MacError::InvalidRecord)
}

fn parse_mac_datetime(date: NaiveDate, raw_seconds: u32) -> Result<NaiveDateTime, MacError> {
    if raw_seconds == 0 {
        return date.and_hms_opt(0, 0, 0).ok_or(MacError::InvalidRecord);
    }
    let hour = raw_seconds / 3600;
    let minute = (raw_seconds % 3600) / 60;
    let second = raw_seconds % 60;
    if hour >= 24 || minute >= 60 || second >= 60 {
        return Err(MacError::InvalidRecord);
    }
    date.and_hms_opt(hour, minute, second)
        .ok_or(MacError::InvalidRecord)
}

fn read_u32_le(data: &[u8], offset: usize) -> Result<u32, MacError> {
    let slice = data.get(offset..offset + 4).ok_or(MacError::Truncated)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32_as_f64_le(data: &[u8], offset: usize) -> Result<f64, MacError> {
    let bits = read_u32_le(data, offset)?;
    let value = f64::from(f32::from_bits(bits));
    if !value.is_finite() {
        return Err(MacError::InvalidRecord);
    }
    Ok(value)
}

pub(crate) fn round_ties_even(value: f64, decimals: u8) -> f64 {
    let scale = 10_f64.powi(i32::from(decimals));
    normalize_zero((value * scale).round_ties_even() / scale)
}

fn round_half_away_2(value: f64) -> f64 {
    normalize_zero((value * 100.0).round() / 100.0)
}

pub(crate) fn normalize_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

/// Request for `MACTickCharts` (`0x123e`, strictly isolated to `SH/SZ/BJ` via `Market`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacTickChartsRequest {
    pub market: Market,
    pub symbol: String,
    pub query_date: u32,
    pub days: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawMacTickPoint {
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub volume: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawMacTickChartDay {
    pub date: String,
    pub pre_close: f64,
    pub points: Vec<RawMacTickPoint>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MacTickChartsReply {
    pub market: u16,
    pub code: String,
    pub name: String,
    pub decimal: u8,
    pub pre_close: f64,
    /// Chronologically ascending trading days (`oldest -> newest`).
    pub days: Vec<RawMacTickChartDay>,
}

/// Request for `MACTransactions` (`0x122f`, strictly isolated to `SH/SZ/BJ` via `Market`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacTransactionsRequest {
    pub market: Market,
    pub symbol: String,
    pub query_date: u32,
    pub start: u32,
    pub count: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawMacTick {
    pub time: String,
    pub price: f64,
    pub volume: u64,
    pub trade_num: u32,
    /// `0 = BUY`, `1 = SELL`, `2 = NEUTRAL`.
    pub side: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MacTransactionsReply {
    pub market: u16,
    pub code: String,
    pub query_date: u32,
    pub start: u32,
    pub total: u32,
    pub ticks: Vec<RawMacTick>,
}

/// Encodes `KMSG_MACTICKCHARTS` (`0x123e`, 50B) matching locked `gotdx`.
pub fn encode_tick_charts_request(req: &MacTickChartsRequest) -> Result<[u8; 50], MacError> {
    let symbol = req.symbol.trim();
    if symbol.is_empty() || !symbol.is_ascii() || symbol.len() > 22 {
        return Err(MacError::InvalidParameter(format!(
            "标的代码「{}」长度须为 1..=22 字节的 ASCII 字符。",
            req.symbol
        )));
    }
    let days = if req.days == 0 { 1 } else { req.days.min(5) };
    let mut frame = [0u8; 50];
    frame[0] = 0x01;
    frame[5] = 0x01;
    frame[6..8].copy_from_slice(&40u16.to_le_bytes());
    frame[8..10].copy_from_slice(&40u16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_MACTICKCHARTS.to_le_bytes());
    frame[12..14].copy_from_slice(&req.market.code_u16().to_le_bytes());
    frame[14..14 + symbol.len()].copy_from_slice(symbol.as_bytes());
    frame[36..40].copy_from_slice(&req.query_date.to_le_bytes());
    frame[40..42].copy_from_slice(&days.to_le_bytes());
    frame[42..44].copy_from_slice(&1u16.to_le_bytes());
    Ok(frame)
}

/// Encodes `KMSG_MACTRANSACTIONS` (`0x122f`, 56B) matching locked `gotdx`.
pub fn encode_transactions_request(req: &MacTransactionsRequest) -> Result<[u8; 56], MacError> {
    let symbol = req.symbol.trim();
    if symbol.is_empty() || !symbol.is_ascii() || symbol.len() > 22 {
        return Err(MacError::InvalidParameter(format!(
            "标的代码「{}」长度须为 1..=22 字节的 ASCII 字符。",
            req.symbol
        )));
    }
    let count = if req.count == 0 {
        MAC_TX_PAGE_SIZE
    } else {
        req.count
    };
    let mut frame = [0u8; 56];
    frame[0] = 0x01;
    frame[5] = 0x01;
    frame[6..8].copy_from_slice(&46u16.to_le_bytes());
    frame[8..10].copy_from_slice(&46u16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_MACTRANSACTIONS.to_le_bytes());
    frame[12..14].copy_from_slice(&req.market.code_u16().to_le_bytes());
    frame[14..14 + symbol.len()].copy_from_slice(symbol.as_bytes());
    frame[36..40].copy_from_slice(&req.query_date.to_le_bytes());
    frame[40..44].copy_from_slice(&req.start.to_le_bytes());
    frame[44..46].copy_from_slice(&count.to_le_bytes());
    Ok(frame)
}

fn format_packed_ymd(raw: u32) -> Option<String> {
    if raw == 0 {
        return None;
    }
    parse_packed_ymd(raw)
        .ok()
        .map(|d| d.format("%Y-%m-%d").to_string())
}

pub fn parse_tick_charts_payload(
    data: &[u8],
    expected_market: Market,
    expected_symbol: &str,
    requested_days: u16,
) -> Result<MacTickChartsReply, MacError> {
    if data.len() < 71 {
        return Err(MacError::Truncated);
    }
    let market = u16::from_le_bytes([data[0], data[1]]);
    let code = decode_gbk_field(&data[2..24]);
    let mut dates = [0u32; 5];
    let mut pre_closes = [0.0f64; 5];
    for i in 0..5 {
        dates[i] = read_u32_le(data, 24 + i * 4)?;
        pre_closes[i] = read_f32_as_f64_le(data, 44 + i * 4)?;
    }
    let raw_day_count = u16::from_le_bytes([data[64], data[65]]);
    let total = u16::from_le_bytes([data[69], data[70]]);

    if (total > 0 || !code.is_empty())
        && (market != expected_market.code_u16() || !code.eq_ignore_ascii_case(expected_symbol))
    {
        return Err(MacError::WrongInstrument {
            expected_market: expected_market.code_u16(),
            expected_symbol: expected_symbol.to_string(),
            actual_market: market,
            actual_symbol: code,
        });
    }

    let mut pos = 71usize;
    let needed = pos + usize::from(total) * 14;
    if needed > data.len() {
        return Err(MacError::Truncated);
    }

    let mut items: Vec<(u16, RawMacTickPoint)> = Vec::with_capacity(usize::from(total));
    for _ in 0..total {
        let minutes = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let shifted = minutes.saturating_add(1);
        let hh = (shifted / 60) % 24;
        let mm = shifted % 60;
        let price = read_f32_as_f64_le(data, pos + 2)?;
        let avg = read_f32_as_f64_le(data, pos + 6)?;
        let vol = u16::from_le_bytes([data[pos + 10], data[pos + 11]]);
        pos += 14;

        items.push((
            minutes,
            RawMacTickPoint {
                time: format!("{hh:02}:{mm:02}"),
                price,
                avg,
                volume: u64::from(vol),
            },
        ));
    }

    let mut days: Vec<RawMacTickChartDay> = Vec::new();
    if raw_day_count > 0 && !items.is_empty() {
        let mut current_day = 0usize;
        let make_day = |idx: usize| RawMacTickChartDay {
            date: dates
                .get(idx)
                .copied()
                .and_then(format_packed_ymd)
                .unwrap_or_default(),
            pre_close: pre_closes.get(idx).copied().unwrap_or(0.0),
            points: Vec::new(),
        };
        let mut day = make_day(current_day);
        for (i, (minute, point)) in items.iter().enumerate() {
            day.points.push(point.clone());
            if current_day + 1 >= usize::from(raw_day_count) {
                continue;
            }
            if let Some((next_min, _)) = items.get(i + 1)
                && *next_min <= *minute
            {
                days.push(day);
                current_day += 1;
                day = make_day(current_day);
            }
        }
        days.push(day);
    }

    let max_days = usize::from(requested_days.max(1));
    if days.len() > max_days {
        days.truncate(max_days);
    }
    // Filter out empty placeholder days and normalize to chronological ascending order (oldest -> newest).
    days.retain(|d| !d.points.is_empty());
    days.sort_by(|a, b| a.date.cmp(&b.date));

    let (name, decimal, summary_pre_close) = if pos + SUMMARY_BYTES <= data.len() {
        let name = decode_gbk_field(&data[pos..pos + 44]);
        let raw_dec = data[pos + 44];
        let dec = if (1..=6).contains(&raw_dec) {
            raw_dec
        } else {
            2
        };
        let pc = read_f32_as_f64_le(data, pos + 64).unwrap_or(0.0);
        (name, dec, pc)
    } else {
        (String::new(), 2, 0.0)
    };

    let pre_close = days
        .last()
        .map(|d| d.pre_close)
        .filter(|p| *p > 0.0)
        .unwrap_or(summary_pre_close);

    Ok(MacTickChartsReply {
        market,
        code,
        name,
        decimal,
        pre_close,
        days,
    })
}

pub fn decode_raw_tick_charts_frame(
    frame: &[u8],
    expected_market: Market,
    expected_symbol: &str,
    requested_days: u16,
) -> Result<MacTickChartsReply, MacError> {
    let header = decode_response_header_for(frame, KMSG_MACTICKCHARTS)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(MacError::Truncated);
    }
    let payload = decompress_body(header, &frame[RESPONSE_HEADER_BYTES..expected_len])?;
    parse_tick_charts_payload(&payload, expected_market, expected_symbol, requested_days)
}

pub fn parse_transactions_payload(
    data: &[u8],
    expected_market: Market,
    expected_symbol: &str,
) -> Result<MacTransactionsReply, MacError> {
    if data.len() < 39 {
        return Err(MacError::Truncated);
    }
    let market = u16::from_le_bytes([data[0], data[1]]);
    let code = decode_gbk_field(&data[2..24]);
    let query_date = read_u32_le(data, 24)?;
    let count = u16::from_le_bytes([data[29], data[30]]);
    let start = read_u32_le(data, 31)?;
    let total = read_u32_le(data, 35)?;

    if (count > 0 || !code.is_empty())
        && (market != expected_market.code_u16() || !code.eq_ignore_ascii_case(expected_symbol))
    {
        return Err(MacError::WrongInstrument {
            expected_market: expected_market.code_u16(),
            expected_symbol: expected_symbol.to_string(),
            actual_market: market,
            actual_symbol: code,
        });
    }

    let mut pos = 39usize;
    if pos + usize::from(count) * 18 > data.len() {
        return Err(MacError::Truncated);
    }

    let mut ticks = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let seconds = read_u32_le(data, pos)?;
        let price = read_f32_as_f64_le(data, pos + 4)?;
        let vol = read_u32_le(data, pos + 8)?;
        let trade_count = read_u32_le(data, pos + 12)?;
        let raw_side = u16::from_le_bytes([data[pos + 16], data[pos + 17]]);
        pos += 18;

        let hh = (seconds / 3600) % 24;
        let mm = (seconds % 3600) / 60;
        let ss = seconds % 60;
        let side = match raw_side {
            0 => 0,
            1 => 1,
            _ => 2,
        };
        ticks.push(RawMacTick {
            time: format!("{hh:02}:{mm:02}:{ss:02}"),
            price,
            volume: u64::from(vol),
            trade_num: trade_count,
            side,
        });
    }

    Ok(MacTransactionsReply {
        market,
        code,
        query_date,
        start,
        total,
        ticks,
    })
}

pub fn decode_raw_transactions_frame(
    frame: &[u8],
    expected_market: Market,
    expected_symbol: &str,
) -> Result<MacTransactionsReply, MacError> {
    let header = decode_response_header_for(frame, KMSG_MACTRANSACTIONS)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(MacError::Truncated);
    }
    let payload = decompress_body(header, &frame[RESPONSE_HEADER_BYTES..expected_len])?;
    parse_transactions_payload(&payload, expected_market, expected_symbol)
}

async fn exchange_mac_frame<S>(
    stream: &mut S,
    request_bytes: &[u8],
    expected_method: u16,
) -> Result<Vec<u8>, MacError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream
        .write_all(request_bytes)
        .await
        .map_err(|error| MacError::Io(error.to_string()))?;
    let mut header_bytes = [0u8; RESPONSE_HEADER_BYTES];
    stream
        .read_exact(&mut header_bytes)
        .await
        .map_err(|error| MacError::Io(error.to_string()))?;
    let header = decode_response_header_for(&header_bytes, expected_method)?;
    let mut body = vec![0u8; usize::from(header.zip_size)];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|error| MacError::Io(error.to_string()))?;
    decompress_body(header, &body)
}

async fn run_mac_on_candidates<T, F, Fut>(
    config: &MacClientConfig,
    mut op: F,
) -> Result<(T, String), MacError>
where
    F: FnMut(TcpStream, Duration) -> Fut,
    Fut: Future<Output = Result<T, MacError>>,
{
    if config.hosts.is_empty() {
        return Err(MacError::Connect("未配置通达信 MAC 主站地址。".into()));
    }
    let deadline = Instant::now() + config.request_timeout;
    let candidates = if config.hosts.len() == 1 {
        config.hosts.clone()
    } else {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(MacError::Timeout);
        }
        let probe_budget = config
            .probe_timeout
            .min(remaining / 3)
            .max(Duration::from_millis(1));
        let probed = probe_reachable_hosts(&config.hosts, probe_budget).await;
        if probed.is_empty() {
            config.hosts.iter().take(3).cloned().collect()
        } else {
            probed
        }
    };

    let total = candidates.len();
    let mut last_error: Option<MacError> = None;
    for (idx, addr) in candidates.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_error.unwrap_or(MacError::Timeout));
        }
        let remaining_hosts = (total - idx) as u32;
        let host_budget = (remaining / remaining_hosts)
            .min(config.io_timeout)
            .max(Duration::from_millis(1));

        let stream = match timeout(host_budget, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                stream
            }
            Ok(Err(e)) => {
                last_error = Some(MacError::Connect(format!("{addr}: {e}")));
                continue;
            }
            Err(_) => {
                last_error = Some(MacError::Timeout);
                continue;
            }
        };

        match timeout(host_budget, op(stream, host_budget)).await {
            Ok(Ok(val)) => return Ok((val, addr.clone())),
            Ok(Err(err)) => last_error = Some(err),
            Err(_) => last_error = Some(MacError::Timeout),
        }
    }

    Err(last_error.unwrap_or_else(|| MacError::Connect("无可用的通达信 MAC 主站。".into())))
}

pub(crate) async fn fetch_auction(
    market: u16,
    symbol: &str,
    config: &MacClientConfig,
) -> Result<(Vec<crate::auction::AuctionRow>, String), MacError> {
    const METHOD: u16 = 0x123d;
    if !matches!(market, 3 | 4) || symbol.is_empty() || !symbol.is_ascii() || symbol.len() > 22 {
        return Err(MacError::InvalidParameter(symbol.into()));
    }
    let mut request = [0u8; 54];
    request[0] = 0x01;
    request[5] = 0x01;
    request[6..8].copy_from_slice(&44u16.to_le_bytes());
    request[8..10].copy_from_slice(&44u16.to_le_bytes());
    request[10..12].copy_from_slice(&METHOD.to_le_bytes());
    request[12..14].copy_from_slice(&market.to_le_bytes());
    request[14..14 + symbol.len()].copy_from_slice(symbol.as_bytes());
    request[40..44].copy_from_slice(&500u32.to_le_bytes());
    run_mac_on_candidates(config, |mut stream, _| async move {
        let payload = exchange_mac_frame(&mut stream, &request, METHOD).await?;
        let count = read_u32_le(&payload, 24)?;
        if u16::from_le_bytes([payload[0], payload[1]]) != market
            || !decode_gbk_field(&payload[2..24]).eq_ignore_ascii_case(symbol)
        {
            return Err(MacError::InvalidParameter(
                "竞价响应标的与请求不同。".into(),
            ));
        }
        crate::auction::parse_rows(&payload, 36, count as usize, true)
            .map_err(|_| MacError::Truncated)
    })
    .await
}

/// Fetches 1..=5 trading days of timeshare data via `MACTickCharts` (`0x123e`) for `SH/SZ/BJ`.
pub async fn fetch_tick_charts(
    market: Market,
    symbol: &str,
    query_date: Option<NaiveDate>,
    days: u16,
    config: &MacClientConfig,
) -> Result<(MacTickChartsReply, String), MacError> {
    let qdate = query_date
        .and_then(|d| d.format("%Y%m%d").to_string().parse::<u32>().ok())
        .unwrap_or(0);
    let req = MacTickChartsRequest {
        market,
        symbol: symbol.trim().to_string(),
        query_date: qdate,
        days: days.clamp(1, 5),
    };
    let req_bytes = encode_tick_charts_request(&req)?;
    let sym = req.symbol.clone();
    let req_days = req.days;
    run_mac_on_candidates(config, |mut stream, budget| {
        let sym = sym.clone();
        async move {
            let payload = timeout(
                budget,
                exchange_mac_frame(&mut stream, &req_bytes, KMSG_MACTICKCHARTS),
            )
            .await
            .map_err(|_| MacError::Timeout)??;
            let reply = parse_tick_charts_payload(&payload, market, &sym, req_days)?;
            if reply.days.is_empty() {
                return Err(MacError::NoData);
            }
            if let Some(date) = query_date {
                let expected = date.to_string();
                let actual = &reply.days.last().expect("nonempty").date;
                if (req_days == 1 && *actual != expected) || *actual > expected {
                    return Err(MacError::WrongTradeDate {
                        expected,
                        actual: actual.clone(),
                    });
                }
            }
            Ok(reply)
        }
    })
    .await
}

/// Fetches full-day ticks (second-level timestamps) via `MACTransactions` (`0x122f`) for `SH/SZ/BJ`,
/// assembling pages in strictly ascending chronological order (`oldest -> newest`).
pub async fn fetch_full_transactions(
    market: Market,
    symbol: &str,
    query_date: Option<NaiveDate>,
    config: &MacClientConfig,
) -> Result<(Vec<RawMacTick>, Option<String>, String), MacError> {
    let qdate = query_date
        .and_then(|d| d.format("%Y%m%d").to_string().parse::<u32>().ok())
        .unwrap_or(0);
    let sym = symbol.trim().to_string();
    let mut tx_config = config.clone();
    tx_config.request_timeout = tx_config.request_timeout.max(Duration::from_secs(18));
    tx_config.io_timeout = tx_config.io_timeout.max(Duration::from_secs(12));

    let ((ticks, trade_date), host) = run_mac_on_candidates(&tx_config, |mut stream, budget| {
        let sym = sym.clone();
        async move {
            let mut pages: Vec<Vec<RawMacTick>> = Vec::new();
            let mut start: u32 = 0;
            let mut total_collected = 0usize;
            let mut echoed_date: Option<String> = None;

            loop {
                let req = MacTransactionsRequest {
                    market,
                    symbol: sym.clone(),
                    query_date: qdate,
                    start,
                    count: MAC_TX_PAGE_SIZE,
                };
                let req_bytes = encode_transactions_request(&req)?;
                let payload = timeout(
                    budget,
                    exchange_mac_frame(&mut stream, &req_bytes, KMSG_MACTRANSACTIONS),
                )
                .await
                .map_err(|_| MacError::Timeout)??;
                let reply = parse_transactions_payload(&payload, market, &sym)?;
                if reply.query_date != 0 {
                    let actual =
                        format_packed_ymd(reply.query_date).ok_or(MacError::InvalidRecord)?;
                    if let Some(expected) = query_date
                        .map(|date| date.to_string())
                        .or_else(|| echoed_date.clone())
                        && actual != expected
                    {
                        return Err(MacError::WrongTradeDate { expected, actual });
                    }
                    echoed_date = Some(actual);
                }
                let page_len = reply.ticks.len();
                if page_len == 0 {
                    break;
                }
                total_collected += page_len;
                pages.push(reply.ticks);
                start = start.saturating_add(page_len as u32);
                if page_len < usize::from(MAC_TX_PAGE_SIZE)
                    || (reply.total > 0 && start >= reply.total)
                    || total_collected >= MAX_FULL_TICKS
                {
                    break;
                }
            }

            let mut ascending = Vec::with_capacity(total_collected.min(MAX_FULL_TICKS));
            for page in pages.into_iter().rev() {
                ascending.extend(page);
            }
            if ascending.len() > MAX_FULL_TICKS {
                let drop_front = ascending.len() - MAX_FULL_TICKS;
                ascending.drain(0..drop_front);
            }
            Ok((ascending, echoed_date))
        }
    })
    .await?;

    Ok((ticks, trade_date, host))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::io::Write;

    use flate2::{Compression, write::ZlibEncoder};
    use serde::Deserialize;

    use super::*;
    use crate::instrument::SAMPLE;

    const QFQ_START0_FRAME: &[u8] =
        include_bytes!("../tests/fixtures/mac-sz002241-daily-qfq-start0.frame.bin");
    const QFQ_START699_FRAME: &[u8] =
        include_bytes!("../tests/fixtures/mac-sz002241-daily-qfq-start699.frame.bin");
    const NONE_START699_FRAME: &[u8] =
        include_bytes!("../tests/fixtures/mac-sz002241-daily-none-start699.frame.bin");
    const EXPECTED_JSON: &str =
        include_str!("../tests/fixtures/mac-sz002241-daily-qfq-expected.json");

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ExpectedFixture {
        legacy_commit: String,
        gotdx_version: String,
        source: String,
        captured_host: String,
        code: String,
        name: String,
        period: String,
        adjust: String,
        page1_limit: usize,
        page2_limit: usize,
        page2_before: String,
        requests: ExpectedRequests,
        page1: Vec<LegacyKLineRow>,
        page2: Vec<LegacyKLineRow>,
        unadjusted_spot_checks: Vec<LegacyKLineRow>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ExpectedRequests {
        qfq_start0_hex: String,
        qfq_start699_hex: String,
        none_start699_hex: String,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct LegacyKLineRow {
        day: String,
        open: String,
        close: String,
        high: String,
        low: String,
        volume: String,
        amount: String,
        change_percent: String,
        change_value: String,
        amplitude: String,
        turnover_rate: String,
    }

    fn to_hex(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    }

    fn format_opt_2(value: Option<f64>) -> String {
        value.map(|v| format!("{v:.2}")).unwrap_or_default()
    }

    fn assert_bar_matches_legacy(bar: &DailyBar, legacy: &LegacyKLineRow, check_changes: bool) {
        assert_eq!(bar.trading_date, legacy.day, "date mismatch");
        assert_eq!(
            format!("{:.2}", bar.open),
            legacy.open,
            "open mismatch on {}",
            legacy.day
        );
        assert_eq!(
            format!("{:.2}", bar.close),
            legacy.close,
            "close mismatch on {}",
            legacy.day
        );
        assert_eq!(
            format!("{:.2}", bar.high),
            legacy.high,
            "high mismatch on {}",
            legacy.day
        );
        assert_eq!(
            format!("{:.2}", bar.low),
            legacy.low,
            "low mismatch on {}",
            legacy.day
        );
        assert_eq!(
            format!("{:.0}", bar.volume),
            legacy.volume,
            "volume mismatch on {}",
            legacy.day
        );
        assert_eq!(
            format!("{:.2}", bar.amount),
            legacy.amount,
            "amount mismatch on {}",
            legacy.day
        );
        assert_eq!(
            format_opt_2(bar.turnover_rate),
            legacy.turnover_rate,
            "turnover mismatch on {}",
            legacy.day
        );
        if check_changes {
            assert_eq!(
                format_opt_2(bar.change_percent),
                legacy.change_percent,
                "changePercent mismatch on {}",
                legacy.day
            );
            assert_eq!(
                format_opt_2(bar.change_value),
                legacy.change_value,
                "changeValue mismatch on {}",
                legacy.day
            );
            assert_eq!(
                format_opt_2(bar.amplitude),
                legacy.amplitude,
                "amplitude mismatch on {}",
                legacy.day
            );
        }
    }

    #[test]
    fn encodes_requests_byte_for_byte_with_locked_gotdx() {
        let expected: ExpectedFixture = serde_json::from_str(EXPECTED_JSON).unwrap();
        assert_eq!(
            expected.legacy_commit,
            "b8535cbb0f876c51f8e2f0b5e24736357de4faef"
        );
        assert_eq!(expected.gotdx_version, "v0.0.0-20261104115407-efb26be10d62");

        let req0 = encode_symbol_bars_request(&MacSymbolBarsRequest::daily(
            Market::Sz,
            "002241",
            0,
            MAC_REQUEST_PAGE_SIZE,
            Adjust::Qfq,
        ))
        .unwrap();
        let req699 = encode_symbol_bars_request(&MacSymbolBarsRequest::daily(
            Market::Sz,
            "002241",
            699,
            MAC_REQUEST_PAGE_SIZE,
            Adjust::Qfq,
        ))
        .unwrap();
        let req_none = encode_symbol_bars_request(&MacSymbolBarsRequest::daily(
            Market::Sz,
            "002241",
            699,
            MAC_REQUEST_PAGE_SIZE,
            Adjust::None,
        ))
        .unwrap();

        assert_eq!(to_hex(&req0), expected.requests.qfq_start0_hex);
        assert_eq!(to_hex(&req699), expected.requests.qfq_start699_hex);
        assert_eq!(to_hex(&req_none), expected.requests.none_start699_hex);
    }

    #[tokio::test]
    async fn replays_legacy_qfq_recent_and_earlier_pages_offline() {
        let expected: ExpectedFixture = serde_json::from_str(EXPECTED_JSON).unwrap();
        assert_eq!(expected.code, SAMPLE.ts_code());
        assert_eq!(expected.source, SOURCE_ID);
        assert_eq!(expected.period, DAILY_PERIOD_CODE);
        assert_eq!(expected.adjust, Adjust::Qfq.as_str());
        assert_eq!(expected.page1.len(), expected.page1_limit);
        assert_eq!(expected.page2.len(), expected.page2_limit);

        let fixture_chunk = |start: u32, count: u16| {
            assert_eq!(count, MAC_REQUEST_PAGE_SIZE);
            let frame = match start {
                0 => QFQ_START0_FRAME,
                699 => QFQ_START699_FRAME,
                other => panic!("unexpected MAC start offset {other}"),
            };
            let result =
                decode_raw_frame(frame, Market::Sz, &SAMPLE.symbol, KLINE_TYPE_DAILY, start);
            async move { result }
        };

        // Page 1: recent 800 daily QFQ bars (spans start=0 and start=699 across the 699-bar server cap).
        let page1 = paginate_daily_bars(
            Market::Sz,
            &SAMPLE.symbol,
            Adjust::Qfq,
            expected.page1_limit,
            None,
            Some(expected.captured_host.clone()),
            fixture_chunk,
        )
        .await
        .unwrap();

        assert_eq!(page1.code, expected.code);
        assert_eq!(page1.name, expected.name);
        assert_eq!(page1.source, SOURCE_ID);
        assert_eq!(page1.requested_adjust, Adjust::Qfq);
        assert_eq!(page1.actual_adjust, Adjust::Qfq);
        assert!(page1.has_more);
        assert_eq!(page1.bars.len(), 800);
        assert_eq!(page1.oldest_trading_date.as_deref(), Some("2023-08-08"));
        assert_eq!(page1.latest_trading_date.as_deref(), Some("2026-11-26"));
        assert_eq!(page1.next_before_date.as_deref(), Some("2023-08-07"));

        // Page 2: earlier 400 daily QFQ bars strictly before page 1's earliest date.
        let cutoff = parse_cutoff_date(&expected.page2_before).unwrap();
        assert_eq!(
            cutoff,
            parse_cutoff_date(page1.next_before_date.as_deref().unwrap()).unwrap()
        );
        let page2 = paginate_daily_bars(
            Market::Sz,
            &SAMPLE.symbol,
            Adjust::Qfq,
            expected.page2_limit,
            Some(cutoff),
            Some(expected.captured_host.clone()),
            fixture_chunk,
        )
        .await
        .unwrap();

        assert_eq!(page2.code, expected.code);
        assert_eq!(page2.name, expected.name);
        assert_eq!(page2.source, SOURCE_ID);
        assert_eq!(page2.requested_adjust, Adjust::Qfq);
        assert_eq!(page2.actual_adjust, Adjust::Qfq);
        assert!(page2.has_more);
        assert_eq!(page2.bars.len(), 400);
        assert_eq!(page2.oldest_trading_date.as_deref(), Some("2021-12-14"));
        assert_eq!(page2.latest_trading_date.as_deref(), Some("2023-08-07"));
        assert_eq!(page2.next_before_date.as_deref(), Some("2021-12-13"));

        // Compare every single bar of Page 1 (800 bars) against unmodified legacy go-stock.
        // Note: legacy GetMACKLineData drops change fields on bar 0 after slicing, while our
        // paginator retains the true prior trading day (2023-08-07 close 17.06) already loaded.
        for (index, (bar, legacy)) in page1.bars.iter().zip(expected.page1.iter()).enumerate() {
            assert_bar_matches_legacy(bar, legacy, index > 0);
        }
        assert_eq!(page1.bars[0].change_value, Some(-0.07));
        assert_eq!(page1.bars[0].change_percent, Some(-0.41));
        assert_eq!(page1.bars[0].amplitude, Some(1.47));

        // Compare every single bar of Page 2 (400 bars) against unmodified legacy go-stock.
        for (bar, legacy) in page2.bars.iter().zip(expected.page2.iter()) {
            assert_bar_matches_legacy(bar, legacy, true);
        }

        // Verify strict ordering, uniqueness, and zero overlap across Page 2 -> Page 1.
        let page1_oldest = &page1.bars[0].trading_date;
        let page2_newest = &page2.bars[page2.bars.len() - 1].trading_date;
        assert!(
            page2_newest < page1_oldest,
            "page2 newest ({page2_newest}) must be strictly earlier than page1 oldest ({page1_oldest})"
        );

        let mut seen = HashSet::with_capacity(page1.bars.len() + page2.bars.len());
        let combined: Vec<&DailyBar> = page2.bars.iter().chain(page1.bars.iter()).collect();
        for pair in combined.windows(2) {
            assert!(
                pair[0].trading_date < pair[1].trading_date,
                "dates must be strictly ascending: {} vs {}",
                pair[0].trading_date,
                pair[1].trading_date
            );
        }
        for bar in &combined {
            assert!(
                seen.insert(bar.trading_date.as_str()),
                "duplicate date {}",
                bar.trading_date
            );
        }
        assert_eq!(seen.len(), 1200);

        // Verify chunk boundary continuity (2024-01-04 from start=699 -> 2024-01-05 from start=0).
        let jan04 = page1
            .bars
            .iter()
            .find(|b| b.trading_date == "2024-01-04")
            .unwrap();
        let jan05 = page1
            .bars
            .iter()
            .find(|b| b.trading_date == "2024-01-05")
            .unwrap();
        assert_eq!(jan04.close, 18.77);
        assert_eq!(jan05.close, 18.88);
        assert_eq!(jan05.change_value, Some(0.11));
        assert_eq!(jan05.change_percent, Some(0.59));

        // Verify 5-day volume ratio matches legacy FetchKLineWithFallback's fillVolumeRatio.
        assert!(page1.bars[..5].iter().all(|bar| bar.volume_ratio.is_none()));
        assert_eq!(page1.bars[5].volume_ratio, Some(1.25));
        assert_eq!(page1.bars.last().unwrap().volume_ratio, Some(0.69));
    }

    #[test]
    fn distinguishes_qfq_from_unadjusted_on_fixed_historical_dates() {
        let expected: ExpectedFixture = serde_json::from_str(EXPECTED_JSON).unwrap();
        let qfq_chunk = decode_raw_frame(
            QFQ_START699_FRAME,
            Market::Sz,
            &SAMPLE.symbol,
            KLINE_TYPE_DAILY,
            699,
        )
        .unwrap();
        let none_chunk = decode_raw_frame(
            NONE_START699_FRAME,
            Market::Sz,
            &SAMPLE.symbol,
            KLINE_TYPE_DAILY,
            699,
        )
        .unwrap();
        assert_eq!(qfq_chunk.bars.len(), 699);
        assert_eq!(none_chunk.bars.len(), 699);

        let find_close = |reply: &MacSymbolBarsReply, date: &str| {
            let target = NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap();
            let bar = reply
                .bars
                .iter()
                .find(|b| b.trading_date == target)
                .unwrap();
            round_ties_even(bar.close, reply.decimal)
        };

        // Fixed historical dates before subsequent dividends must differ between QFQ and None,
        // and unadjusted values must match legacy GetMACKLineData(..., "none").
        for spot in &expected.unadjusted_spot_checks {
            if spot.day == "2023-08-08" || spot.day == "2024-01-04" {
                let qfq_close = find_close(&qfq_chunk, &spot.day);
                let none_close = find_close(&none_chunk, &spot.day);
                assert_eq!(format!("{none_close:.2}"), spot.close);
                assert!(
                    qfq_close < none_close,
                    "expected QFQ ({qfq_close}) < unadjusted ({none_close}) on {}",
                    spot.day
                );
            }
        }
        assert_eq!(find_close(&qfq_chunk, "2023-08-08"), 16.99);
        assert_eq!(find_close(&none_chunk, "2023-08-08"), 17.89);
    }

    #[tokio::test]
    async fn exchanges_zlib_compressed_frame_over_async_stream() {
        let uncompressed_payload = &QFQ_START0_FRAME[RESPONSE_HEADER_BYTES..];
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(uncompressed_payload).unwrap();
        let compressed = encoder.finish().unwrap();
        assert!(compressed.len() < uncompressed_payload.len());

        let mut header = [0u8; RESPONSE_HEADER_BYTES];
        header.copy_from_slice(&QFQ_START0_FRAME[..RESPONSE_HEADER_BYTES]);
        let zip_size = u16::try_from(compressed.len()).unwrap();
        let unzip_size = u16::try_from(uncompressed_payload.len()).unwrap();
        header[12..14].copy_from_slice(&zip_size.to_le_bytes());
        header[14..16].copy_from_slice(&unzip_size.to_le_bytes());

        let (mut client, mut server) = tokio::io::duplex(65_536);
        let req = MacSymbolBarsRequest::daily(
            Market::Sz,
            SAMPLE.symbol.as_ref(),
            0,
            MAC_REQUEST_PAGE_SIZE,
            Adjust::Qfq,
        );
        let expected_req = encode_symbol_bars_request(&req).unwrap();

        let server_task = tokio::spawn(async move {
            let mut got_req = [0u8; REQUEST_FRAME_BYTES];
            server.read_exact(&mut got_req).await.unwrap();
            assert_eq!(got_req, expected_req);
            server.write_all(&header).await.unwrap();
            server.write_all(&compressed).await.unwrap();
        });

        let reply = exchange_symbol_bars(&mut client, &req).await.unwrap();
        server_task.await.unwrap();

        let direct = decode_raw_frame(
            QFQ_START0_FRAME,
            Market::Sz,
            &SAMPLE.symbol,
            KLINE_TYPE_DAILY,
            0,
        )
        .unwrap();
        assert_eq!(reply, direct);
    }

    #[tokio::test]
    async fn distinguishes_exhausted_history_empty_server_and_bad_frames() {
        // 1. Exhausted history when cutoff precedes earliest available bar -> Ok(empty, has_more=false).
        let exhausted = paginate_daily_bars(
            Market::Sz,
            &SAMPLE.symbol,
            Adjust::Qfq,
            400,
            Some(NaiveDate::from_ymd_opt(2020, 1, 1).unwrap()),
            None,
            |start, _| async move {
                match start {
                    0 => decode_raw_frame(
                        QFQ_START0_FRAME,
                        Market::Sz,
                        &SAMPLE.symbol,
                        KLINE_TYPE_DAILY,
                        0,
                    ),
                    699 => decode_raw_frame(
                        QFQ_START699_FRAME,
                        Market::Sz,
                        &SAMPLE.symbol,
                        KLINE_TYPE_DAILY,
                        699,
                    ),
                    _ => Ok(MacSymbolBarsReply {
                        market: Market::Sz.code_u16(),
                        code: SAMPLE.symbol.to_string(),
                        period: KLINE_TYPE_DAILY as u8,
                        start,
                        name: SAMPLE.name.to_string(),
                        decimal: 2,
                        bars: Vec::new(),
                    }),
                }
            },
        )
        .await
        .unwrap();
        assert!(exhausted.bars.is_empty());
        assert!(!exhausted.has_more);
        assert_eq!(exhausted.next_before_date, None);

        // 2. Empty response from the very first offset -> Err(NoData) (source failure, not exhausted history).
        let no_data = paginate_daily_bars(
            Market::Sz,
            &SAMPLE.symbol,
            Adjust::Qfq,
            400,
            None,
            None,
            |start, _| async move {
                Ok(MacSymbolBarsReply {
                    market: Market::Sz.code_u16(),
                    code: SAMPLE.symbol.to_string(),
                    period: KLINE_TYPE_DAILY as u8,
                    start,
                    name: String::new(),
                    decimal: 2,
                    bars: Vec::new(),
                })
            },
        )
        .await
        .unwrap_err();
        assert_eq!(no_data, MacError::NoData);

        // 3. Duplicate-page server (same bars echoed at next offset) returns DuplicatePage error
        //    rather than falsely marking history as exhausted.
        let mut calls = 0usize;
        let dup_err = paginate_daily_bars(
            Market::Sz,
            &SAMPLE.symbol,
            Adjust::Qfq,
            800,
            None,
            None,
            |start, _| {
                calls += 1;
                async move {
                    let mut reply = decode_raw_frame(
                        QFQ_START0_FRAME,
                        Market::Sz,
                        &SAMPLE.symbol,
                        KLINE_TYPE_DAILY,
                        0,
                    )?;
                    reply.start = start;
                    Ok(reply)
                }
            },
        )
        .await
        .unwrap_err();
        assert_eq!(calls, 2);
        assert_eq!(dup_err, MacError::DuplicatePage { start: 699 });

        // 4. Server ignoring start offset (echoing start=0 when offset=699) returns WrongOffset.
        let wrong_offset_page = paginate_daily_bars(
            Market::Sz,
            &SAMPLE.symbol,
            Adjust::Qfq,
            800,
            None,
            None,
            |_, _| async move {
                decode_raw_frame(
                    QFQ_START0_FRAME,
                    Market::Sz,
                    &SAMPLE.symbol,
                    KLINE_TYPE_DAILY,
                    0,
                )
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            wrong_offset_page,
            MacError::WrongOffset {
                expected: 699,
                actual: 0,
            }
        );

        // 5. Wrong method, oversized frame, corrupt zlib, truncated payload, wrong instrument/period/offset.
        let mut bad_method = QFQ_START0_FRAME[..64].to_vec();
        bad_method[10..12].copy_from_slice(&0x0523u16.to_le_bytes());
        assert_eq!(
            decode_raw_frame(&bad_method, Market::Sz, &SAMPLE.symbol, KLINE_TYPE_DAILY, 0)
                .unwrap_err(),
            MacError::WrongMethod {
                expected: KMSG_MACSYMBOLBARS,
                actual: 0x0523,
            }
        );

        let mut oversized = [0u8; RESPONSE_HEADER_BYTES];
        oversized.copy_from_slice(&QFQ_START0_FRAME[..RESPONSE_HEADER_BYTES]);
        oversized[12..14].copy_from_slice(&((MAX_MESSAGE_BYTES + 1) as u16).to_le_bytes());
        assert_eq!(
            decode_response_header(&oversized).unwrap_err(),
            MacError::FrameTooLarge
        );

        let mut bad_zlib = QFQ_START0_FRAME[..RESPONSE_HEADER_BYTES].to_vec();
        bad_zlib[12..14].copy_from_slice(&4u16.to_le_bytes());
        bad_zlib[14..16].copy_from_slice(&64u16.to_le_bytes());
        bad_zlib.extend_from_slice(&[0xff, 0x00, 0xaa, 0x55]);
        assert!(matches!(
            decode_raw_frame(&bad_zlib, Market::Sz, &SAMPLE.symbol, KLINE_TYPE_DAILY, 0),
            Err(MacError::Decompress(_))
        ));

        assert_eq!(
            decode_raw_frame(
                &QFQ_START0_FRAME[..100],
                Market::Sz,
                &SAMPLE.symbol,
                KLINE_TYPE_DAILY,
                0
            )
            .unwrap_err(),
            MacError::Truncated
        );

        assert!(matches!(
            decode_raw_frame(
                QFQ_START0_FRAME,
                Market::Sh,
                &SAMPLE.symbol,
                KLINE_TYPE_DAILY,
                0
            ),
            Err(MacError::WrongInstrument { .. })
        ));
        assert!(matches!(
            decode_raw_frame(QFQ_START0_FRAME, Market::Sz, "000001", KLINE_TYPE_DAILY, 0),
            Err(MacError::WrongInstrument { .. })
        ));
        assert_eq!(
            decode_raw_frame(QFQ_START0_FRAME, Market::Sz, &SAMPLE.symbol, 5, 0).unwrap_err(),
            MacError::WrongPeriod {
                expected: 5,
                actual: KLINE_TYPE_DAILY as u8,
            }
        );
        assert_eq!(
            decode_raw_frame(
                QFQ_START0_FRAME,
                Market::Sz,
                &SAMPLE.symbol,
                KLINE_TYPE_DAILY,
                699
            )
            .unwrap_err(),
            MacError::WrongOffset {
                expected: 699,
                actual: 0,
            }
        );
    }

    #[test]
    fn parses_cutoff_dates_and_rejects_multibyte_or_malformed_inputs_without_panicking() {
        let aug07 = NaiveDate::from_ymd_opt(2023, 8, 7).unwrap();
        for valid in [
            "20230807",
            "2023-08-07",
            " 2023-08-07 ",
            "2023-08-07 15:00",
            "2023-08-07 15:00:00",
            "2023-08-07T15:00",
            "2023-08-07T15:00:00",
            "20230807150000",
        ] {
            assert_eq!(parse_cutoff_date(valid).unwrap(), aug07, "input={valid:?}");
        }

        for invalid in [
            "",
            "   ",
            "20231345",
            "2023-02-29",
            "bad-date",
            "2023-08-07abc",
            "2023-08-07 25:00",
            "20230807999999",
            // Multibyte UTF-8 inputs that previously panicked when sliced at byte index 10.
            "2023-08-你",
            "2023-08-0你",
            "2023-你-07",
            "2023-08-07日",
            "中文日期测试",
        ] {
            assert!(
                matches!(parse_cutoff_date(invalid), Err(MacError::InvalidDate(_))),
                "expected InvalidDate for {invalid:?}"
            );
        }
    }

    #[tokio::test]
    async fn fails_over_when_first_host_stalls_within_request_timeout() {
        let stalled_addr = "mock-stalled:7709".to_string();
        let healthy_addr = "mock-healthy:7709".to_string();

        let (stalled_client, mut stalled_server) = tokio::io::duplex(1024);
        let stalled_task = tokio::spawn(async move {
            let mut req = [0u8; REQUEST_FRAME_BYTES];
            let _ = stalled_server.read_exact(&mut req).await;
            // Hold the connection open without replying so per-host budget must cut it off.
            tokio::time::sleep(Duration::from_secs(10)).await;
        });

        let (healthy_client, mut healthy_server) = tokio::io::duplex(65_536);
        let healthy_task = tokio::spawn(async move {
            for expected_start in [0u32, 699u32] {
                let mut req = [0u8; REQUEST_FRAME_BYTES];
                healthy_server.read_exact(&mut req).await.unwrap();
                let start = u32::from_le_bytes([req[40], req[41], req[42], req[43]]);
                assert_eq!(start, expected_start);
                let frame = if start == 0 {
                    QFQ_START0_FRAME
                } else {
                    QFQ_START699_FRAME
                };
                healthy_server.write_all(frame).await.unwrap();
            }
        });

        let mut streams = std::collections::HashMap::from([
            (stalled_addr.clone(), stalled_client),
            (healthy_addr.clone(), healthy_client),
        ]);

        // Even though io_timeout (8s) exceeds request_timeout (600ms), per-host budgeting caps
        // the stalled primary host (~300ms) so the healthy secondary host completes in time.
        let started = Instant::now();
        let request_timeout = Duration::from_millis(600);
        let page = fetch_daily_from_candidates_with(
            &[stalled_addr, healthy_addr.clone()],
            Market::Sz,
            &SAMPLE.symbol,
            DEFAULT_INITIAL_LIMIT,
            None,
            Adjust::Qfq,
            started + request_timeout,
            IO_TIMEOUT,
            |addr| {
                let res = streams
                    .remove(&addr)
                    .ok_or_else(|| MacError::Connect(format!("missing mock host {addr}")));
                async move { res }
            },
        )
        .await
        .unwrap();

        assert!(started.elapsed() < request_timeout + Duration::from_millis(200));
        assert_eq!(page.host.as_deref(), Some(healthy_addr.as_str()));
        assert_eq!(page.bars.len(), DEFAULT_INITIAL_LIMIT);
        assert_eq!(page.oldest_trading_date.as_deref(), Some("2023-08-08"));
        assert_eq!(page.latest_trading_date.as_deref(), Some("2026-11-26"));

        healthy_task.await.unwrap();
        stalled_task.abort();
    }

    #[tokio::test]
    async fn replays_captured_mac_minute_week_quarter_year_frames_and_10m_aggregation() {
        const MAC_1M: &[u8] = include_bytes!("../tests/fixtures/mac-sz002241-1m-none.frame.bin");
        const MAC_5M: &[u8] = include_bytes!("../tests/fixtures/mac-sz002241-5m-none.frame.bin");
        const MAC_WEEK: &[u8] = include_bytes!("../tests/fixtures/mac-sz002241-week-qfq.frame.bin");
        const MAC_QUARTER: &[u8] =
            include_bytes!("../tests/fixtures/mac-sz002241-quarter-qfq.frame.bin");
        const MAC_YEAR: &[u8] = include_bytes!("../tests/fixtures/mac-sz002241-year-qfq.frame.bin");

        let empty_reply = |period: u8, start: u32| MacSymbolBarsReply {
            market: Market::Sz.code_u16(),
            code: SAMPLE.symbol.to_string(),
            period,
            start,
            name: SAMPLE.name.to_string(),
            decimal: 2,
            bars: Vec::new(),
        };

        // 5-minute with minute cursor pagination
        let p5m = paginate_period_bars(
            Market::Sz,
            &SAMPLE.symbol,
            SAMPLE.storage_key(),
            KlinePeriod::Min5,
            Adjust::None,
            10,
            None,
            None,
            |start, _| async move {
                if start == 0 {
                    decode_raw_frame(MAC_5M, Market::Sz, &SAMPLE.symbol, 0, 0)
                } else {
                    Ok(empty_reply(0, start))
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(p5m.period, "5");
        assert_eq!(p5m.bar_time_format, "datetime");
        assert_eq!(p5m.volume_unit, "股");
        assert_eq!(p5m.bars.len(), 10);
        assert!(p5m.has_more);
        assert_eq!(p5m.latest_trading_date.as_deref(), Some("2026-11-27 15:00"));
        assert_eq!(p5m.next_before_cursor.as_deref().map(str::len), Some(14));

        // 10-minute aggregated from 1-minute (30 bars -> 3 aggregated bars)
        let p10m = paginate_period_bars(
            Market::Sz,
            &SAMPLE.symbol,
            SAMPLE.storage_key(),
            KlinePeriod::Min10,
            Adjust::None,
            10,
            None,
            None,
            |start, _| async move {
                if start == 0 {
                    decode_raw_frame(MAC_1M, Market::Sz, &SAMPLE.symbol, 8, 0)
                } else {
                    Ok(empty_reply(8, start))
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(p10m.period, "10");
        assert_eq!(p10m.bar_time_format, "datetime");
        assert_eq!(p10m.bars.len(), 3);
        assert_eq!(p10m.bars.last().unwrap().trading_date, "2026-11-27 15:00");

        // Week / Quarter / Year frames decode cleanly and report `手` volume unit
        for (frame, period, tdx_code, expected_len) in [
            (MAC_WEEK, KlinePeriod::Week, 5u16, 20usize),
            (MAC_QUARTER, KlinePeriod::Quarter, 10u16, 10usize),
            (MAC_YEAR, KlinePeriod::Year, 11u16, 10usize),
        ] {
            let page = paginate_period_bars(
                Market::Sz,
                &SAMPLE.symbol,
                SAMPLE.storage_key(),
                period,
                Adjust::Qfq,
                expected_len,
                None,
                None,
                |start, _| async move {
                    if start == 0 {
                        decode_raw_frame(frame, Market::Sz, &SAMPLE.symbol, tdx_code, 0)
                    } else {
                        Ok(empty_reply(tdx_code as u8, start))
                    }
                },
            )
            .await
            .unwrap();
            assert_eq!(page.period, period.code());
            assert_eq!(page.bar_time_format, "date");
            assert_eq!(page.volume_unit, "手");
            assert_eq!(page.bars.len(), expected_len);
            assert_eq!(page.latest_trading_date.as_deref(), Some("2026-11-27"));
        }
    }

    #[tokio::test]
    #[ignore = "makes a read-only request to TDX MAC"]
    async fn live_tdx_mac_daily_kline_pages() {
        let config = MacClientConfig::default();
        let market = Market::from_code(&SAMPLE.market).unwrap();
        let page1 = fetch_daily_kline(
            market,
            &SAMPLE.symbol,
            DEFAULT_INITIAL_LIMIT,
            Adjust::Qfq,
            &config,
        )
        .await
        .unwrap();
        assert_eq!(page1.code, SAMPLE.ts_code());
        assert_eq!(page1.source, SOURCE_ID);
        assert_eq!(page1.requested_adjust, Adjust::Qfq);
        assert_eq!(page1.actual_adjust, Adjust::Qfq);
        assert_eq!(page1.bars.len(), DEFAULT_INITIAL_LIMIT);
        assert!(page1.has_more);

        let next_before = page1
            .next_before_date
            .as_deref()
            .expect("page1 must provide next_before_date");
        let page2 = fetch_daily_kline_before(
            market,
            &SAMPLE.symbol,
            DEFAULT_PAGE_LIMIT,
            next_before,
            Adjust::Qfq,
            &config,
        )
        .await
        .unwrap();
        assert_eq!(page2.code, SAMPLE.ts_code());
        assert_eq!(page2.source, SOURCE_ID);
        assert_eq!(page2.bars.len(), DEFAULT_PAGE_LIMIT);

        let page1_oldest = page1.oldest_trading_date.as_deref().unwrap();
        let page2_newest = page2.latest_trading_date.as_deref().unwrap();
        assert!(page2_newest < page1_oldest);

        let mut seen = HashSet::new();
        for bar in page2.bars.iter().chain(page1.bars.iter()) {
            assert!(seen.insert(bar.trading_date.as_str()));
        }
        assert_eq!(seen.len(), page1.bars.len() + page2.bars.len());

        // Also check unadjusted on the same recent window to confirm QFQ adjustment is active.
        let page1_none = fetch_daily_kline(
            market,
            &SAMPLE.symbol,
            DEFAULT_INITIAL_LIMIT,
            Adjust::None,
            &config,
        )
        .await
        .unwrap();
        assert_eq!(page1_none.bars.len(), page1.bars.len());
        assert_eq!(page1_none.bars[0].trading_date, page1.bars[0].trading_date);
        assert_ne!(page1_none.bars[0].close, page1.bars[0].close);

        // Verify real upstream end-of-history (prior to 002241.SZ IPO on 2008-05-22).
        let before_ipo = fetch_daily_kline_before(
            market,
            &SAMPLE.symbol,
            DEFAULT_PAGE_LIMIT,
            "2008-05-01",
            Adjust::Qfq,
            &config,
        )
        .await
        .unwrap();
        assert!(before_ipo.bars.is_empty());
        assert!(!before_ipo.has_more);
        assert_eq!(before_ipo.next_before_date, None);

        println!(
            "source={} host={:?} code={} name={}\npage1 ({} bars): {} ~ {} (first={:?}, last={:?})\npage2 ({} bars, before={}): {} ~ {} (first={:?}, last={:?})\nunadjusted first close on {}: {} vs qfq {}\nbefore_ipo (2008-05-01): bars={} has_more={}",
            page1.source,
            page1.host,
            page1.code,
            page1.name,
            page1.bars.len(),
            page1.oldest_trading_date.as_deref().unwrap_or(""),
            page1.latest_trading_date.as_deref().unwrap_or(""),
            page1.bars.first(),
            page1.bars.last(),
            page2.bars.len(),
            next_before,
            page2.oldest_trading_date.as_deref().unwrap_or(""),
            page2.latest_trading_date.as_deref().unwrap_or(""),
            page2.bars.first(),
            page2.bars.last(),
            page1.bars[0].trading_date,
            page1_none.bars[0].close,
            page1.bars[0].close,
            before_ipo.bars.len(),
            before_ipo.has_more,
        );
    }

    #[test]
    fn replays_captured_mac_tick_charts_and_mac_transactions_fixtures() {
        const TICK_3D: &[u8] =
            include_bytes!("../tests/fixtures/mac-sz002241-tickcharts-3d.frame.bin");
        const TX_START0: &[u8] =
            include_bytes!("../tests/fixtures/mac-sz002241-tx-start0.frame.bin");

        let req_tc = encode_tick_charts_request(&MacTickChartsRequest {
            market: Market::Sz,
            symbol: "002241".into(),
            query_date: 0,
            days: 3,
        })
        .unwrap();
        assert_eq!(u16::from_le_bytes([req_tc[10], req_tc[11]]), 0x123e);
        assert_eq!(u16::from_le_bytes([req_tc[40], req_tc[41]]), 3);

        let reply = decode_raw_tick_charts_frame(TICK_3D, Market::Sz, "002241", 3).unwrap();
        assert_eq!(reply.name, "歌尔股份");
        assert_eq!(reply.decimal, 2);
        assert_eq!(reply.days.len(), 3);
        // Sorted chronologically ascending (oldest -> newest)
        assert_eq!(reply.days[0].date, "2026-11-25");
        assert_eq!(reply.days[1].date, "2026-11-26");
        assert_eq!(reply.days[2].date, "2026-11-27");
        assert_eq!(reply.days[2].points.len(), 240);
        assert!((reply.days[2].pre_close - 21.61).abs() < 1e-3);
        assert_eq!(reply.days[2].points[0].time, "09:31");
        assert!((reply.days[2].points[0].price - 21.48).abs() < 1e-3);

        // Wrong instrument check rejects symbol mismatch
        assert!(matches!(
            decode_raw_tick_charts_frame(TICK_3D, Market::Sh, "600519", 3),
            Err(MacError::WrongInstrument { .. })
        ));

        let tx_reply = decode_raw_transactions_frame(TX_START0, Market::Sz, "002241").unwrap();
        assert_eq!(tx_reply.query_date, 20_261_127);
        assert_eq!(tx_reply.total, 4777);
        assert_eq!(tx_reply.ticks.len(), 1000);
        assert_eq!(tx_reply.ticks.first().unwrap().time, "14:09:36");
        assert_eq!(tx_reply.ticks.last().unwrap().time, "15:30:00");
        // After-hours side=5 normalized to Neutral (2)
        assert_eq!(tx_reply.ticks.last().unwrap().side, 2);
    }
}
