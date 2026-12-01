use std::{
    collections::{BTreeMap, btree_map::Entry},
    future::Future,
    io::Read,
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use chrono::{NaiveDate, NaiveDateTime};
use flate2::read::ZlibDecoder;
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

use crate::{
    instrument::Instrument,
    kline::{
        KlineCutoff, KlinePeriod, KlineWindow, MAX_DEEP_BARS, decode_tdx_date_num, format_bar_time,
        paginate_bars,
    },
    tdx_mac::{
        Adjust, DailyBar, DailyKLinePage, Market, normalize_zero, probe_reachable_hosts,
        round_ties_even,
    },
};

pub(crate) mod scan;

pub const SOURCE_ID: &str = "tdx";
pub const SOURCE_LABEL: &str = "通达信标准";

/// Built-in standard TDX main quotation hosts from locked `gotdx` (`hosts.go`).
pub const MAIN_HOSTS: &[(&str, &str)] = &[
    ("通达信深圳双线主站1", "110.41.147.114:7709"),
    ("通达信深圳双线主站2", "110.41.2.72:7709"),
    ("通达信上海双线主站4", "123.60.164.122:7709"),
    ("通达信上海双线主站6", "124.70.199.56:7709"),
    ("通达信上海双线主站9", "121.36.225.169:7709"),
    ("通达信上海双线主站10", "123.60.70.228:7709"),
    ("通达信广州双线主站4", "124.71.9.153:7709"),
    ("通达信上海腾讯云1", "122.51.120.217:7709"),
    ("通达信北京腾讯云1", "62.234.50.143:7709"),
    ("通达信广州腾讯云1", "111.230.186.52:7709"),
];

const KMSG_CMD1: u16 = 0x000d;
const KMSG_SECURITYBARS: u16 = 0x0523;
const KMSG_MINUTETIMEDATA: u16 = 0x0537;
const KMSG_HISTORYMINUTETIMEDATE: u16 = 0x0feb;
const KMSG_TRANSACTIONDATA: u16 = 0x0fc5;
const KMSG_TRANSACTIONDATA_TRANS: u16 = 0x0fc6;
const KLINE_TYPE_DAILY: u16 = 4;
const STD_PAGE_SIZE: u16 = 799;
pub const STD_TX_PAGE_SIZE: u16 = 600;
pub const MAX_FULL_TICKS: usize = 50_000;
const RESPONSE_HEADER_BYTES: usize = 16;
const MAX_MESSAGE_BYTES: usize = 1 << 15;
const MAX_UNZIP_RATIO: usize = 8;
const MAX_UNZIP_BYTES: usize = MAX_MESSAGE_BYTES * MAX_UNZIP_RATIO;
const HELLO1_MIN_RESPONSE_BYTES: usize = 189;

static SEQ_COUNTER: AtomicU32 = AtomicU32::new(1);

pub(crate) fn next_seq_id() -> u32 {
    SEQ_COUNTER.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq)]
pub struct TdxStdConfig {
    pub hosts: Vec<String>,
    pub probe_timeout: Duration,
    pub io_timeout: Duration,
    pub request_timeout: Duration,
}

