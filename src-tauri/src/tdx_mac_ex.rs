use std::{
    collections::{BTreeMap, btree_map::Entry},
    future::Future,
    io::Read,
    time::{Duration, Instant},
};

use chrono::{NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use encoding_rs::GB18030;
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
        KlineCutoff, KlinePeriod, KlineWindow, MAX_DEEP_BARS, decode_tdx_date_num,
        detect_price_decimals, format_bar_time, paginate_bars,
    },
    tdx_mac::{
        Adjust, DailyBar, DailyKLinePage, normalize_zero, probe_reachable_hosts, round_ties_even,
    },
};

pub const SOURCE_ID: &str = "tdx-mac-ex";
pub const SOURCE_LABEL: &str = "通达信扩展行情";

pub(crate) fn bar_timezone(instrument: &Instrument, period: KlinePeriod) -> &'static str {
    // Ex sends US intraday wall-clock timestamps in Beijing time.
    if instrument.market == "US" && period.is_minute() {
        "Asia/Shanghai"
    } else {
        instrument.timezone
    }
}

/// Built-in TDX Extended Market hosts (`ExHosts`) from locked `gotdx` (`hosts.go`, port 7727).
pub const EX_HOSTS: &[(&str, &str)] = &[
    ("扩展市场深圳双线1", "112.74.214.43:7727"),
    ("扩展市场深圳双线2", "120.25.218.6:7727"),
    ("扩展市场深圳双线3", "43.139.173.246:7727"),
    ("扩展市场深圳双线4", "159.75.90.107:7727"),
    ("扩展市场深圳双线5", "106.52.170.195:7727"),
    ("扩展市场广州双线3", "175.24.47.69:7727"),
    ("扩展市场上海双线7", "139.9.191.175:7727"),
    ("扩展市场上海双线1", "150.158.9.199:7727"),
    ("扩展市场上海双线2", "150.158.20.127:7727"),
    ("扩展市场上海双线3", "49.235.119.116:7727"),
    ("扩展市场上海双线4", "49.234.13.160:7727"),
    ("扩展市场广州双线1", "116.205.143.214:7727"),
    ("扩展市场广州双线2", "124.71.223.19:7727"),
    ("扩展市场广州双线4", "123.60.173.210:7727"),
    ("扩展市场上海双线5", "113.45.175.47:7727"),
    ("扩展市场上海双线6", "118.89.69.202:7727"),
];

const KMSG_EXLOGIN: u16 = 0x2454;
const KMSG_EXHISTORYTRANSACTION: u16 = 0x2412;
const KMSG_EXKLINE2: u16 = 0x2489;
const KMSG_EXTICKCHART: u16 = 0x248b;
const KMSG_EXHISTORYTICKCHART: u16 = 0x248c;
const EX_HIST_TX_DEFAULT_COUNT: u16 = 2000;

const EX_LOGIN_FRAME_BYTES: usize = 92;
const EX_LOGIN_BODY_BYTES: u16 = 82;
const EX_LOGIN_MIN_RESPONSE_BYTES: usize = 299;

const EX_KLINE2_FRAME_BYTES: usize = 64;
const EX_KLINE2_BODY_BYTES: u16 = 54;
const RESPONSE_HEADER_BYTES: usize = 16;
const PAYLOAD_HEADER_BYTES: usize = 42;
const BAR_RECORD_BYTES: usize = 32;

/// Server caps raw records at 700 per `ExKLine2` response (1 reference bar + 699 usable bars).
const EX_USABLE_PAGE_SIZE: u32 = 699;
const MAX_MESSAGE_BYTES: usize = 1 << 15;
const MAX_UNZIP_RATIO: usize = 8;
const MAX_UNZIP_BYTES: usize = MAX_MESSAGE_BYTES * MAX_UNZIP_RATIO;

/// Fixed 80-byte `ExLogin` handshake payload from locked `gotdx/proto/ex_login.go`.
const EX_LOGIN_PAYLOAD: [u8; 80] = [
    0xe5, 0xbb, 0x1c, 0x2f, 0xaf, 0xe5, 0x25, 0x94, 0x1f, 0x32, 0xc6, 0xe5, 0xd5, 0x3d, 0xfb, 0x41,
    0x5b, 0x73, 0x4c, 0xc9, 0xcd, 0xbf, 0x0a, 0xc9, 0x20, 0x21, 0xbf, 0xdd, 0x1e, 0xb0, 0x6d, 0x22,
    0xd0, 0x08, 0x88, 0x4c, 0x16, 0x11, 0xcb, 0x13, 0x78, 0xf6, 0xab, 0xd8, 0x24, 0xd8, 0x99, 0xd2,
    0x1f, 0x32, 0xc6, 0xe5, 0xd5, 0x3d, 0xfb, 0x41, 0x1f, 0x32, 0xc6, 0xe5, 0xd5, 0x3d, 0xfb, 0x41,
    0xa9, 0x32, 0x5a, 0xc9, 0x35, 0xdc, 0x08, 0x37, 0x33, 0x5a, 0x16, 0xe4, 0xce, 0x17, 0xc1, 0xbb,
];

#[derive(Clone, Debug, PartialEq)]
pub struct MacExClientConfig {
    pub hosts: Vec<String>,
    pub probe_timeout: Duration,
    pub io_timeout: Duration,
    pub request_timeout: Duration,
}