impl Default for TdxStdConfig {
    fn default() -> Self {
        Self {
            hosts: MAIN_HOSTS
                .iter()
                .map(|(_, addr)| (*addr).to_string())
                .collect(),
            probe_timeout: Duration::from_secs(3),
            io_timeout: Duration::from_secs(8),
            request_timeout: Duration::from_secs(8),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StdRespHeader {
    pub i1: u32,
    pub i2: u8,
    pub seq_id: u32,
    pub i3: u8,
    pub method: u16,
    pub zip_size: u16,
    pub unzip_size: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawStdBar {
    pub trading_date: NaiveDate,
    pub datetime: NaiveDateTime,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub amount: f64,
    pub pre_close: Option<f64>,
}

#[derive(Debug, Error, PartialEq)]
pub enum TdxStdError {
    #[error("无效的通达信标准协议参数：{0}")]
    InvalidParameter(String),
    #[error("通达信标准协议请求超时。")]
    Timeout,
    #[error("连接通达信标准行情主站失败（{0}）。")]
    Connect(String),
    #[error("通达信标准协议网络读写失败（{0}）。")]
    Io(String),
    #[error("通达信标准协议握手失败（{0}）。")]
    Handshake(String),
    #[error("通达信标准协议返回了不匹配的命令码（期望 0x{expected:04x}，实际 0x{actual:04x}）。")]
    WrongMethod { expected: u16, actual: u16 },
    #[error("通达信标准协议响应帧超出安全大小上限。")]
    FrameTooLarge,
    #[error("通达信标准协议响应解压失败（{0}）。")]
    Decompress(String),
    #[error("通达信标准协议响应数据不完整（{0}）。")]
    Truncated(String),
    #[error("通达信标准协议返回了异常的 K 线记录。")]
    InvalidRecord,
    #[error("通达信标准协议在偏移 {start} 返回了全量重复的历史分片。")]
    DuplicatePage { start: u16 },
    #[error("通达信主站的异动记录与游标锚点不匹配（偏移 {start}）。")]
    UnusualCursorMismatch { start: u32 },
    #[error("通达信标准主站未返回该标的的 K 线数据。")]
    NoData,
}

pub fn encode_hello1_request(seq_id: u32) -> [u8; 13] {
    let mut frame = [0u8; 13];
    frame[0] = 0x0c;
    frame[1..5].copy_from_slice(&seq_id.to_le_bytes());
    frame[5] = 0x01;
    frame[6..8].copy_from_slice(&3u16.to_le_bytes());
    frame[8..10].copy_from_slice(&3u16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_CMD1.to_le_bytes());
    frame[12] = 0x01;
    frame
}

pub fn encode_security_bars_request(
    seq_id: u32,
    market: Market,
    symbol: &str,
    start: u16,
    count: u16,
    adjust: Adjust,
) -> Result<[u8; 38], TdxStdError> {
    encode_security_bars_request_for_period(
        seq_id,
        market,
        symbol,
        KLINE_TYPE_DAILY,
        start,
        count,
        adjust,
    )
}

pub fn encode_security_bars_request_for_period(
    seq_id: u32,
    market: Market,
    symbol: &str,
    tdx_period: u16,
    start: u16,
    count: u16,
    adjust: Adjust,
) -> Result<[u8; 38], TdxStdError> {
    let trimmed = symbol.trim();
    if trimmed.len() != 6 || !trimmed.is_ascii() {
        return Err(TdxStdError::InvalidParameter(format!(
            "标的代码「{symbol}」须为 6 位 ASCII 字符。"
        )));
    }
    let wire_count = count
        .checked_add(1)
        .ok_or_else(|| TdxStdError::InvalidParameter("单页请求条数溢出。".into()))?;

    let mut frame = [0u8; 38];
    frame[0] = 0x0c;
    frame[1..5].copy_from_slice(&seq_id.to_le_bytes());
    frame[5] = 0x00;
    frame[6..8].copy_from_slice(&0x001cu16.to_le_bytes());
    frame[8..10].copy_from_slice(&0x001cu16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_SECURITYBARS.to_le_bytes());
    frame[12..14].copy_from_slice(&market.code_u16().to_le_bytes());
    frame[14..20].copy_from_slice(trimmed.as_bytes());
    frame[20..22].copy_from_slice(&tdx_period.to_le_bytes());
    frame[22..24].copy_from_slice(&1u16.to_le_bytes());
    frame[24..26].copy_from_slice(&start.to_le_bytes());
    frame[26..28].copy_from_slice(&wire_count.to_le_bytes());
    frame[28..30].copy_from_slice(&adjust.code_u16().to_le_bytes());
    Ok(frame)
}

pub fn decode_response_header(
    bytes: &[u8],
    expected_method: u16,
) -> Result<StdRespHeader, TdxStdError> {
    if bytes.len() < RESPONSE_HEADER_BYTES {
        return Err(TdxStdError::Truncated(format!(
            "header len {} < {RESPONSE_HEADER_BYTES}",
            bytes.len()
        )));
    }
    let header = StdRespHeader {
        i1: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        i2: bytes[4],
        seq_id: u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]),
        i3: bytes[9],
        method: u16::from_le_bytes([bytes[10], bytes[11]]),
        zip_size: u16::from_le_bytes([bytes[12], bytes[13]]),
        unzip_size: u16::from_le_bytes([bytes[14], bytes[15]]),
    };
    if header.method != expected_method {
        return Err(TdxStdError::WrongMethod {
            expected: expected_method,
            actual: header.method,
        });
    }
    if usize::from(header.zip_size) > MAX_MESSAGE_BYTES {
        return Err(TdxStdError::FrameTooLarge);
    }
    if header.zip_size != header.unzip_size && usize::from(header.unzip_size) > MAX_UNZIP_BYTES {
        return Err(TdxStdError::FrameTooLarge);
    }
    Ok(header)
}

pub fn decompress_body(header: StdRespHeader, body: &[u8]) -> Result<Vec<u8>, TdxStdError> {
    if body.len() != usize::from(header.zip_size) {
        return Err(TdxStdError::Truncated(format!(
            "body len {} != zip_size {}",
            body.len(),
            header.zip_size
        )));
    }
    if header.zip_size == header.unzip_size {
        return Ok(body.to_vec());
    }
    let mut decoder = ZlibDecoder::new(body).take((MAX_UNZIP_BYTES + 1) as u64);
    let mut out = Vec::with_capacity(usize::from(header.unzip_size));
    decoder
        .read_to_end(&mut out)
        .map_err(|e| TdxStdError::Decompress(e.to_string()))?;
    if out.len() > MAX_UNZIP_BYTES {
        return Err(TdxStdError::FrameTooLarge);
    }
    Ok(out)
}

pub fn decode_var_price(data: &[u8], pos: &mut usize) -> Result<i64, TdxStdError> {
    let first = *data.get(*pos).ok_or_else(|| {
        TdxStdError::Truncated(format!("varint start pos={} len={}", *pos, data.len()))
    })?;
    let mut value = i64::from(first & 0x3f);
    let negative = (first & 0x40) != 0;
    let mut shift: u32 = 6;

    if (first & 0x80) != 0 {
        loop {
            *pos += 1;
            let byte = *data.get(*pos).ok_or_else(|| {
                TdxStdError::Truncated(format!("varint cont pos={} len={}", *pos, data.len()))
            })?;
            if shift >= 56 {
                return Err(TdxStdError::InvalidRecord);
            }
            value += i64::from(byte & 0x7f) << shift;
            shift += 7;
            if (byte & 0x80) == 0 {
                break;
            }
        }
    }
    *pos += 1;
    Ok(if negative { -value } else { value })
}

fn read_u32_le(data: &[u8], pos: &mut usize) -> Result<u32, TdxStdError> {
    let slice = data
        .get(*pos..*pos + 4)
        .ok_or_else(|| TdxStdError::Truncated(format!("u32 pos={} len={}", *pos, data.len())))?;
    *pos += 4;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32_le(data: &[u8], pos: &mut usize) -> Result<f64, TdxStdError> {
    let bits = read_u32_le(data, pos)?;
    let value = f64::from(f32::from_bits(bits));
    if !value.is_finite() {
        return Err(TdxStdError::InvalidRecord);
    }
    Ok(value)
}

pub fn parse_security_bars_payload(data: &[u8]) -> Result<Vec<RawStdBar>, TdxStdError> {
    parse_security_bars_payload_for_period(data, KLINE_TYPE_DAILY)
}

pub fn parse_security_bars_payload_for_period(
    data: &[u8],
    tdx_period: u16,
) -> Result<Vec<RawStdBar>, TdxStdError> {
    if data.len() < 2 {
        return Err(TdxStdError::Truncated(format!(
            "payload len {} < 2",
            data.len()
        )));
    }
    let raw_count = u16::from_le_bytes([data[0], data[1]]);
    let mut pos = 2usize;
    let mut bars = Vec::with_capacity(usize::from(raw_count).saturating_sub(1));
    let mut pre_close_raw: i64 = 0;

    for idx in 0..raw_count {
        let date_num = read_u32_le(data, &mut pos)?;
        let datetime =
            decode_tdx_date_num(tdx_period, date_num).ok_or(TdxStdError::InvalidRecord)?;
        let open_raw = decode_var_price(data, &mut pos)?;
        let close_raw = decode_var_price(data, &mut pos)?;
        let high_raw = decode_var_price(data, &mut pos)?;
        let low_raw = decode_var_price(data, &mut pos)?;
        let volume = read_f32_le(data, &mut pos)?;
        let amount = read_f32_le(data, &mut pos)?;

        // Probe optional 4-byte index up/down count suffix using the active period's timestamp decoder.
        if pos + 4 <= data.len() {
            let probe_num =
                u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
            if decode_tdx_date_num(tdx_period, probe_num).is_none() {
                pos += 4;
            }
        }

        let bar_pre_close = if idx > 0 && pre_close_raw > 0 {
            Some(pre_close_raw as f64 / 1000.0)
        } else {
            None
        };
        pre_close_raw = close_raw;

        if idx == 0 {
            continue;
        }

        bars.push(RawStdBar {
            trading_date: datetime.date(),
            datetime,
            open: open_raw as f64 / 1000.0,
            high: high_raw as f64 / 1000.0,
            low: low_raw as f64 / 1000.0,
            close: close_raw as f64 / 1000.0,
            volume: volume.max(0.0),
            amount: amount.max(0.0),
            pre_close: bar_pre_close,
        });
    }

    Ok(bars)
}

pub(crate) async fn exchange_frame<S>(
    stream: &mut S,
    request_bytes: &[u8],
    expected_method: u16,
) -> Result<Vec<u8>, TdxStdError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream
        .write_all(request_bytes)
        .await
        .map_err(|e| TdxStdError::Io(e.to_string()))?;
    let mut header_bytes = [0u8; RESPONSE_HEADER_BYTES];
    stream
        .read_exact(&mut header_bytes)
        .await
        .map_err(|e| TdxStdError::Io(e.to_string()))?;
    let header = decode_response_header(&header_bytes, expected_method)?;
    let mut body = vec![0u8; usize::from(header.zip_size)];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|e| TdxStdError::Io(e.to_string()))?;
    decompress_body(header, &body)
}

pub(crate) async fn handshake_hello1<S>(stream: &mut S) -> Result<(), TdxStdError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let req = encode_hello1_request(next_seq_id());
    let payload = exchange_frame(stream, &req, KMSG_CMD1).await?;
    if payload.len() < HELLO1_MIN_RESPONSE_BYTES {
        return Err(TdxStdError::Handshake(format!(
            "Hello1 响应长度不足（{} 字节）",
            payload.len()
        )));
    }
    Ok(())
}

pub async fn fetch_daily_kline(
    market: Market,
    symbol: &str,
    name: &str,
    limit: usize,
    before: Option<NaiveDate>,
    adjust: Adjust,
    config: &TdxStdConfig,
) -> Result<DailyKLinePage, TdxStdError> {
    let key = Instrument::from_parts(market.suffix(), symbol)
        .map(|i| i.storage_key())
        .unwrap_or_else(|| format!("{}:stock:{}", market.suffix(), symbol.trim()));
    fetch_kline_inner(
        market,
        symbol,
        key,
        name,
        KlinePeriod::Day,
        limit,
        before.map(KlineCutoff::Date),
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
    config: &TdxStdConfig,
) -> Result<DailyKLinePage, TdxStdError> {
    let market = Market::from_code(instrument.market.as_ref())
        .map_err(|e| TdxStdError::InvalidParameter(e.to_string()))?;
    fetch_kline_inner(
        market,
        instrument.symbol.as_ref(),
        instrument.storage_key(),
        instrument.name.as_ref(),
        period,
        limit,
        before,
        adjust,
        config,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn fetch_kline_inner(
    market: Market,
    symbol: &str,
    instrument_key: String,
    name: &str,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
    config: &TdxStdConfig,
) -> Result<DailyKLinePage, TdxStdError> {
    if limit == 0 {
        return Err(TdxStdError::InvalidParameter("请求条数必须大于 0。".into()));
    }
    if config.hosts.is_empty() {
        return Err(TdxStdError::Connect("未配置通达信标准主站地址。".into()));
    }

    let deadline = Instant::now() + config.request_timeout;
    let candidates = if config.hosts.len() == 1 {
        config.hosts.clone()
    } else {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(TdxStdError::Timeout);
        }
        let probe_budget = config
            .probe_timeout
            .min(remaining / 3)
            .max(Duration::from_millis(1));
        let probed = probe_reachable_hosts(&config.hosts, probe_budget).await;
        if probed.is_empty() {
            config.hosts.iter().take(3).cloned().collect()
        } else {
            probed.into_iter().take(3).collect()
        }
    };

    fetch_kline_from_candidates_with(
        &candidates,
        market,
        symbol,
        instrument_key,
        name,
        period,
        limit,
        before,
        adjust,
        deadline,
        config.io_timeout,
        |addr| async move {
            let stream = TcpStream::connect(&addr)
                .await
                .map_err(|e| TdxStdError::Connect(format!("{addr}: {e}")))?;
            let _ = stream.set_nodelay(true);
            Ok(stream)
        },
    )
    .await
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_daily_from_candidates_with<C, Fut, S>(
    candidates: &[String],
    market: Market,
    symbol: &str,
    name: &str,
    limit: usize,
    before: Option<NaiveDate>,
    adjust: Adjust,
    deadline: Instant,
    io_timeout: Duration,
    connect: C,
) -> Result<DailyKLinePage, TdxStdError>
where
    C: FnMut(String) -> Fut,
    Fut: Future<Output = Result<S, TdxStdError>>,
    S: AsyncRead + AsyncWrite + Unpin,
{
    let key = Instrument::from_parts(market.suffix(), symbol)
        .map(|i| i.storage_key())
        .unwrap_or_else(|| format!("{}:stock:{}", market.suffix(), symbol.trim()));
    fetch_kline_from_candidates_with(
        candidates,
        market,
        symbol,
        key,
        name,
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
pub(crate) async fn fetch_kline_from_candidates_with<C, Fut, S>(
    candidates: &[String],
    market: Market,
    symbol: &str,
    instrument_key: String,
    name: &str,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
    deadline: Instant,
    io_timeout: Duration,
    mut connect: C,
) -> Result<DailyKLinePage, TdxStdError>
where
    C: FnMut(String) -> Fut,
    Fut: Future<Output = Result<S, TdxStdError>>,
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut last_error: Option<TdxStdError> = None;
    let total = candidates.len();

    for (idx, addr) in candidates.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_error.unwrap_or(TdxStdError::Timeout));
        }
        let remaining_hosts = (total - idx) as u32;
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
                name,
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
            Ok(Err(err)) => last_error = Some(err),
            Err(_) => last_error = Some(TdxStdError::Timeout),
        }
    }

    Err(last_error.unwrap_or_else(|| TdxStdError::Connect("无可用的通达信标准主站。".into())))
}