impl Default for MacExClientConfig {
    fn default() -> Self {
        Self {
            hosts: EX_HOSTS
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
pub struct ExResponseHeader {
    pub i1: u32,
    pub i2: u8,
    pub seq_id: u32,
    pub i3: u8,
    pub method: u16,
    pub zip_size: u16,
    pub unzip_size: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExKLine2Request {
    pub category: u8,
    pub code: String,
    pub period: u16,
    pub times: u16,
    pub start: u32,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawExBar {
    pub datetime: NaiveDateTime,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub amount: f64,
    pub volume: u32,
    pub pre_close: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExKLine2Reply {
    pub category: u8,
    pub name: String,
    pub period: u16,
    pub times: u16,
    pub start: u32,
    pub bars: Vec<RawExBar>,
}

#[derive(Debug, Error, PartialEq)]
pub enum MacExError {
    #[error("通达信扩展行情不支持市场「{0}」。")]
    UnsupportedMarket(String),
    #[error("无效的通达信扩展行情参数：{0}")]
    InvalidParameter(String),
    #[error("通达信扩展行情请求超时。")]
    Timeout,
    #[error("连接通达信扩展行情主站失败（{0}）。")]
    Connect(String),
    #[error("通达信扩展行情网络读写失败（{0}）。")]
    Io(String),
    #[error("通达信扩展行情握手失败（{0}）。")]
    Handshake(String),
    #[error("通达信扩展行情返回了不匹配的命令码（期望 0x{expected:04x}，实际 0x{actual:04x}）。")]
    WrongMethod { expected: u16, actual: u16 },
    #[error("通达信扩展行情响应帧超出安全大小上限。")]
    FrameTooLarge,
    #[error("通达信扩展行情响应解压失败（{0}）。")]
    Decompress(String),
    #[error("通达信扩展行情响应数据不完整。")]
    Truncated,
    #[error(
        "通达信扩展行情返回了不匹配的板块或周期（期望 cat={expected_category} period={expected_period}，实际 cat={actual_category} period={actual_period}）。"
    )]
    WrongMetadata {
        expected_category: u8,
        expected_period: u16,
        actual_category: u8,
        actual_period: u16,
    },
    #[error("通达信扩展行情返回的分时或分笔与请求不匹配（{0}）。")]
    WrongIntradayMetadata(String),
    #[error("通达信扩展行情返回了不匹配的分页偏移（期望 {expected}，实际 {actual}）。")]
    WrongOffset { expected: u32, actual: u32 },
    #[error("通达信扩展行情在偏移 {start} 返回了全量重复的历史分片。")]
    DuplicatePage { start: u32 },
    #[error("通达信扩展行情返回了异常的 K 线记录。")]
    InvalidRecord,
    #[error("通达信扩展行情未返回该标的的 K 线数据。")]
    NoData,
}

/// Encodes `KMSG_EXLOGIN` (`0x2454`) handshake frame matching locked `gotdx`.
pub fn encode_ex_login_request() -> [u8; EX_LOGIN_FRAME_BYTES] {
    let mut frame = [0u8; EX_LOGIN_FRAME_BYTES];
    frame[0] = 0x01;
    frame[5] = 0x01;
    frame[6..8].copy_from_slice(&EX_LOGIN_BODY_BYTES.to_le_bytes());
    frame[8..10].copy_from_slice(&EX_LOGIN_BODY_BYTES.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_EXLOGIN.to_le_bytes());
    frame[12..92].copy_from_slice(&EX_LOGIN_PAYLOAD);
    frame
}

/// Encodes `KMSG_EXKLINE2` (`0x2489`) request frame matching locked `gotdx`.
///
/// Wire count is incremented by 1 so record index `0` serves as `pre_close` reference.
pub fn encode_ex_kline2_request(
    req: &ExKLine2Request,
) -> Result<[u8; EX_KLINE2_FRAME_BYTES], MacExError> {
    let code = req.code.trim();
    if code.is_empty() || !code.is_ascii() || code.len() > 23 {
        return Err(MacExError::InvalidParameter(format!(
            "标的代码「{}」长度须为 1..=23 字节 ASCII。",
            req.code
        )));
    }
    let wire_count = req
        .count
        .checked_add(1)
        .ok_or_else(|| MacExError::InvalidParameter("单页请求条数溢出。".into()))?;
    let times = if req.times == 0 { 1 } else { req.times };

    let mut frame = [0u8; EX_KLINE2_FRAME_BYTES];
    frame[0] = 0x01;
    frame[5] = 0x01;
    frame[6..8].copy_from_slice(&EX_KLINE2_BODY_BYTES.to_le_bytes());
    frame[8..10].copy_from_slice(&EX_KLINE2_BODY_BYTES.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_EXKLINE2.to_le_bytes());
    frame[12] = req.category;
    frame[13..13 + code.len()].copy_from_slice(code.as_bytes());
    frame[36..38].copy_from_slice(&req.period.to_le_bytes());
    frame[38..40].copy_from_slice(&times.to_le_bytes());
    frame[40..44].copy_from_slice(&req.start.to_le_bytes());
    frame[44..48].copy_from_slice(&wire_count.to_le_bytes());
    Ok(frame)
}

pub fn decode_response_header(
    bytes: &[u8],
    expected_method: u16,
) -> Result<ExResponseHeader, MacExError> {
    if bytes.len() < RESPONSE_HEADER_BYTES {
        return Err(MacExError::Truncated);
    }
    let header = ExResponseHeader {
        i1: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        i2: bytes[4],
        seq_id: u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]),
        i3: bytes[9],
        method: u16::from_le_bytes([bytes[10], bytes[11]]),
        zip_size: u16::from_le_bytes([bytes[12], bytes[13]]),
        unzip_size: u16::from_le_bytes([bytes[14], bytes[15]]),
    };
    if header.method != expected_method {
        return Err(MacExError::WrongMethod {
            expected: expected_method,
            actual: header.method,
        });
    }
    if usize::from(header.zip_size) > MAX_MESSAGE_BYTES {
        return Err(MacExError::FrameTooLarge);
    }
    if header.zip_size != header.unzip_size && usize::from(header.unzip_size) > MAX_UNZIP_BYTES {
        return Err(MacExError::FrameTooLarge);
    }
    Ok(header)
}

pub fn decompress_body(header: ExResponseHeader, body: &[u8]) -> Result<Vec<u8>, MacExError> {
    if body.len() != usize::from(header.zip_size) {
        return Err(MacExError::Truncated);
    }
    if header.zip_size == header.unzip_size {
        return Ok(body.to_vec());
    }
    let mut decoder = ZlibDecoder::new(body).take((MAX_UNZIP_BYTES + 1) as u64);
    let mut out = Vec::with_capacity(usize::from(header.unzip_size));
    decoder
        .read_to_end(&mut out)
        .map_err(|e| MacExError::Decompress(e.to_string()))?;
    if out.len() > MAX_UNZIP_BYTES {
        return Err(MacExError::FrameTooLarge);
    }
    Ok(out)
}

/// Decodes a complete raw `ExKLine2` (`0x2489`) response frame (`16-byte header + body`).
pub fn decode_raw_ex_kline2_frame(
    frame: &[u8],
    expected_category: u8,
    expected_period: u16,
    expected_start: u32,
) -> Result<ExKLine2Reply, MacExError> {
    let header = decode_response_header(frame, KMSG_EXKLINE2)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(MacExError::Truncated);
    }
    let body = &frame[RESPONSE_HEADER_BYTES..expected_len];
    let payload = decompress_body(header, body)?;
    parse_ex_kline2_payload(&payload, expected_category, expected_period, expected_start)
}

pub fn parse_ex_kline2_payload(
    data: &[u8],
    expected_category: u8,
    expected_period: u16,
    expected_start: u32,
) -> Result<ExKLine2Reply, MacExError> {
    if data.len() < PAYLOAD_HEADER_BYTES {
        return Err(MacExError::Truncated);
    }
    let category = data[0];
    let name = decode_gbk_field(&data[1..24]);
    let period = u16::from_le_bytes([data[24], data[25]]);
    let times = u16::from_le_bytes([data[26], data[27]]);
    let start = u32::from_le_bytes([data[28], data[29], data[30], data[31]]);
    let raw_count = u16::from_le_bytes([data[40], data[41]]);

    if category != expected_category || period != expected_period {
        return Err(MacExError::WrongMetadata {
            expected_category,
            expected_period,
            actual_category: category,
            actual_period: period,
        });
    }
    if start != expected_start {
        return Err(MacExError::WrongOffset {
            expected: expected_start,
            actual: start,
        });
    }

    let records_bytes = usize::from(raw_count) * BAR_RECORD_BYTES;
    if PAYLOAD_HEADER_BYTES + records_bytes > data.len() {
        return Err(MacExError::Truncated);
    }

    let mut pos = PAYLOAD_HEADER_BYTES;
    let mut prev_close: Option<f64> = None;
    let mut bars = Vec::with_capacity(usize::from(raw_count).saturating_sub(1));

    for idx in 0..raw_count {
        let date_num = read_u32_le(data, pos)?;
        let datetime =
            decode_tdx_date_num(expected_period, date_num).ok_or(MacExError::InvalidRecord)?;
        let open = read_f32_as_f64_le(data, pos + 4)?;
        let high = read_f32_as_f64_le(data, pos + 8)?;
        let low = read_f32_as_f64_le(data, pos + 12)?;
        let close = read_f32_as_f64_le(data, pos + 16)?;
        let amount = read_f32_as_f64_le(data, pos + 20)?;
        let volume = read_u32_le(data, pos + 24)?;
        pos += BAR_RECORD_BYTES;

        let bar_pre_close = prev_close;
        prev_close = Some(close);
        if idx == 0 {
            continue;
        }
        bars.push(RawExBar {
            datetime,
            open,
            high,
            low,
            close,
            amount: amount.max(0.0),
            volume,
            pre_close: bar_pre_close,
        });
    }

    Ok(ExKLine2Reply {
        category,
        name,
        period,
        times,
        start,
        bars,
    })
}

async fn exchange_frame<S>(
    stream: &mut S,
    request_bytes: &[u8],
    expected_method: u16,
) -> Result<Vec<u8>, MacExError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream
        .write_all(request_bytes)
        .await
        .map_err(|e| MacExError::Io(e.to_string()))?;
    let mut header_bytes = [0u8; RESPONSE_HEADER_BYTES];
    stream
        .read_exact(&mut header_bytes)
        .await
        .map_err(|e| MacExError::Io(e.to_string()))?;
    let header = decode_response_header(&header_bytes, expected_method)?;
    let mut body = vec![0u8; usize::from(header.zip_size)];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|e| MacExError::Io(e.to_string()))?;
    decompress_body(header, &body)
}