#[allow(clippy::too_many_arguments)]
async fn fetch_kline_from_stream<S>(
    stream: &mut S,
    addr: &str,
    market: Market,
    symbol: &str,
    instrument_key: String,
    name: &str,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
    io_timeout: Duration,
) -> Result<DailyKLinePage, TdxStdError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    timeout(io_timeout, handshake_hello1(stream))
        .await
        .map_err(|_| TdxStdError::Timeout)??;

    let wire_adjust = if period.is_minute() {
        Adjust::None
    } else {
        adjust
    };
    read_kline_from_stream(
        stream,
        addr,
        market,
        symbol,
        instrument_key,
        name,
        period,
        limit,
        before,
        adjust,
        wire_adjust,
        io_timeout,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn read_kline_from_stream<S>(
    stream: &mut S,
    addr: &str,
    market: Market,
    symbol: &str,
    instrument_key: String,
    name: &str,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    adjust: Adjust,
    wire_adjust: Adjust,
    io_timeout: Duration,
) -> Result<DailyKLinePage, TdxStdError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (base_period, tdx_period, agg_factor) = period.resolve_tdx_plan();
    let effective_limit = limit.min(MAX_DEEP_BARS);
    let needed_raw_matching = effective_limit
        .saturating_mul(agg_factor)
        .min(MAX_DEEP_BARS);
    let price_decimals =
        if crate::instrument::on_exchange_fund_market(symbol) == Some(market.suffix()) {
            3
        } else {
            2
        };

    let mut by_dt: BTreeMap<NaiveDateTime, RawStdBar> = BTreeMap::new();
    let mut start: u16 = 0;
    let mut saw_any = false;
    let mut server_exhausted = false;

    loop {
        let req = encode_security_bars_request_for_period(
            next_seq_id(),
            market,
            symbol,
            tdx_period,
            start,
            STD_PAGE_SIZE,
            wire_adjust,
        )?;
        let payload = timeout(io_timeout, exchange_frame(stream, &req, KMSG_SECURITYBARS))
            .await
            .map_err(|_| TdxStdError::Timeout)??;
        let chunk = parse_security_bars_payload_for_period(&payload, tdx_period)?;
        let chunk_len = chunk.len();
        if chunk_len == 0 {
            server_exhausted = true;
            break;
        }
        saw_any = true;

        let mut added = 0usize;
        for bar in chunk {
            if let Entry::Vacant(slot) = by_dt.entry(bar.datetime) {
                slot.insert(bar);
                added += 1;
            }
        }
        if added == 0 {
            return Err(TdxStdError::DuplicatePage { start });
        }
        if chunk_len < usize::from(STD_PAGE_SIZE) {
            server_exhausted = true;
            break;
        }

        let Some(next_start) = start.checked_add(chunk_len as u16) else {
            break;
        };
        start = next_start;

        let matching = match before {
            Some(cutoff) => by_dt
                .keys()
                .filter(|&&dt| cutoff.matches_datetime(dt))
                .count(),
            None => by_dt.len(),
        };
        if matching > needed_raw_matching || by_dt.len() >= MAX_DEEP_BARS {
            break;
        }
    }

    if !saw_any {
        return Err(TdxStdError::NoData);
    }

    let all_sorted: Vec<RawStdBar> = by_dt.into_values().collect();
    let mut converted: Vec<(NaiveDateTime, DailyBar)> = Vec::with_capacity(all_sorted.len());
    for (idx, raw) in all_sorted.iter().enumerate() {
        let prev_close = if idx > 0 {
            Some(all_sorted[idx - 1].close)
        } else {
            raw.pre_close
        };
        let (change_value, change_percent, amplitude) =
            match prev_close.filter(|price| *price > 0.0) {
                Some(prev) => (
                    Some(round_ties_even(raw.close - prev, price_decimals)),
                    Some(round_ties_even((raw.close - prev) / prev * 100.0, 2)),
                    Some(round_ties_even((raw.high - raw.low) / prev * 100.0, 2)),
                ),
                None => (None, None, None),
            };
        converted.push((
            raw.datetime,
            DailyBar {
                trading_date: format_bar_time(raw.datetime, base_period),
                open: round_ties_even(raw.open, price_decimals),
                high: round_ties_even(raw.high, price_decimals),
                low: round_ties_even(raw.low, price_decimals),
                close: round_ties_even(raw.close, price_decimals),
                volume: normalize_zero(raw.volume.round_ties_even()),
                amount: round_ties_even(raw.amount, 2),
                turnover_rate: None,
                change_value,
                change_percent,
                amplitude,
                volume_ratio: None,
            },
        ));
    }

    let KlineWindow {
        bars,
        oldest: oldest_dt,
        latest: latest_dt,
        next_cursor,
    } = paginate_bars(
        converted,
        period,
        agg_factor,
        price_decimals,
        effective_limit,
        before,
        server_exhausted,
    );
    let has_more = next_cursor.is_some();

    let volume_unit = match period {
        KlinePeriod::Week
        | KlinePeriod::Month
        | KlinePeriod::Quarter
        | KlinePeriod::HalfYear
        | KlinePeriod::Year => "手",
        _ => "股",
    };

    Ok(DailyKLinePage {
        code: format!("{}.{}", symbol.trim(), market.suffix()),
        instrument_key,
        name: name.to_string(),
        source: SOURCE_ID.to_string(),
        source_label: SOURCE_LABEL.to_string(),
        host: Some(addr.to_string()),
        period: period.code().to_string(),
        bar_time_format: period.bar_time_format().to_string(),
        volume_unit: volume_unit.to_string(),
        price_decimals,
        timezone: "Asia/Shanghai".to_string(),
        synthetic: false,
        requested_adjust: adjust,
        actual_adjust: wire_adjust,
        latest_trading_date: latest_dt.map(|dt| format_bar_time(dt, period)),
        oldest_trading_date: oldest_dt.map(|dt| format_bar_time(dt, period)),
        next_before_date: next_cursor.clone(),
        next_before_cursor: next_cursor,
        has_more,
        bars,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawStdMinutePoint {
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub volume: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawStdTick {
    pub time: String,
    pub price: f64,
    pub volume: u64,
    pub trade_num: u32,
    /// `0 = BUY`, `1 = SELL`, `2 = NEUTRAL`.
    pub side: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StdHistoryTxPage {
    pub pre_close: Option<f64>,
    pub ticks: Vec<RawStdTick>,
}

/// Price scale divisor for TDX standard minute/tick protocols (`gotdx/proto/proto.go:baseUnit`):
/// on-exchange ETFs/LOFs use 3 decimal places (`1000.0`), ordinary stocks and indices use 2 (`100.0`).
pub fn base_unit(code: &str) -> f64 {
    if crate::instrument::is_on_exchange_fund_code(code.trim()) {
        1000.0
    } else {
        100.0
    }
}

/// Generates the canonical 240-slot A-share continuous trading timeline:
/// `09:30..=11:29` (120 min) + `13:00..=14:59` (120 min), matching legacy `go-stock`.
pub fn build_a_share_minute_time_slots() -> Vec<String> {
    let mut slots = Vec::with_capacity(240);
    for m in (9 * 60 + 30)..(11 * 60 + 30) {
        slots.push(format!("{:02}:{:02}", m / 60, m % 60));
    }
    for m in (13 * 60)..(15 * 60) {
        slots.push(format!("{:02}:{:02}", m / 60, m % 60));
    }
    slots
}

fn validate_std_symbol(symbol: &str) -> Result<&str, TdxStdError> {
    let trimmed = symbol.trim();
    if trimmed.len() != 6 || !trimmed.is_ascii() {
        return Err(TdxStdError::InvalidParameter(format!(
            "标的代码「{symbol}」须为 6 位 ASCII 字符。"
        )));
    }
    Ok(trimmed)
}

fn pack_ymd_u32(date: NaiveDate) -> Result<u32, TdxStdError> {
    let ymd_str = date.format("%Y%m%d").to_string();
    ymd_str
        .parse::<u32>()
        .map_err(|_| TdxStdError::InvalidParameter(format!("无效日期「{date}」。")))
}

fn normalize_tick_side(raw: i64) -> u8 {
    match raw {
        0 => 0,
        1 => 1,
        _ => 2,
    }
}

/// Encodes `KMSG_MINUTETIMEDATA` (`0x0537`, 24B) for today's A-share/BJ/ETF/index timeshare.
pub fn encode_minute_time_request(
    seq_id: u32,
    market: Market,
    symbol: &str,
) -> Result<[u8; 24], TdxStdError> {
    let trimmed = validate_std_symbol(symbol)?;
    let mut frame = [0u8; 24];
    frame[0] = 0x0c;
    frame[1..5].copy_from_slice(&seq_id.to_le_bytes());
    frame[5] = 0x00;
    frame[6..8].copy_from_slice(&0x000eu16.to_le_bytes());
    frame[8..10].copy_from_slice(&0x000eu16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_MINUTETIMEDATA.to_le_bytes());
    frame[12..14].copy_from_slice(&market.code_u16().to_le_bytes());
    frame[14..20].copy_from_slice(trimmed.as_bytes());
    frame[20..22].copy_from_slice(&0u16.to_le_bytes());
    frame[22..24].copy_from_slice(&0xba00u16.to_le_bytes());
    Ok(frame)
}

/// Encodes `KMSG_HISTORYMINUTETIMEDATE` (`0x0feb`, 23B) with negated `date: i32` and 1-byte `market: u8`.
pub fn encode_history_minute_time_request(
    seq_id: u32,
    date: NaiveDate,
    market: Market,
    symbol: &str,
) -> Result<[u8; 23], TdxStdError> {
    let trimmed = validate_std_symbol(symbol)?;
    let ymd = i32::try_from(pack_ymd_u32(date)?)
        .map_err(|_| TdxStdError::InvalidParameter(format!("无效日期「{date}」。")))?;
    let neg_date = -ymd;
    let mut frame = [0u8; 23];
    frame[0] = 0x0c;
    frame[1..5].copy_from_slice(&seq_id.to_le_bytes());
    frame[5] = 0x00;
    frame[6..8].copy_from_slice(&0x000du16.to_le_bytes());
    frame[8..10].copy_from_slice(&0x000du16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_HISTORYMINUTETIMEDATE.to_le_bytes());
    frame[12..16].copy_from_slice(&neg_date.to_le_bytes());
    frame[16] = market.code_u16() as u8;
    frame[17..23].copy_from_slice(trimmed.as_bytes());
    Ok(frame)
}

/// Encodes `KMSG_TRANSACTIONDATA` (`0x0fc5`, 24B) for today's A-share/BJ/ETF tick-by-tick data.
pub fn encode_transaction_data_request(
    seq_id: u32,
    market: Market,
    symbol: &str,
    start: u16,
    count: u16,
) -> Result<[u8; 24], TdxStdError> {
    let trimmed = validate_std_symbol(symbol)?;
    let mut frame = [0u8; 24];
    frame[0] = 0x0c;
    frame[1..5].copy_from_slice(&seq_id.to_le_bytes());
    frame[5] = 0x00;
    frame[6..8].copy_from_slice(&0x000eu16.to_le_bytes());
    frame[8..10].copy_from_slice(&0x000eu16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_TRANSACTIONDATA.to_le_bytes());
    frame[12..14].copy_from_slice(&market.code_u16().to_le_bytes());
    frame[14..20].copy_from_slice(trimmed.as_bytes());
    frame[20..22].copy_from_slice(&start.to_le_bytes());
    frame[22..24].copy_from_slice(&count.to_le_bytes());
    Ok(frame)
}

/// Encodes `KMSG_TRANSACTIONDATA_TRANS` (`0x0fc6`, 28B) for historical A-share/BJ/ETF ticks with direction.
pub fn encode_history_transaction_trans_request(
    seq_id: u32,
    date: NaiveDate,
    market: Market,
    symbol: &str,
    start: u16,
    count: u16,
) -> Result<[u8; 28], TdxStdError> {
    let trimmed = validate_std_symbol(symbol)?;
    let ymd = pack_ymd_u32(date)?;
    let mut frame = [0u8; 28];
    frame[0] = 0x0c;
    frame[1..5].copy_from_slice(&seq_id.to_le_bytes());
    frame[5] = 0x00;
    frame[6..8].copy_from_slice(&0x0012u16.to_le_bytes());
    frame[8..10].copy_from_slice(&0x0012u16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_TRANSACTIONDATA_TRANS.to_le_bytes());
    frame[12..16].copy_from_slice(&ymd.to_le_bytes());
    frame[16..18].copy_from_slice(&market.code_u16().to_le_bytes());
    frame[18..24].copy_from_slice(trimmed.as_bytes());
    frame[24..26].copy_from_slice(&start.to_le_bytes());
    frame[26..28].copy_from_slice(&count.to_le_bytes());
    Ok(frame)
}

fn parse_minute_varint_body(
    data: &[u8],
    start_pos: usize,
    count: u16,
    symbol: &str,
) -> Result<Vec<RawStdMinutePoint>, TdxStdError> {
    let unit = base_unit(symbol);
    let slots = build_a_share_minute_time_slots();
    let mut pos = start_pos;
    let mut start_price: i64 = 0;
    let mut start_avg: i64 = 0;
    let mut last_valid_price = 0.0f64;
    let mut points = Vec::with_capacity(usize::from(count));

    for idx in 0..usize::from(count) {
        let mut price_raw = decode_var_price(data, &mut pos)?;
        let mut avg_raw = decode_var_price(data, &mut pos)?;
        let vol_raw = decode_var_price(data, &mut pos)?;

        if start_price != 0 {
            price_raw += start_price;
        }
        if start_avg != 0 {
            avg_raw += start_avg;
        }
        if start_price == 0 {
            start_price = price_raw;
        }
        if start_avg == 0 {
            start_avg = avg_raw;
        }

        let mut price = price_raw as f64 / unit;
        let avg = avg_raw as f64 / (unit * 100.0);
        if price > 0.0 {
            last_valid_price = price;
        } else if last_valid_price > 0.0 {
            price = last_valid_price;
        }

        let time = slots
            .get(idx)
            .cloned()
            .unwrap_or_else(|| "15:00".to_string());

        points.push(RawStdMinutePoint {
            time,
            price,
            avg: if avg > 0.0 { avg } else { price },
            volume: vol_raw.max(0) as u64,
        });
    }

    Ok(points)
}

pub fn parse_minute_time_payload(
    data: &[u8],
    symbol: &str,
) -> Result<Vec<RawStdMinutePoint>, TdxStdError> {
    if data.len() < 4 {
        return Err(TdxStdError::Truncated(format!(
            "minute payload len {} < 4",
            data.len()
        )));
    }
    let count = u16::from_le_bytes([data[0], data[1]]);
    parse_minute_varint_body(data, 4, count, symbol)
}

pub fn decode_raw_minute_time_frame(
    frame: &[u8],
    symbol: &str,
) -> Result<Vec<RawStdMinutePoint>, TdxStdError> {
    let header = decode_response_header(frame, KMSG_MINUTETIMEDATA)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(TdxStdError::Truncated("minute frame truncated".into()));
    }
    let payload = decompress_body(header, &frame[RESPONSE_HEADER_BYTES..expected_len])?;
    parse_minute_time_payload(&payload, symbol)
}

pub fn parse_history_minute_time_payload(
    data: &[u8],
    symbol: &str,
) -> Result<Vec<RawStdMinutePoint>, TdxStdError> {
    if data.len() < 10 {
        return Err(TdxStdError::Truncated(format!(
            "history minute payload len {} < 10",
            data.len()
        )));
    }
    let count = u16::from_le_bytes([data[0], data[1]]);
    parse_minute_varint_body(data, 10, count, symbol)
}

pub fn decode_raw_history_minute_time_frame(
    frame: &[u8],
    symbol: &str,
) -> Result<Vec<RawStdMinutePoint>, TdxStdError> {
    let header = decode_response_header(frame, KMSG_HISTORYMINUTETIMEDATE)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(TdxStdError::Truncated(
            "history minute frame truncated".into(),
        ));
    }
    let payload = decompress_body(header, &frame[RESPONSE_HEADER_BYTES..expected_len])?;
    parse_history_minute_time_payload(&payload, symbol)
}

fn read_u16_le(data: &[u8], pos: &mut usize) -> Result<u16, TdxStdError> {
    let slice = data
        .get(*pos..*pos + 2)
        .ok_or_else(|| TdxStdError::Truncated(format!("u16 pos={} len={}", *pos, data.len())))?;
    *pos += 2;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

pub fn parse_transaction_data_payload(
    data: &[u8],
    symbol: &str,
) -> Result<Vec<RawStdTick>, TdxStdError> {
    if data.len() < 2 {
        return Err(TdxStdError::Truncated(format!(
            "transaction payload len {} < 2",
            data.len()
        )));
    }
    let count = u16::from_le_bytes([data[0], data[1]]);
    let unit = base_unit(symbol);
    let mut pos = 2usize;
    let mut last_price: i64 = 0;
    let mut ticks = Vec::with_capacity(usize::from(count));

    for _ in 0..count {
        let minutes = read_u16_le(data, &mut pos)?;
        let price_diff = decode_var_price(data, &mut pos)?;
        let vol = decode_var_price(data, &mut pos)?;
        let num = decode_var_price(data, &mut pos)?;
        let buy_or_sell = decode_var_price(data, &mut pos)?;
        let _unknown = decode_var_price(data, &mut pos)?;

        last_price += price_diff;
        let hour = (minutes / 60) % 24;
        let minute = minutes % 60;
        ticks.push(RawStdTick {
            time: format!("{hour:02}:{minute:02}"),
            price: last_price as f64 / unit,
            volume: vol.max(0) as u64,
            trade_num: num.max(0) as u32,
            side: normalize_tick_side(buy_or_sell),
        });
    }

    Ok(ticks)
}

pub fn decode_raw_transaction_data_frame(
    frame: &[u8],
    symbol: &str,
) -> Result<Vec<RawStdTick>, TdxStdError> {
    let header = decode_response_header(frame, KMSG_TRANSACTIONDATA)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(TdxStdError::Truncated("transaction frame truncated".into()));
    }
    let payload = decompress_body(header, &frame[RESPONSE_HEADER_BYTES..expected_len])?;
    parse_transaction_data_payload(&payload, symbol)
}

pub fn parse_history_transaction_trans_payload(
    data: &[u8],
    symbol: &str,
) -> Result<StdHistoryTxPage, TdxStdError> {
    if data.len() < 6 {
        return Err(TdxStdError::Truncated(format!(
            "history transaction payload len {} < 6",
            data.len()
        )));
    }
    let count = u16::from_le_bytes([data[0], data[1]]);
    let mut pos = 2usize;
    let pre_close_raw = read_f32_le(data, &mut pos)?;
    let pre_close = (pre_close_raw > 0.0).then_some(pre_close_raw);
    let unit = base_unit(symbol);
    let mut last_price: i64 = 0;
    let mut ticks = Vec::with_capacity(usize::from(count));

    for _ in 0..count {
        let minutes = read_u16_le(data, &mut pos)?;
        let price_diff = decode_var_price(data, &mut pos)?;
        let vol = decode_var_price(data, &mut pos)?;
        let num = decode_var_price(data, &mut pos)?;
        let action_code = read_u16_le(data, &mut pos)?;

        last_price += price_diff;
        let hour = (minutes / 60) % 24;
        let minute = minutes % 60;
        ticks.push(RawStdTick {
            time: format!("{hour:02}:{minute:02}"),
            price: last_price as f64 / unit,
            volume: vol.max(0) as u64,
            trade_num: num.max(0) as u32,
            side: normalize_tick_side(i64::from(action_code)),
        });
    }

    Ok(StdHistoryTxPage { pre_close, ticks })
}

pub fn decode_raw_history_transaction_trans_frame(
    frame: &[u8],
    symbol: &str,
) -> Result<StdHistoryTxPage, TdxStdError> {
    let header = decode_response_header(frame, KMSG_TRANSACTIONDATA_TRANS)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(TdxStdError::Truncated(
            "history transaction frame truncated".into(),
        ));
    }
    let payload = decompress_body(header, &frame[RESPONSE_HEADER_BYTES..expected_len])?;
    parse_history_transaction_trans_payload(&payload, symbol)
}

async fn select_std_candidates(
    config: &TdxStdConfig,
    deadline: Instant,
) -> Result<Vec<String>, TdxStdError> {
    if config.hosts.is_empty() {
        return Err(TdxStdError::Connect("未配置通达信标准主站地址。".into()));
    }
    if config.hosts.len() == 1 {
        return Ok(config.hosts.clone());
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(TdxStdError::Timeout);
    }
    let probe_budget = config
        .probe_timeout
        .min(remaining / 3)
        .max(Duration::from_millis(1));
    let probed = probe_reachable_hosts(&config.hosts, probe_budget).await;
    if probed.is_empty() {
        Ok(config.hosts.iter().take(3).cloned().collect())
    } else {
        Ok(probed.into_iter().take(3).collect())
    }
}

pub(crate) async fn run_std_on_candidates<T, F, Fut>(
    config: &TdxStdConfig,
    mut op: F,
) -> Result<(T, String), TdxStdError>
where
    F: FnMut(TcpStream, Duration) -> Fut,
    Fut: Future<Output = Result<T, TdxStdError>>,
{
    let deadline = Instant::now() + config.request_timeout;
    let candidates = select_std_candidates(config, deadline).await?;
    let total = candidates.len();
    let mut last_error: Option<TdxStdError> = None;

    for (idx, addr) in candidates.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_error.unwrap_or(TdxStdError::Timeout));
        }
        let remaining_hosts = (total - idx) as u32;
        let host_budget = (remaining / remaining_hosts)
            .min(config.io_timeout)
            .max(Duration::from_millis(1));

        let connect_res = timeout(host_budget, TcpStream::connect(addr)).await;
        let stream = match connect_res {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                stream
            }
            Ok(Err(e)) => {
                last_error = Some(TdxStdError::Connect(format!("{addr}: {e}")));
                continue;
            }
            Err(_) => {
                last_error = Some(TdxStdError::Timeout);
                continue;
            }
        };

        match timeout(host_budget, op(stream, host_budget)).await {
            Ok(Ok(value)) => return Ok((value, addr.clone())),
            Ok(Err(err)) => last_error = Some(err),
            Err(_) => last_error = Some(TdxStdError::Timeout),
        }
    }

    Err(last_error.unwrap_or_else(|| TdxStdError::Connect("无可用的通达信标准主站。".into())))
}

pub(crate) async fn fetch_auction(
    market: Market,
    symbol: &str,
    config: &TdxStdConfig,
) -> Result<(Vec<crate::auction::AuctionRow>, String), TdxStdError> {
    const METHOD: u16 = 0x056a;
    let symbol = validate_std_symbol(symbol)?;
    let mut request = [0u8; 40];
    request[0] = 0x0c;
    request[1..5].copy_from_slice(&next_seq_id().to_le_bytes());
    request[6..8].copy_from_slice(&30u16.to_le_bytes());
    request[8..10].copy_from_slice(&30u16.to_le_bytes());
    request[10..12].copy_from_slice(&METHOD.to_le_bytes());
    request[12..14].copy_from_slice(&market.code_u16().to_le_bytes());
    request[14..20].copy_from_slice(symbol.as_bytes());
    request[24..28].copy_from_slice(&3u32.to_le_bytes());
    request[36..40].copy_from_slice(&500u32.to_le_bytes());
    run_std_on_candidates(config, |mut stream, _| async move {
        handshake_hello1(&mut stream).await?;
        let payload = exchange_frame(&mut stream, &request, METHOD).await?;
        let count = read_u16_le(&payload, &mut 0)?;
        crate::auction::parse_rows(&payload, 2, usize::from(count), false)
            .map_err(TdxStdError::Truncated)
    })
    .await
}