async fn handshake_ex_login<S>(stream: &mut S) -> Result<(), MacExError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let req = encode_ex_login_request();
    let payload = exchange_frame(stream, &req, KMSG_EXLOGIN).await?;
    if payload.len() < EX_LOGIN_MIN_RESPONSE_BYTES {
        return Err(MacExError::Handshake(format!(
            "ExLogin 响应长度不足（{} 字节）",
            payload.len()
        )));
    }
    Ok(())
}

pub async fn fetch_kline(
    instrument: &Instrument,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    requested_adjust: Adjust,
    config: &MacExClientConfig,
) -> Result<DailyKLinePage, MacExError> {
    if limit == 0 {
        return Err(MacExError::InvalidParameter("请求条数必须大于 0。".into()));
    }
    let category = instrument
        .tdx_mac_ex_category()
        .ok_or_else(|| MacExError::UnsupportedMarket(instrument.market.to_string()))?;
    if config.hosts.is_empty() {
        return Err(MacExError::Connect("未配置通达信扩展行情主站地址。".into()));
    }

    let deadline = Instant::now() + config.request_timeout;
    let candidates = if config.hosts.len() == 1 {
        config.hosts.clone()
    } else {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(MacExError::Timeout);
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
        instrument,
        category,
        period,
        limit,
        before,
        requested_adjust,
        deadline,
        config.io_timeout,
        |addr| async move {
            let stream = TcpStream::connect(&addr)
                .await
                .map_err(|e| MacExError::Connect(format!("{addr}: {e}")))?;
            let _ = stream.set_nodelay(true);
            Ok(stream)
        },
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_kline_from_candidates_with<C, Fut, S>(
    candidates: &[String],
    instrument: &Instrument,
    category: u8,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    requested_adjust: Adjust,
    deadline: Instant,
    io_timeout: Duration,
    mut connect: C,
) -> Result<DailyKLinePage, MacExError>
where
    C: FnMut(String) -> Fut,
    Fut: Future<Output = Result<S, MacExError>>,
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut last_error: Option<MacExError> = None;
    let total = candidates.len();

    for (idx, addr) in candidates.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_error.unwrap_or(MacExError::Timeout));
        }
        let remaining_hosts = (total - idx) as u32;
        let host_budget = (remaining / remaining_hosts)
            .min(io_timeout)
            .max(Duration::from_millis(1));

        let connect_fut = connect(addr.clone());
        let attempt = async move {
            let mut stream = connect_fut.await?;
            fetch_kline_from_stream(
                &mut stream,
                addr,
                instrument,
                category,
                period,
                limit,
                before,
                requested_adjust,
                host_budget,
            )
            .await
        };

        match timeout(host_budget, attempt).await {
            Ok(Ok(page)) => return Ok(page),
            Ok(Err(err)) => last_error = Some(err),
            Err(_) => last_error = Some(MacExError::Timeout),
        }
    }

    Err(last_error.unwrap_or_else(|| MacExError::Connect("无可用的通达信扩展行情主站。".into())))
}

#[allow(clippy::too_many_arguments)]
async fn fetch_kline_from_stream<S>(
    stream: &mut S,
    addr: &str,
    instrument: &Instrument,
    category: u8,
    period: KlinePeriod,
    limit: usize,
    before: Option<KlineCutoff>,
    requested_adjust: Adjust,
    io_timeout: Duration,
) -> Result<DailyKLinePage, MacExError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    timeout(io_timeout, handshake_ex_login(stream))
        .await
        .map_err(|_| MacExError::Timeout)??;

    let (base_period, tdx_period, agg_factor) = period.resolve_tdx_plan();
    let effective_limit = limit.min(MAX_DEEP_BARS);
    let needed_raw_matching = effective_limit
        .saturating_mul(agg_factor)
        .min(MAX_DEEP_BARS);

    let mut by_dt: BTreeMap<NaiveDateTime, RawExBar> = BTreeMap::new();
    let mut offset: u32 = 0;
    let mut saw_any = false;
    let mut server_exhausted = false;
    let mut reply_name = String::new();

    loop {
        let req = ExKLine2Request {
            category,
            code: instrument.symbol.to_string(),
            period: tdx_period,
            times: 1,
            start: offset,
            count: EX_USABLE_PAGE_SIZE,
        };
        let req_bytes = encode_ex_kline2_request(&req)?;
        let payload = timeout(
            io_timeout,
            exchange_frame(stream, &req_bytes, KMSG_EXKLINE2),
        )
        .await
        .map_err(|_| MacExError::Timeout)??;
        let reply = parse_ex_kline2_payload(&payload, category, tdx_period, offset)?;
        if reply_name.is_empty() && !reply.name.is_empty() {
            reply_name = reply.name;
        }
        let page_len = reply.bars.len();
        if page_len == 0 {
            server_exhausted = true;
            break;
        }
        saw_any = true;

        let mut added = 0usize;
        for bar in reply.bars {
            if let Entry::Vacant(slot) = by_dt.entry(bar.datetime) {
                slot.insert(bar);
                added += 1;
            }
        }
        if added == 0 {
            return Err(MacExError::DuplicatePage { start: offset });
        }

        // Advance by usable bar count (`page_len`, max 699) so the discarded reference
        // bar at index 0 is never skipped across page boundaries.
        offset = offset.saturating_add(page_len as u32);
        if page_len < EX_USABLE_PAGE_SIZE as usize {
            server_exhausted = true;
            break;
        }

        let matching_raw = match before {
            Some(cut) => by_dt.keys().filter(|&&dt| cut.matches_datetime(dt)).count(),
            None => by_dt.len(),
        };
        if matching_raw > needed_raw_matching || by_dt.len() >= MAX_DEEP_BARS {
            break;
        }
    }

    if !saw_any {
        return Err(MacExError::NoData);
    }

    let all_raw: Vec<RawExBar> = by_dt.into_values().collect();
    let price_decimals = detect_price_decimals(
        instrument.price_decimals,
        instrument.market.as_ref(),
        all_raw
            .iter()
            .flat_map(|b| [b.open, b.high, b.low, b.close]),
    );

    // Volume unit normalization:
    // - HK ExKLine2 returns 100-share units -> normalize to shares (`股`) matching Yahoo/EastMoney HK.
    // - US ExKLine2 already returns shares (`股`).
    // - CSI ExKLine2 returns index lots (`手`).
    let (vol_scale, volume_unit) = match instrument.market.as_ref() {
        "HK" => (100.0, "股"),
        "US" => (1.0, "股"),
        _ => (1.0, "手"),
    };

    let mut converted: Vec<(NaiveDateTime, DailyBar)> = Vec::with_capacity(all_raw.len());
    for (idx, raw) in all_raw.iter().enumerate() {
        let prev_close = if idx > 0 {
            Some(all_raw[idx - 1].close)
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
                volume: normalize_zero((f64::from(raw.volume) * vol_scale).round_ties_even()),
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

    let name = if !instrument.name.is_empty() {
        instrument.name.to_string()
    } else {
        reply_name
    };
    Ok(DailyKLinePage {
        code: instrument.ts_code(),
        instrument_key: instrument.storage_key(),
        name,
        source: SOURCE_ID.to_string(),
        source_label: SOURCE_LABEL.to_string(),
        host: Some(addr.to_string()),
        period: period.code().to_string(),
        bar_time_format: period.bar_time_format().to_string(),
        volume_unit: volume_unit.to_string(),
        price_decimals,
        timezone: bar_timezone(instrument, period).to_string(),
        synthetic: false,
        requested_adjust,
        // ExKLine2 protocol does not support adjustment parameters; always reports actual_adjust = None.
        actual_adjust: Adjust::None,
        latest_trading_date: latest_dt.map(|dt| format_bar_time(dt, period)),
        oldest_trading_date: oldest_dt.map(|dt| format_bar_time(dt, period)),
        next_before_date: next_cursor.clone(),
        next_before_cursor: next_cursor,
        has_more,
        bars,
    })
}

fn decode_gbk_field(bytes: &[u8]) -> String {
    let (decoded, _) = GB18030.decode_without_bom_handling(bytes);
    decoded
        .replace('\0', "")
        .trim_end_matches('\u{FFFD}')
        .trim_matches(|ch: char| ch.is_control())
        .to_string()
}

fn read_u32_le(data: &[u8], offset: usize) -> Result<u32, MacExError> {
    let slice = data.get(offset..offset + 4).ok_or(MacExError::Truncated)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32_as_f64_le(data: &[u8], offset: usize) -> Result<f64, MacExError> {
    let bits = read_u32_le(data, offset)?;
    let value = f64::from(f32::from_bits(bits));
    if !value.is_finite() {
        return Err(MacExError::InvalidRecord);
    }
    Ok(value)
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawExTickPoint {
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub volume: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExTickChartReply {
    pub category: u8,
    pub code: String,
    pub points: Vec<RawExTickPoint>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExHistoryTickChartReply {
    pub category: u8,
    pub code: String,
    pub date: String,
    pub pre_close: f64,
    pub points: Vec<RawExTickPoint>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawExHistoryTick {
    pub time: String,
    pub price: f64,
    pub volume: u64,
    /// `0 = BUY`, `1 = SELL`, `2 = NEUTRAL`.
    pub side: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExHistoryTransactionReply {
    pub category: u8,
    pub code: String,
    pub date: String,
    pub pre_close: f64,
    pub ticks: Vec<RawExHistoryTick>,
}

fn validate_ex_code(code: &str, max_len: usize) -> Result<&str, MacExError> {
    let trimmed = code.trim();
    if trimmed.is_empty() || !trimmed.is_ascii() || trimmed.len() > max_len {
        return Err(MacExError::InvalidParameter(format!(
            "标的代码「{code}」长度须为 1..={max_len} 字节 ASCII。"
        )));
    }
    Ok(trimmed)
}

fn pack_ex_ymd(date: NaiveDate) -> Result<u32, MacExError> {
    date.format("%Y%m%d")
        .to_string()
        .parse::<u32>()
        .map_err(|_| MacExError::InvalidParameter(format!("无效日期「{date}」。")))
}

fn format_ex_ymd(raw: u32) -> String {
    if raw == 0 {
        return String::new();
    }
    format!(
        "{:04}-{:02}-{:02}",
        raw / 10000,
        (raw % 10000) / 100,
        raw % 100
    )
}

/// Encodes `KMSG_EXTICKCHART` (`0x248b`, 44B) for HK/US/CSI today timeshare.
pub fn encode_ex_tick_chart_request(category: u8, code: &str) -> Result<[u8; 44], MacExError> {
    let trimmed = validate_ex_code(code, 23)?;
    let mut frame = [0u8; 44];
    frame[0] = 0x01;
    frame[5] = 0x01;
    frame[6..8].copy_from_slice(&34u16.to_le_bytes());
    frame[8..10].copy_from_slice(&34u16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_EXTICKCHART.to_le_bytes());
    frame[12] = category;
    frame[13..13 + trimmed.len()].copy_from_slice(trimmed.as_bytes());
    Ok(frame)
}

/// Encodes `KMSG_EXHISTORYTICKCHART` (`0x248c`, 48B) for HK/US/CSI historical timeshare.
pub fn encode_ex_history_tick_chart_request(
    date: NaiveDate,
    category: u8,
    code: &str,
) -> Result<[u8; 48], MacExError> {
    let trimmed = validate_ex_code(code, 23)?;
    let ymd = pack_ex_ymd(date)?;
    let mut frame = [0u8; 48];
    frame[0] = 0x01;
    frame[5] = 0x01;
    frame[6..8].copy_from_slice(&38u16.to_le_bytes());
    frame[8..10].copy_from_slice(&38u16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_EXHISTORYTICKCHART.to_le_bytes());
    frame[12..16].copy_from_slice(&ymd.to_le_bytes());
    frame[16] = category;
    frame[17..17 + trimmed.len()].copy_from_slice(trimmed.as_bytes());
    Ok(frame)
}

/// Encodes `KMSG_EXHISTORYTRANSACTION` (`0x2412`, 62B) for HK/US transactions on a given date.
pub fn encode_ex_history_transaction_request(
    date: NaiveDate,
    category: u8,
    code: &str,
    count: u16,
) -> Result<[u8; 62], MacExError> {
    let trimmed = validate_ex_code(code, 43)?;
    let ymd = pack_ex_ymd(date)?;
    let effective_count = if count == 0 {
        EX_HIST_TX_DEFAULT_COUNT
    } else {
        count
    };
    let mut frame = [0u8; 62];
    frame[0] = 0x01;
    frame[5] = 0x01;
    frame[6..8].copy_from_slice(&52u16.to_le_bytes());
    frame[8..10].copy_from_slice(&52u16.to_le_bytes());
    frame[10..12].copy_from_slice(&KMSG_EXHISTORYTRANSACTION.to_le_bytes());
    frame[12..16].copy_from_slice(&ymd.to_le_bytes());
    frame[16] = category;
    frame[17..17 + trimmed.len()].copy_from_slice(trimmed.as_bytes());
    frame[60..62].copy_from_slice(&effective_count.to_le_bytes());
    Ok(frame)
}

fn parse_ex_tick_items(
    data: &[u8],
    start_pos: usize,
    count: u16,
) -> Result<Vec<RawExTickPoint>, MacExError> {
    let mut pos = start_pos;
    if pos + usize::from(count) * 18 > data.len() {
        return Err(MacExError::Truncated);
    }
    let mut points = Vec::with_capacity(usize::from(count));
    let mut last_valid_price = 0.0f64;

    for _ in 0..count {
        let minutes = u16::from_le_bytes([data[pos], data[pos + 1]]).saturating_add(1);
        let hh = (minutes / 60) % 24;
        let mm = minutes % 60;
        let raw_price = read_f32_as_f64_le(data, pos + 2)?;
        let raw_avg = read_f32_as_f64_le(data, pos + 6)?;
        let vol = read_u32_le(data, pos + 10)?;
        pos += 18;

        // Closing call auction placeholders (e.g. CSI 14:59) can emit price=0.0; carry forward last valid price.
        let price = if raw_price > 0.0 {
            last_valid_price = raw_price;
            raw_price
        } else if last_valid_price > 0.0 {
            last_valid_price
        } else {
            raw_avg
        };
        let avg = if raw_avg > 0.0 { raw_avg } else { price };

        points.push(RawExTickPoint {
            time: format!("{hh:02}:{mm:02}"),
            price,
            avg,
            volume: u64::from(vol),
        });
    }
    Ok(points)
}

pub fn parse_ex_tick_chart_payload(data: &[u8]) -> Result<ExTickChartReply, MacExError> {
    if data.len() < 34 {
        return Err(MacExError::Truncated);
    }
    let category = data[0];
    let code = decode_gbk_field(&data[1..32]);
    let count = u16::from_le_bytes([data[32], data[33]]);
    let points = parse_ex_tick_items(data, 34, count)?;
    Ok(ExTickChartReply {
        category,
        code,
        points,
    })
}

pub fn decode_raw_ex_tick_chart_frame(frame: &[u8]) -> Result<ExTickChartReply, MacExError> {
    let header = decode_response_header(frame, KMSG_EXTICKCHART)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(MacExError::Truncated);
    }
    let payload = decompress_body(header, &frame[RESPONSE_HEADER_BYTES..expected_len])?;
    parse_ex_tick_chart_payload(&payload)
}

pub fn parse_ex_history_tick_chart_payload(
    data: &[u8],
) -> Result<ExHistoryTickChartReply, MacExError> {
    if data.len() < 42 {
        return Err(MacExError::Truncated);
    }
    let category = data[0];
    let code = decode_gbk_field(&data[1..24]);
    let date_raw = read_u32_le(data, 24)?;
    let pre_close = read_f32_as_f64_le(data, 28)?;
    let count = u16::from_le_bytes([data[40], data[41]]);
    let points = parse_ex_tick_items(data, 42, count)?;
    Ok(ExHistoryTickChartReply {
        category,
        code,
        date: format_ex_ymd(date_raw),
        pre_close,
        points,
    })
}

pub fn decode_raw_ex_history_tick_chart_frame(
    frame: &[u8],
) -> Result<ExHistoryTickChartReply, MacExError> {
    let header = decode_response_header(frame, KMSG_EXHISTORYTICKCHART)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(MacExError::Truncated);
    }
    let payload = decompress_body(header, &frame[RESPONSE_HEADER_BYTES..expected_len])?;
    parse_ex_history_tick_chart_payload(&payload)
}

pub fn parse_ex_history_transaction_payload(
    data: &[u8],
) -> Result<ExHistoryTransactionReply, MacExError> {
    if data.len() < 58 {
        return Err(MacExError::Truncated);
    }
    let category = data[0];
    let code = decode_gbk_field(&data[1..40]);
    let date_raw = read_u32_le(data, 40)?;
    let pre_close = read_f32_as_f64_le(data, 44)?;
    let count = u16::from_le_bytes([data[56], data[57]]);
    let mut pos = 58usize;
    if pos + usize::from(count) * 16 > data.len() {
        return Err(MacExError::Truncated);
    }

    let mut ticks = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let minutes = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let hh = (minutes / 60) % 24;
        let mm = minutes % 60;
        let raw_price = read_u32_le(data, pos + 2)?;
        let vol = read_u32_le(data, pos + 6)?;
        let action_code = u16::from_le_bytes([data[pos + 14], data[pos + 15]]);
        pos += 16;

        let side = match action_code {
            0 => 0,
            1 => 1,
            _ => 2,
        };
        ticks.push(RawExHistoryTick {
            time: format!("{hh:02}:{mm:02}"),
            price: f64::from(raw_price) / 1000.0,
            volume: u64::from(vol),
            side,
        });
    }

    Ok(ExHistoryTransactionReply {
        category,
        code,
        date: format_ex_ymd(date_raw),
        pre_close,
        ticks,
    })
}

pub fn decode_raw_ex_history_transaction_frame(
    frame: &[u8],
) -> Result<ExHistoryTransactionReply, MacExError> {
    let header = decode_response_header(frame, KMSG_EXHISTORYTRANSACTION)?;
    let expected_len = RESPONSE_HEADER_BYTES + usize::from(header.zip_size);
    if frame.len() < expected_len {
        return Err(MacExError::Truncated);
    }
    let payload = decompress_body(header, &frame[RESPONSE_HEADER_BYTES..expected_len])?;
    parse_ex_history_transaction_payload(&payload)
}

async fn run_ex_on_candidates<T, F, Fut>(
    config: &MacExClientConfig,
    mut op: F,
) -> Result<(T, String), MacExError>
where
    F: FnMut(TcpStream, Duration) -> Fut,
    Fut: Future<Output = Result<T, MacExError>>,
{
    if config.hosts.is_empty() {
        return Err(MacExError::Connect("未配置通达信扩展行情主站地址。".into()));
    }
    let deadline = Instant::now() + config.request_timeout;
    let candidates = if config.hosts.len() == 1 {
        config.hosts.clone()
    } else {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(MacExError::Timeout);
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

    let total = candidates.len();
    let mut last_error: Option<MacExError> = None;
    for (idx, addr) in candidates.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_error.unwrap_or(MacExError::Timeout));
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
                last_error = Some(MacExError::Connect(format!("{addr}: {e}")));
                continue;
            }
            Err(_) => {
                last_error = Some(MacExError::Timeout);
                continue;
            }
        };

        match timeout(host_budget, op(stream, host_budget)).await {
            Ok(Ok(val)) => return Ok((val, addr.clone())),
            Ok(Err(err)) => last_error = Some(err),
            Err(_) => last_error = Some(MacExError::Timeout),
        }
    }

    Err(last_error.unwrap_or_else(|| MacExError::Connect("无可用的通达信扩展行情主站。".into())))
}

/// US Ex charts and transactions pair a New York trading date with a Beijing clock.
pub(crate) fn us_exchange_time(trade_date: NaiveDate, beijing_clock: &str) -> Option<String> {
    let clock = NaiveTime::parse_from_str(beijing_clock, "%H:%M").ok()?;
    [Some(trade_date), trade_date.succ_opt()]
        .into_iter()
        .flatten()
        .filter_map(|date| {
            chrono_tz::Asia::Shanghai
                .from_local_datetime(&date.and_time(clock))
                .single()
        })
        .map(|ts| ts.with_timezone(&chrono_tz::America::New_York))
        .find(|ts| ts.date_naive() == trade_date)
        .map(|ts| ts.format("%H:%M").to_string())
}

fn validate_intraday_reply(
    expected_category: u8,
    actual_category: u8,
    expected_id: &str,
    actual_id: &str,
) -> Result<(), MacExError> {
    if expected_category != actual_category || !expected_id.eq_ignore_ascii_case(actual_id) {
        return Err(MacExError::WrongIntradayMetadata(format!(
            "期望 {expected_category}/{expected_id}，实际 {actual_category}/{actual_id}"
        )));
    }
    Ok(())
}

pub async fn fetch_tick_chart(
    instrument: &Instrument,
    config: &MacExClientConfig,
) -> Result<(ExTickChartReply, String), MacExError> {
    let category = instrument
        .tdx_mac_ex_category()
        .ok_or_else(|| MacExError::UnsupportedMarket(instrument.market.to_string()))?;
    let symbol = instrument.symbol.as_ref();
    let req_bytes = encode_ex_tick_chart_request(category, symbol)?;
    run_ex_on_candidates(config, |mut stream, budget| async move {
        timeout(budget, handshake_ex_login(&mut stream))
            .await
            .map_err(|_| MacExError::Timeout)??;
        let payload = timeout(
            budget,
            exchange_frame(&mut stream, &req_bytes, KMSG_EXTICKCHART),
        )
        .await
        .map_err(|_| MacExError::Timeout)??;
        let reply = parse_ex_tick_chart_payload(&payload)?;
        if reply.points.is_empty() {
            return Err(MacExError::NoData);
        }
        validate_intraday_reply(category, reply.category, symbol, &reply.code)?;
        Ok(reply)
    })
    .await
}

pub async fn fetch_history_tick_chart(
    instrument: &Instrument,
    date: NaiveDate,
    config: &MacExClientConfig,
) -> Result<(ExHistoryTickChartReply, String), MacExError> {
    let category = instrument
        .tdx_mac_ex_category()
        .ok_or_else(|| MacExError::UnsupportedMarket(instrument.market.to_string()))?;
    let symbol = instrument.symbol.as_ref();
    let req_bytes = encode_ex_history_tick_chart_request(date, category, symbol)?;
    run_ex_on_candidates(config, |mut stream, budget| async move {
        timeout(budget, handshake_ex_login(&mut stream))
            .await
            .map_err(|_| MacExError::Timeout)??;
        let payload = timeout(
            budget,
            exchange_frame(&mut stream, &req_bytes, KMSG_EXHISTORYTICKCHART),
        )
        .await
        .map_err(|_| MacExError::Timeout)??;
        let reply = parse_ex_history_tick_chart_payload(&payload)?;
        if reply.points.is_empty() {
            return Err(MacExError::NoData);
        }
        validate_intraday_reply(category, reply.category, symbol, &reply.code)?;
        validate_intraday_reply(category, reply.category, &date.to_string(), &reply.date)?;
        Ok(reply)
    })
    .await
}

pub async fn fetch_history_transactions(
    instrument: &Instrument,
    date: NaiveDate,
    config: &MacExClientConfig,
) -> Result<(ExHistoryTransactionReply, String), MacExError> {
    let category = instrument
        .tdx_mac_ex_category()
        .ok_or_else(|| MacExError::UnsupportedMarket(instrument.market.to_string()))?;
    let symbol = instrument.symbol.as_ref();
    let req_bytes =
        encode_ex_history_transaction_request(date, category, symbol, EX_HIST_TX_DEFAULT_COUNT)?;
    run_ex_on_candidates(config, |mut stream, budget| async move {
        timeout(budget, handshake_ex_login(&mut stream))
            .await
            .map_err(|_| MacExError::Timeout)??;
        let payload = timeout(
            budget,
            exchange_frame(&mut stream, &req_bytes, KMSG_EXHISTORYTRANSACTION),
        )
        .await
        .map_err(|_| MacExError::Timeout)??;
        let reply = parse_ex_history_transaction_payload(&payload)?;
        if reply.ticks.is_empty() {
            return Err(MacExError::NoData);
        }
        validate_intraday_reply(category, reply.category, symbol, &reply.code)?;
        validate_intraday_reply(category, reply.category, &date.to_string(), &reply.date)?;
        Ok(reply)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    const HK_DAILY_START0: &[u8] =
        include_bytes!("../tests/fixtures/ex-hk00700-daily-start0.frame.bin");
    const HK_DAILY_START700: &[u8] =
        include_bytes!("../tests/fixtures/ex-hk00700-daily-start700.frame.bin");
    const HK_5M: &[u8] = include_bytes!("../tests/fixtures/ex-hk00700-5m.frame.bin");
    const US_AAPL_DAILY: &[u8] = include_bytes!("../tests/fixtures/ex-us-aapl-daily.frame.bin");
    const US_AAPL_60M: &[u8] = include_bytes!("../tests/fixtures/ex-us-aapl-60m.frame.bin");
    const CSI_930599_DAILY: &[u8] =
        include_bytes!("../tests/fixtures/ex-csi-930599-daily.frame.bin");

    fn build_ex_login_ok_frame() -> Vec<u8> {
        let payload = vec![0x20u8; EX_LOGIN_MIN_RESPONSE_BYTES];
        let mut frame = vec![0u8; 16 + payload.len()];
        frame[10..12].copy_from_slice(&KMSG_EXLOGIN.to_le_bytes());
        let len = payload.len() as u16;
        frame[12..14].copy_from_slice(&len.to_le_bytes());
        frame[14..16].copy_from_slice(&len.to_le_bytes());
        frame[16..].copy_from_slice(&payload);
        frame
    }

    fn build_empty_ex_kline2_frame(cat: u8, period: u16, start: u32) -> Vec<u8> {
        let mut payload = vec![0u8; PAYLOAD_HEADER_BYTES];
        payload[0] = cat;
        payload[24..26].copy_from_slice(&period.to_le_bytes());
        payload[28..32].copy_from_slice(&start.to_le_bytes());
        let mut frame = vec![0u8; 16 + payload.len()];
        frame[10..12].copy_from_slice(&KMSG_EXKLINE2.to_le_bytes());
        let len = payload.len() as u16;
        frame[12..14].copy_from_slice(&len.to_le_bytes());
        frame[14..16].copy_from_slice(&len.to_le_bytes());
        frame[16..].copy_from_slice(&payload);
        frame
    }

    #[test]
    fn validates_empty_ex_frame_category_period_and_offset() {
        let empty = build_empty_ex_kline2_frame(31, 4, 699);
        assert!(
            decode_raw_ex_kline2_frame(&empty, 31, 4, 699)
                .unwrap()
                .bars
                .is_empty()
        );
        assert!(matches!(
            decode_raw_ex_kline2_frame(&empty, 74, 4, 699),
            Err(MacExError::WrongMetadata { .. })
        ));
        assert!(matches!(
            decode_raw_ex_kline2_frame(&empty, 31, 3, 699),
            Err(MacExError::WrongMetadata { .. })
        ));
        assert!(matches!(
            decode_raw_ex_kline2_frame(&empty, 31, 4, 0),
            Err(MacExError::WrongOffset {
                expected: 0,
                actual: 699
            })
        ));
    }

    #[test]
    fn encodes_ex_login_and_ex_kline2_requests_and_decodes_captured_frames() {
        let login = encode_ex_login_request();
        assert_eq!(login.len(), 92);
        assert_eq!(u16::from_le_bytes([login[10], login[11]]), 0x2454);

        let req = encode_ex_kline2_request(&ExKLine2Request {
            category: 31,
            code: "00700".into(),
            period: 4,
            times: 1,
            start: 0,
            count: 699,
        })
        .unwrap();
        assert_eq!(req.len(), 64);
        assert_eq!(u16::from_le_bytes([req[6], req[7]]), 54);
        assert_eq!(u16::from_le_bytes([req[10], req[11]]), 0x2489);
        assert_eq!(req[12], 31);
        assert_eq!(&req[13..18], b"00700");
        assert_eq!(
            u32::from_le_bytes([req[44], req[45], req[46], req[47]]),
            700
        );

        // Replay real captured HK daily start=0 (699 usable bars) & start=700 (100 usable bars)
        let hk_daily = decode_raw_ex_kline2_frame(HK_DAILY_START0, 31, 4, 0).unwrap();
        assert_eq!(hk_daily.bars.len(), 699);
        assert_eq!(
            format_bar_time(hk_daily.bars.first().unwrap().datetime, KlinePeriod::Day),
            "2024-01-25"
        );
        assert_eq!(
            format_bar_time(hk_daily.bars.last().unwrap().datetime, KlinePeriod::Day),
            "2026-11-27"
        );
        assert!((hk_daily.bars.last().unwrap().close - 352.0).abs() < 1e-3);

        let hk_daily_p2 = decode_raw_ex_kline2_frame(HK_DAILY_START700, 31, 4, 700).unwrap();
        assert_eq!(hk_daily_p2.bars.len(), 100);
        assert_eq!(
            format_bar_time(hk_daily_p2.bars.first().unwrap().datetime, KlinePeriod::Day),
            "2023-08-28"
        );

        // Replay HK 5m, US AAPL daily & 60m, CSI 930599 daily
        let hk_5m = decode_raw_ex_kline2_frame(HK_5M, 31, 0, 0).unwrap();
        assert_eq!(hk_5m.bars.len(), 30);
        assert_eq!(
            format_bar_time(hk_5m.bars.first().unwrap().datetime, KlinePeriod::Min5),
            "2026-11-27 13:35"
        );
        assert_eq!(
            format_bar_time(hk_5m.bars.last().unwrap().datetime, KlinePeriod::Min5),
            "2026-11-27 16:00"
        );

        let us_daily = decode_raw_ex_kline2_frame(US_AAPL_DAILY, 74, 4, 0).unwrap();
        assert_eq!(us_daily.bars.len(), 30);
        assert_eq!(
            format_bar_time(us_daily.bars.last().unwrap().datetime, KlinePeriod::Day),
            "2026-11-27"
        );

        let us_60m = decode_raw_ex_kline2_frame(US_AAPL_60M, 74, 3, 0).unwrap();
        assert_eq!(us_60m.bars.len(), 20);
        assert_eq!(
            format_bar_time(us_60m.bars.first().unwrap().datetime, KlinePeriod::Min60),
            "2026-11-23 01:30"
        );

        let csi_daily = decode_raw_ex_kline2_frame(CSI_930599_DAILY, 62, 4, 0).unwrap();
        assert_eq!(csi_daily.bars.len(), 30);
        assert_eq!(
            format_bar_time(csi_daily.bars.last().unwrap().datetime, KlinePeriod::Day),
            "2026-11-27"
        );
    }

    #[tokio::test]
    async fn replays_ex_login_and_hk_us_csi_over_duplex_stream_with_adjust_mismatch_and_120m_agg() {
        let hk = Instrument::lookup("00700.HK").unwrap();
        let us = Instrument::lookup("AAPL.US").unwrap();
        let csi = Instrument::lookup("930599.CSI").unwrap();

        // 1. HK daily requesting QFQ -> returns actualAdjust = None, volume normalized to shares
        let (mut client_stream, mut server) = tokio::io::duplex(65_536);
        tokio::spawn(async move {
            let mut login_req = [0u8; EX_LOGIN_FRAME_BYTES];
            server.read_exact(&mut login_req).await.unwrap();
            server.write_all(&build_ex_login_ok_frame()).await.unwrap();

            let mut kline_req = [0u8; EX_KLINE2_FRAME_BYTES];
            while server.read_exact(&mut kline_req).await.is_ok() {
                let start = u32::from_le_bytes([
                    kline_req[40],
                    kline_req[41],
                    kline_req[42],
                    kline_req[43],
                ]);
                let resp = if start == 0 {
                    HK_DAILY_START0.to_vec()
                } else {
                    build_empty_ex_kline2_frame(31, 4, start)
                };
                server.write_all(&resp).await.unwrap();
            }
        });

        let hk_page = fetch_kline_from_stream(
            &mut client_stream,
            "mock-ex:7727",
            &hk,
            31,
            KlinePeriod::Day,
            100,
            None,
            Adjust::Qfq,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(hk_page.source, "tdx-mac-ex");
        assert_eq!(hk_page.instrument_key, "HK:stock:00700");
        assert_eq!(hk_page.requested_adjust, Adjust::Qfq);
        assert_eq!(hk_page.actual_adjust, Adjust::None);
        assert_eq!(hk_page.volume_unit, "股");
        assert_eq!(hk_page.timezone, "Asia/Hong_Kong");
        assert_eq!(hk_page.bars.len(), 100);
        assert!(hk_page.has_more);
        assert_eq!(hk_page.bars.last().unwrap().volume, 35_593_000.0);

        // 2. US AAPL 120m (aggregated 60m * 2) reports Beijing minute timezone & minute cursor
        let (mut us_client, mut us_server) = tokio::io::duplex(65_536);
        tokio::spawn(async move {
            let mut login_req = [0u8; EX_LOGIN_FRAME_BYTES];
            us_server.read_exact(&mut login_req).await.unwrap();
            us_server
                .write_all(&build_ex_login_ok_frame())
                .await
                .unwrap();

            let mut kline_req = [0u8; EX_KLINE2_FRAME_BYTES];
            if us_server.read_exact(&mut kline_req).await.is_ok() {
                us_server.write_all(US_AAPL_60M).await.unwrap();
            }
        });

        let us_120m = fetch_kline_from_stream(
            &mut us_client,
            "mock-ex:7727",
            &us,
            74,
            KlinePeriod::Min120,
            5,
            None,
            Adjust::None,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(us_120m.period, "120");
        assert_eq!(us_120m.bar_time_format, "datetime");
        assert_eq!(us_120m.timezone, "Asia/Shanghai");
        assert_eq!(us_120m.bars.len(), 5);
        assert!(us_120m.has_more);
        assert_eq!(
            us_120m.next_before_cursor.as_deref().map(str::len),
            Some(14)
        );

        // 3. CSI 930599 daily (cat=62)
        let (mut csi_client, mut csi_server) = tokio::io::duplex(65_536);
        tokio::spawn(async move {
            let mut login_req = [0u8; EX_LOGIN_FRAME_BYTES];
            csi_server.read_exact(&mut login_req).await.unwrap();
            csi_server
                .write_all(&build_ex_login_ok_frame())
                .await
                .unwrap();
            let mut kline_req = [0u8; EX_KLINE2_FRAME_BYTES];
            if csi_server.read_exact(&mut kline_req).await.is_ok() {
                csi_server.write_all(CSI_930599_DAILY).await.unwrap();
            }
        });
        let csi_page = fetch_kline_from_stream(
            &mut csi_client,
            "mock-ex:7727",
            &csi,
            62,
            KlinePeriod::Day,
            20,
            None,
            Adjust::None,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(csi_page.code, "930599.CSI");
        assert_eq!(csi_page.volume_unit, "手");
        assert_eq!(csi_page.bars.len(), 20);
        assert!(csi_page.has_more);
    }

    #[test]
    fn replays_captured_ex_tick_chart_and_history_transaction_fixtures() {
        const HK_TICK: &[u8] = include_bytes!("../tests/fixtures/ex-hk00700-tickchart.frame.bin");
        const US_TICK: &[u8] = include_bytes!("../tests/fixtures/ex-us-aapl-tickchart.frame.bin");
        const CSI_TICK: &[u8] =
            include_bytes!("../tests/fixtures/ex-csi-930599-tickchart.frame.bin");
        const HK_HIST_TICK: &[u8] =
            include_bytes!("../tests/fixtures/ex-hk00700-hist-tickchart.frame.bin");
        const US_HIST_TICK: &[u8] =
            include_bytes!("../tests/fixtures/ex-us-aapl-hist-tickchart.frame.bin");
        const CSI_HIST_TICK: &[u8] =
            include_bytes!("../tests/fixtures/ex-csi-930599-hist-tickchart.frame.bin");
        const HK_HIST_TX: &[u8] = include_bytes!("../tests/fixtures/ex-hk00700-hist-tx.frame.bin");
        const US_HIST_TX: &[u8] = include_bytes!("../tests/fixtures/ex-us-aapl-hist-tx.frame.bin");

        let d = NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();
        let req_tc = encode_ex_tick_chart_request(31, "00700").unwrap();
        assert_eq!(u16::from_le_bytes([req_tc[10], req_tc[11]]), 0x248b);
        let req_htc = encode_ex_history_tick_chart_request(d, 31, "00700").unwrap();
        assert_eq!(u16::from_le_bytes([req_htc[10], req_htc[11]]), 0x248c);
        let req_htx = encode_ex_history_transaction_request(d, 31, "00700", 2000).unwrap();
        assert_eq!(u16::from_le_bytes([req_htx[10], req_htx[11]]), 0x2412);

        let hk = decode_raw_ex_tick_chart_frame(HK_TICK).unwrap();
        assert_eq!(hk.category, 31);
        assert_eq!(hk.points.len(), 330);
        assert_eq!(hk.points[0].time, "09:31");
        assert!((hk.points[0].price - 342.2).abs() < 1e-2);
        assert_eq!(hk.points[329].time, "16:00");
        assert!((hk.points[329].price - 352.0).abs() < 1e-2);

        let us = decode_raw_ex_tick_chart_frame(US_TICK).unwrap();
        assert_eq!(us.category, 74);
        assert_eq!(us.points.len(), 1);
        assert_eq!(us.points[0].time, "22:31");

        let csi = decode_raw_ex_tick_chart_frame(CSI_TICK).unwrap();
        assert_eq!(csi.category, 62);
        assert_eq!(csi.points.len(), 240);
        assert!((csi.points[239].price - 7002.395).abs() < 1e-2);

        let hk_hist = decode_raw_ex_history_tick_chart_frame(HK_HIST_TICK).unwrap();
        assert_eq!(hk_hist.date, "2026-11-26");
        assert!((hk_hist.pre_close - 337.4).abs() < 1e-2);
        assert_eq!(hk_hist.points.len(), 330);

        let us_hist = decode_raw_ex_history_tick_chart_frame(US_HIST_TICK).unwrap();
        assert_eq!(us_hist.date, "2026-11-25");
        assert!((us_hist.pre_close - 354.07).abs() < 1e-2);
        assert_eq!(us_hist.points.len(), 390);
        assert_eq!(us_hist.points[0].time, "22:31");
        assert_eq!(us_hist.points[389].time, "05:00");

        // CSI 14:59 zero-price placeholder must carry forward previous valid price
        let csi_hist = decode_raw_ex_history_tick_chart_frame(CSI_HIST_TICK).unwrap();
        assert_eq!(csi_hist.points.len(), 240);
        assert!(csi_hist.points.iter().all(|p| p.price > 0.0));

        // HK historical ticks (side=512 -> Neutral=2, price = raw / 1000)
        let hk_tx = decode_raw_ex_history_transaction_frame(HK_HIST_TX).unwrap();
        assert_eq!(hk_tx.date, "2026-11-26");
        assert_eq!(hk_tx.ticks.len(), 120);
        assert!((hk_tx.ticks[0].price - 342.0).abs() < 1e-3);
        assert_eq!(hk_tx.ticks[0].side, 2);
        assert_eq!(hk_tx.ticks.last().unwrap().time, "16:08");

        // US historical ticks (0=BUY, 1=SELL, 2=NEUTRAL)
        let us_tx = decode_raw_ex_history_transaction_frame(US_HIST_TX).unwrap();
        assert_eq!(us_tx.date, "2026-11-25");
        assert_eq!(us_tx.ticks.len(), 1800);
        assert_eq!(us_tx.ticks[0].side, 0);
        assert_eq!(us_tx.ticks[1].side, 1);
        assert_eq!(us_tx.ticks[2].side, 2);
    }

    #[test]
    fn validates_extended_intraday_identity_and_converts_est_and_edt() {
        let frame = include_bytes!("../tests/fixtures/ex-us-aapl-hist-tx.frame.bin");
        let reply = decode_raw_ex_history_transaction_frame(frame).unwrap();
        assert_eq!(reply.code, "AAPL");
        assert!(validate_intraday_reply(74, reply.category, "AAPL", &reply.code).is_ok());
        assert!(validate_intraday_reply(74, reply.category, "MSFT", &reply.code).is_err());
        assert!(validate_intraday_reply(31, reply.category, "AAPL", &reply.code).is_err());
        assert!(validate_intraday_reply(74, reply.category, "2026-11-26", &reply.date).is_err());

        let winter = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        let summer = NaiveDate::from_ymd_opt(2026, 7, 10).unwrap();
        assert_eq!(us_exchange_time(winter, "22:31").as_deref(), Some("09:31"));
        assert_eq!(us_exchange_time(winter, "05:00").as_deref(), Some("16:00"));
        assert_eq!(us_exchange_time(summer, "21:31").as_deref(), Some("09:31"));
        assert_eq!(us_exchange_time(summer, "04:00").as_deref(), Some("16:00"));
    }

    #[tokio::test]
    #[ignore = "makes read-only TCP requests to live TDX Extended Market hosts"]
    async fn live_tdx_mac_ex_hk_us_csi_kline() {
        let cfg = MacExClientConfig::default();
        for (code, period) in [
            ("00700.HK", KlinePeriod::Day),
            ("00700.HK", KlinePeriod::Min5),
            ("AAPL.US", KlinePeriod::Day),
            ("930599.CSI", KlinePeriod::Day),
        ] {
            let inst = Instrument::lookup(code).unwrap();
            let page = fetch_kline(&inst, period, 30, None, Adjust::None, &cfg)
                .await
                .unwrap();
            assert!(!page.bars.is_empty(), "{code} {period:?} returned 0 bars");
            println!(
                "{code} ({}) -> {} bars via {:?}, latest={:?}, next={:?}",
                period.code(),
                page.bars.len(),
                page.host,
                page.latest_trading_date,
                page.next_before_cursor
            );
        }
    }
}