pub async fn fetch_minute_time_data(
    market: Market,
    symbol: &str,
    config: &TdxStdConfig,
) -> Result<(Vec<RawStdMinutePoint>, String), TdxStdError> {
    let sym = validate_std_symbol(symbol)?.to_string();
    run_std_on_candidates(config, |mut stream, budget| {
        let sym = sym.clone();
        async move {
            timeout(budget, handshake_hello1(&mut stream))
                .await
                .map_err(|_| TdxStdError::Timeout)??;
            let req = encode_minute_time_request(next_seq_id(), market, &sym)?;
            let payload = timeout(
                budget,
                exchange_frame(&mut stream, &req, KMSG_MINUTETIMEDATA),
            )
            .await
            .map_err(|_| TdxStdError::Timeout)??;
            let points = parse_minute_time_payload(&payload, &sym)?;
            if points.is_empty() {
                return Err(TdxStdError::NoData);
            }
            Ok(points)
        }
    })
    .await
}

pub async fn fetch_history_minute_time_data(
    market: Market,
    symbol: &str,
    date: NaiveDate,
    config: &TdxStdConfig,
) -> Result<(Vec<RawStdMinutePoint>, String), TdxStdError> {
    let sym = validate_std_symbol(symbol)?.to_string();
    run_std_on_candidates(config, |mut stream, budget| {
        let sym = sym.clone();
        async move {
            timeout(budget, handshake_hello1(&mut stream))
                .await
                .map_err(|_| TdxStdError::Timeout)??;
            let req = encode_history_minute_time_request(next_seq_id(), date, market, &sym)?;
            let payload = timeout(
                budget,
                exchange_frame(&mut stream, &req, KMSG_HISTORYMINUTETIMEDATE),
            )
            .await
            .map_err(|_| TdxStdError::Timeout)??;
            let points = parse_history_minute_time_payload(&payload, &sym)?;
            if points.is_empty() {
                return Err(TdxStdError::NoData);
            }
            Ok(points)
        }
    })
    .await
}

/// Fetches full-day tick-by-tick transactions via `0x0fc5` (600/page), assembling pages in
/// strictly ascending chronological order (`oldest -> newest`) up to `MAX_FULL_TICKS`.
pub async fn fetch_full_transactions_from_stream<S>(
    stream: &mut S,
    market: Market,
    symbol: &str,
    io_timeout: Duration,
) -> Result<Vec<RawStdTick>, TdxStdError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let sym = validate_std_symbol(symbol)?;
    timeout(io_timeout, handshake_hello1(stream))
        .await
        .map_err(|_| TdxStdError::Timeout)??;

    let mut pages: Vec<Vec<RawStdTick>> = Vec::new();
    let mut total = 0usize;
    let mut start: u16 = 0;

    loop {
        let req =
            encode_transaction_data_request(next_seq_id(), market, sym, start, STD_TX_PAGE_SIZE)?;
        let payload = timeout(
            io_timeout,
            exchange_frame(stream, &req, KMSG_TRANSACTIONDATA),
        )
        .await
        .map_err(|_| TdxStdError::Timeout)??;
        let page = parse_transaction_data_payload(&payload, sym)?;
        let count = page.len();
        if count == 0 {
            break;
        }
        total += count;
        pages.push(page);
        if count < usize::from(STD_TX_PAGE_SIZE) || total >= MAX_FULL_TICKS {
            break;
        }
        let Some(next_start) = start.checked_add(STD_TX_PAGE_SIZE) else {
            break;
        };
        start = next_start;
    }

    let mut ascending = Vec::with_capacity(total.min(MAX_FULL_TICKS));
    for page in pages.into_iter().rev() {
        ascending.extend(page);
    }
    if ascending.len() > MAX_FULL_TICKS {
        let drop_front = ascending.len() - MAX_FULL_TICKS;
        ascending.drain(0..drop_front);
    }
    Ok(ascending)
}

pub async fn fetch_full_transactions(
    market: Market,
    symbol: &str,
    config: &TdxStdConfig,
) -> Result<(Vec<RawStdTick>, String), TdxStdError> {
    let sym = validate_std_symbol(symbol)?.to_string();
    let mut tx_config = config.clone();
    tx_config.request_timeout = tx_config.request_timeout.max(Duration::from_secs(18));
    tx_config.io_timeout = tx_config.io_timeout.max(Duration::from_secs(12));
    run_std_on_candidates(&tx_config, |mut stream, budget| {
        let sym = sym.clone();
        async move { fetch_full_transactions_from_stream(&mut stream, market, &sym, budget).await }
    })
    .await
}

/// Fetches full-day historical tick-by-tick transactions with direction via `0x0fc6` (600/page),
/// assembling pages in strictly ascending chronological order (`oldest -> newest`).
pub async fn fetch_history_full_transactions_from_stream<S>(
    stream: &mut S,
    market: Market,
    symbol: &str,
    date: NaiveDate,
    io_timeout: Duration,
) -> Result<StdHistoryTxPage, TdxStdError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let sym = validate_std_symbol(symbol)?;
    timeout(io_timeout, handshake_hello1(stream))
        .await
        .map_err(|_| TdxStdError::Timeout)??;

    let mut pages: Vec<Vec<RawStdTick>> = Vec::new();
    let mut pre_close: Option<f64> = None;
    let mut total = 0usize;
    let mut start: u16 = 0;

    loop {
        let req = encode_history_transaction_trans_request(
            next_seq_id(),
            date,
            market,
            sym,
            start,
            STD_TX_PAGE_SIZE,
        )?;
        let payload = timeout(
            io_timeout,
            exchange_frame(stream, &req, KMSG_TRANSACTIONDATA_TRANS),
        )
        .await
        .map_err(|_| TdxStdError::Timeout)??;
        let page = parse_history_transaction_trans_payload(&payload, sym)?;
        if pre_close.is_none() {
            pre_close = page.pre_close;
        }
        let count = page.ticks.len();
        if count == 0 {
            break;
        }
        total += count;
        pages.push(page.ticks);
        if count < usize::from(STD_TX_PAGE_SIZE) || total >= MAX_FULL_TICKS {
            break;
        }
        let Some(next_start) = start.checked_add(STD_TX_PAGE_SIZE) else {
            break;
        };
        start = next_start;
    }

    let mut ascending = Vec::with_capacity(total.min(MAX_FULL_TICKS));
    for page in pages.into_iter().rev() {
        ascending.extend(page);
    }
    if ascending.len() > MAX_FULL_TICKS {
        let drop_front = ascending.len() - MAX_FULL_TICKS;
        ascending.drain(0..drop_front);
    }
    Ok(StdHistoryTxPage {
        pre_close,
        ticks: ascending,
    })
}

pub async fn fetch_history_full_transactions_with_trans(
    market: Market,
    symbol: &str,
    date: NaiveDate,
    config: &TdxStdConfig,
) -> Result<(StdHistoryTxPage, String), TdxStdError> {
    let sym = validate_std_symbol(symbol)?.to_string();
    let mut tx_config = config.clone();
    tx_config.request_timeout = tx_config.request_timeout.max(Duration::from_secs(18));
    tx_config.io_timeout = tx_config.io_timeout.max(Duration::from_secs(12));
    run_std_on_candidates(&tx_config, |mut stream, budget| {
        let sym = sym.clone();
        async move {
            fetch_history_full_transactions_from_stream(&mut stream, market, &sym, date, budget)
                .await
        }
    })
    .await
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

    use flate2::{Compression, write::ZlibEncoder};

    use super::*;

    pub(super) fn encode_var_price(mut value: i64) -> Vec<u8> {
        let negative = value < 0;
        if negative {
            value = -value;
        }
        let mut out = Vec::new();
        let mut first = (value & 0x3f) as u8;
        if negative {
            first |= 0x40;
        }
        value >>= 6;
        if value > 0 {
            first |= 0x80;
        }
        out.push(first);
        while value > 0 {
            let mut next = (value & 0x7f) as u8;
            value >>= 7;
            if value > 0 {
                next |= 0x80;
            }
            out.push(next);
        }
        out
    }

    pub(crate) fn build_frame(method: u16, payload: &[u8], compress: bool) -> Vec<u8> {
        let (body, unzip_size) = if compress {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(payload).unwrap();
            (encoder.finish().unwrap(), payload.len() as u16)
        } else {
            (payload.to_vec(), payload.len() as u16)
        };
        let mut frame = vec![0u8; 16 + body.len()];
        frame[10..12].copy_from_slice(&method.to_le_bytes());
        frame[12..14].copy_from_slice(&(body.len() as u16).to_le_bytes());
        frame[14..16].copy_from_slice(&unzip_size.to_le_bytes());
        frame[16..].copy_from_slice(&body);
        frame
    }

    fn build_bars_payload(rows: &[(u32, i64, i64, i64, i64, f32, f32)]) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&(rows.len() as u16).to_le_bytes());
        for &(ymd, open, close, high, low, vol, amount) in rows {
            payload.extend_from_slice(&ymd.to_le_bytes());
            payload.extend_from_slice(&encode_var_price(open));
            payload.extend_from_slice(&encode_var_price(close));
            payload.extend_from_slice(&encode_var_price(high));
            payload.extend_from_slice(&encode_var_price(low));
            payload.extend_from_slice(&vol.to_le_bytes());
            payload.extend_from_slice(&amount.to_le_bytes());
        }
        payload
    }

    #[test]
    fn encodes_requests_and_decodes_varint_prices_daily_and_minute_bars() {
        let hello = encode_hello1_request(1);
        assert_eq!(hello[0], 0x0c);
        assert_eq!(u16::from_le_bytes([hello[6], hello[7]]), 3);
        assert_eq!(u16::from_le_bytes([hello[10], hello[11]]), KMSG_CMD1);
        assert_eq!(hello[12], 0x01);

        let req =
            encode_security_bars_request(2, Market::Sz, "002241", 0, 799, Adjust::Qfq).unwrap();
        assert_eq!(u16::from_le_bytes([req[6], req[7]]), 0x1c);
        assert_eq!(u16::from_le_bytes([req[10], req[11]]), KMSG_SECURITYBARS);
        assert_eq!(u16::from_le_bytes([req[20], req[21]]), 4);

        let req_5m = encode_security_bars_request_for_period(
            3,
            Market::Sz,
            "002241",
            0,
            0,
            100,
            Adjust::None,
        )
        .unwrap();
        assert_eq!(u16::from_le_bytes([req_5m[20], req_5m[21]]), 0);

        for sample in [0, 1, -1, 63, -63, 64, -64, 21_610, -21_610, 1_548_600] {
            let encoded = encode_var_price(sample);
            let mut pos = 0;
            assert_eq!(decode_var_price(&encoded, &mut pos).unwrap(), sample);
            assert_eq!(pos, encoded.len());
        }

        // Minute packed date decode (2026-11-27 14:55 and 15:00)
        let zip: u32 = ((2026 - 2004) << 11) | (11 * 100 + 27);
        let t1 = ((14 * 60 + 55) << 16) | zip;
        let t2 = ((15 * 60) << 16) | zip;
        let payload = build_bars_payload(&[
            (t1, 23000, 23100, 23150, 22980, 12000.0, 27720000.0),
            (t2, 23100, 23180, 23200, 23050, 29665.0, 68763470.0),
        ]);
        let bars = parse_security_bars_payload_for_period(&payload, 0).unwrap();
        assert_eq!(bars.len(), 1);
        assert_eq!(
            format_bar_time(bars[0].datetime, KlinePeriod::Min5),
            "2026-11-27 15:00"
        );
        assert_eq!(bars[0].close, 23.18);
    }

    #[tokio::test]
    async fn performs_hello1_handshake_and_paginates_over_duplex_stream() {
        let (client_stream, mut server) = tokio::io::duplex(16_384);
        tokio::spawn(async move {
            let mut hello_req = [0u8; 13];
            server.read_exact(&mut hello_req).await.unwrap();
            let hello_payload = vec![0x20u8; 200];
            server
                .write_all(&build_frame(KMSG_CMD1, &hello_payload, false))
                .await
                .unwrap();

            let mut bar_req = [0u8; 38];
            while server.read_exact(&mut bar_req).await.is_ok() {
                let payload = build_bars_payload(&[
                    (
                        20261124,
                        22130,
                        22820,
                        23420,
                        21980,
                        119557900.0,
                        2728910000.0,
                    ),
                    (
                        20261125,
                        22600,
                        21820,
                        23140,
                        21810,
                        74959600.0,
                        1678912000.0,
                    ),
                    (
                        20261126,
                        22020,
                        21610,
                        22150,
                        21380,
                        55013560.0,
                        1194571392.0,
                    ),
                ]);
                let frame = build_frame(KMSG_SECURITYBARS, &payload, true);
                if server.write_all(&frame).await.is_err() {
                    break;
                }
            }
        });

        let mut opt_stream = Some(client_stream);
        let page = fetch_daily_from_candidates_with(
            &["mock-tdx-std:7709".to_string()],
            Market::Sz,
            "002241",
            "歌尔股份",
            10,
            None,
            Adjust::Qfq,
            Instant::now() + Duration::from_secs(3),
            Duration::from_secs(2),
            move |_| {
                let s = opt_stream.take().unwrap();
                async move { Ok(s) }
            },
        )
        .await
        .unwrap();

        assert_eq!(page.source, "tdx");
        assert_eq!(page.source_label, "通达信标准");
        assert_eq!(page.instrument_key, "SZ:stock:002241");
        assert_eq!(page.volume_unit, "股");
        assert_eq!(page.bars.len(), 2);
        assert!(!page.has_more);
        assert_eq!(page.bars[0].trading_date, "2026-11-25");
        assert_eq!(page.bars[0].change_value, Some(-1.00));
        assert_eq!(page.bars[1].trading_date, "2026-11-26");
        assert_eq!(page.bars[1].close, 21.61);
        assert_eq!(page.bars[1].change_value, Some(-0.21));
        assert_eq!(page.bars[1].change_percent, Some(-0.96));
    }

    #[test]
    fn replays_captured_minute_history_minute_and_tick_fixtures() {
        const MINUTE_SZ002241: &[u8] =
            include_bytes!("../tests/fixtures/std-sz002241-minute.frame.bin");
        const MINUTE_SH510300: &[u8] =
            include_bytes!("../tests/fixtures/std-sh510300-minute.frame.bin");
        const MINUTE_SH000001: &[u8] =
            include_bytes!("../tests/fixtures/std-sh000001-minute.frame.bin");
        const HIST_MINUTE_SZ002241: &[u8] =
            include_bytes!("../tests/fixtures/std-sz002241-hist-minute.frame.bin");
        const TX_START0: &[u8] =
            include_bytes!("../tests/fixtures/std-sz002241-tx-start0.frame.bin");
        const TX_START600: &[u8] =
            include_bytes!("../tests/fixtures/std-sz002241-tx-start600.frame.bin");
        const HIST_TX_START0: &[u8] =
            include_bytes!("../tests/fixtures/std-sz002241-hist-tx-trans-start0.frame.bin");
        const HIST_TX_START600: &[u8] =
            include_bytes!("../tests/fixtures/std-sz002241-hist-tx-trans-start600.frame.bin");

        let slots = build_a_share_minute_time_slots();
        assert_eq!(slots.len(), 240);
        assert_eq!(slots[0], "09:30");
        assert_eq!(slots[119], "11:29");
        assert_eq!(slots[120], "13:00");
        assert_eq!(slots[239], "14:59");

        // Verify request frame encodings
        let req_min = encode_minute_time_request(1, Market::Sz, "002241").unwrap();
        assert_eq!(u16::from_le_bytes([req_min[10], req_min[11]]), 0x0537);
        assert_eq!(u16::from_le_bytes([req_min[22], req_min[23]]), 0xba00);

        let d = NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();
        let req_hmin = encode_history_minute_time_request(2, d, Market::Sz, "002241").unwrap();
        assert_eq!(u16::from_le_bytes([req_hmin[10], req_hmin[11]]), 0x0feb);
        assert_eq!(
            i32::from_le_bytes([req_hmin[12], req_hmin[13], req_hmin[14], req_hmin[15]]),
            -20_261_126
        );
        assert_eq!(req_hmin[16], 0);

        let req_htx =
            encode_history_transaction_trans_request(3, d, Market::Sz, "002241", 0, 600).unwrap();
        assert_eq!(u16::from_le_bytes([req_htx[10], req_htx[11]]), 0x0fc6);
        assert_eq!(
            u32::from_le_bytes([req_htx[12], req_htx[13], req_htx[14], req_htx[15]]),
            20_261_126
        );

        // Stock 2-decimal timeshare
        let sz_min = decode_raw_minute_time_frame(MINUTE_SZ002241, "002241").unwrap();
        assert_eq!(sz_min.len(), 240);
        assert_eq!(sz_min[0].time, "09:30");
        assert!((sz_min[0].price - 21.48).abs() < 1e-4);
        assert!((sz_min[0].avg - 21.647).abs() < 1e-3);
        assert_eq!(sz_min[0].volume, 13020);
        assert!((sz_min[239].price - 23.18).abs() < 1e-4);

        // On-exchange ETF 3-decimal timeshare (base_unit = 1000.0)
        let etf_min = decode_raw_minute_time_frame(MINUTE_SH510300, "510300").unwrap();
        assert_eq!(etf_min.len(), 240);
        assert!((etf_min[0].price - 3.969).abs() < 1e-4);
        assert!((etf_min[239].price - 4.162).abs() < 1e-4);

        // Index timeshare
        let idx_min = decode_raw_minute_time_frame(MINUTE_SH000001, "000001").unwrap();
        assert_eq!(idx_min.len(), 240);
        assert!((idx_min[0].price - 3474.22).abs() < 1e-2);
        assert!((idx_min[239].price - 3606.48).abs() < 1e-2);

        // Historical minute timeshare
        let hist_min =
            decode_raw_history_minute_time_frame(HIST_MINUTE_SZ002241, "002241").unwrap();
        assert_eq!(hist_min.len(), 240);
        assert!((hist_min[0].price - 22.01).abs() < 1e-4);
        assert!((hist_min[239].price - 21.61).abs() < 1e-4);

        // Today ticks page 0 (newest) & page 1 (older) -> ascending within each page
        let tx0 = decode_raw_transaction_data_frame(TX_START0, "002241").unwrap();
        let tx600 = decode_raw_transaction_data_frame(TX_START600, "002241").unwrap();
        assert_eq!(tx0.len(), 600);
        assert_eq!(tx600.len(), 600);
        assert_eq!(tx600.first().unwrap().time, "13:59");
        assert_eq!(tx600.last().unwrap().time, "14:29");
        assert_eq!(tx0.first().unwrap().time, "14:29");
        assert_eq!(tx0.last().unwrap().time, "15:30");
        // Action code 5 (after-hours fixed price) normalizes to Neutral (2)
        assert_eq!(tx0.last().unwrap().side, 2);

        // Historical ticks with direction & pre_close
        let htx0 = decode_raw_history_transaction_trans_frame(HIST_TX_START0, "002241").unwrap();
        let htx600 =
            decode_raw_history_transaction_trans_frame(HIST_TX_START600, "002241").unwrap();
        assert!((htx0.pre_close.unwrap() - 21.82).abs() < 1e-3);
        assert_eq!(htx0.ticks.len(), 600);
        assert_eq!(htx600.ticks.len(), 600);
        assert_eq!(htx600.ticks.first().unwrap().time, "13:57");
        assert_eq!(htx0.ticks.last().unwrap().time, "15:22");
    }

    #[tokio::test]
    async fn assembles_multi_page_ticks_in_strict_chronological_ascending_order() {
        const TX_START0: &[u8] =
            include_bytes!("../tests/fixtures/std-sz002241-tx-start0.frame.bin");
        const TX_START600: &[u8] =
            include_bytes!("../tests/fixtures/std-sz002241-tx-start600.frame.bin");

        let (mut client_stream, mut server) = tokio::io::duplex(65_536);
        tokio::spawn(async move {
            let mut hello_req = [0u8; 13];
            server.read_exact(&mut hello_req).await.unwrap();
            let hello_payload = vec![0x20u8; 200];
            server
                .write_all(&build_frame(KMSG_CMD1, &hello_payload, false))
                .await
                .unwrap();

            let mut tx_req = [0u8; 24];
            while server.read_exact(&mut tx_req).await.is_ok() {
                let start = u16::from_le_bytes([tx_req[20], tx_req[21]]);
                let resp = match start {
                    0 => TX_START0.to_vec(),
                    600 => TX_START600.to_vec(),
                    _ => build_frame(KMSG_TRANSACTIONDATA, &0u16.to_le_bytes(), false),
                };
                if server.write_all(&resp).await.is_err() {
                    break;
                }
            }
        });

        let ticks = fetch_full_transactions_from_stream(
            &mut client_stream,
            Market::Sz,
            "002241",
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(ticks.len(), 1200);
        assert_eq!(ticks.first().unwrap().time, "13:59");
        assert_eq!(ticks.last().unwrap().time, "15:30");
        for pair in ticks.windows(2) {
            assert!(
                pair[0].time <= pair[1].time,
                "out of order: {} > {}",
                pair[0].time,
                pair[1].time
            );
        }
    }

    #[tokio::test]
    #[ignore = "makes a read-only TCP request to standard TDX main hosts"]
    async fn live_tdx_std_daily_kline() {
        let cfg = TdxStdConfig::default();
        let recent = fetch_daily_kline(
            Market::Sz,
            "002241",
            "歌尔股份",
            800,
            None,
            Adjust::Qfq,
            &cfg,
        )
        .await
        .unwrap();
        assert_eq!(recent.source, SOURCE_ID);
        assert_eq!(recent.actual_adjust, Adjust::Qfq);
        assert_eq!(recent.bars.len(), 800);
        assert!(recent.has_more);
        let cutoff =
            NaiveDate::parse_from_str(recent.next_before_date.as_deref().unwrap(), "%Y-%m-%d")
                .unwrap();
        let earlier = fetch_daily_kline(
            Market::Sz,
            "002241",
            "歌尔股份",
            400,
            Some(cutoff),
            Adjust::Qfq,
            &cfg,
        )
        .await
        .unwrap();
        assert_eq!(earlier.bars.len(), 400);
        assert!(
            earlier.bars.last().unwrap().trading_date < recent.bars.first().unwrap().trading_date
        );
        let hfq = fetch_daily_kline(
            Market::Sz,
            "002241",
            "歌尔股份",
            10,
            None,
            Adjust::Hfq,
            &cfg,
        )
        .await
        .unwrap();
        assert_eq!(hfq.bars.len(), 10);
        assert!(hfq.bars.last().unwrap().close > recent.bars.last().unwrap().close);
        println!(
            "tdx_std host={:?} recent={}..{} ({}) earlier={}..{} ({}) latest_qfq={:.2} latest_hfq={:.2} vol={:.0}",
            recent.host,
            recent.oldest_trading_date.as_deref().unwrap_or(""),
            recent.latest_trading_date.as_deref().unwrap_or(""),
            recent.bars.len(),
            earlier.oldest_trading_date.as_deref().unwrap_or(""),
            earlier.latest_trading_date.as_deref().unwrap_or(""),
            earlier.bars.len(),
            recent.bars.last().unwrap().close,
            hfq.bars.last().unwrap().close,
            recent.bars.last().unwrap().volume,
        );
    }
}
