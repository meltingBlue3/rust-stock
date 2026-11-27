use std::{
    collections::{BTreeMap, btree_map::Entry},
    future::Future,
    io::Read,
    time::{Duration, Instant},
};

use chrono::NaiveDateTime;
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
        KlineCutoff, KlinePeriod, MAX_DEEP_BARS, aggregate_bars_every_n, decode_tdx_date_num,
        detect_price_decimals, format_bar_time, next_before_cursor,
    },
    tdx_mac::{
        Adjust, DailyBar, DailyKLinePage, fill_volume_ratio, normalize_zero, probe_reachable_hosts,
        round_ties_even,
    },
};

pub const SOURCE_ID: &str = "tdx-mac-ex";
pub const SOURCE_LABEL: &str = "通达信扩展行情";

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
const KMSG_EXKLINE2: u16 = 0x2489;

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

    if raw_count == 0 {
        return Ok(ExKLine2Reply {
            category,
            name,
            period,
            times,
            start,
            bars: Vec::new(),
        });
    }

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

    let final_series: Vec<(NaiveDateTime, DailyBar)> = if agg_factor > 1 {
        let raw_bars: Vec<DailyBar> = converted.iter().map(|(_, b)| b.clone()).collect();
        let agg_bars = aggregate_bars_every_n(&raw_bars, agg_factor, price_decimals);
        converted
            .chunks(agg_factor)
            .zip(agg_bars)
            .map(|(chunk, bar)| (chunk[chunk.len() - 1].0, bar))
            .collect()
    } else {
        converted
    };

    let mut matching: Vec<(NaiveDateTime, DailyBar)> = final_series
        .into_iter()
        .filter(|(dt, _)| before.is_none_or(|cut| cut.matches_datetime(*dt)))
        .collect();

    let total_matching = matching.len();
    let has_more = if total_matching > effective_limit {
        true
    } else {
        !server_exhausted && total_matching > 0
    };
    if total_matching > effective_limit {
        matching = matching.split_off(total_matching - effective_limit);
    }

    let oldest_dt = matching.first().map(|(dt, _)| *dt);
    let latest_dt = matching.last().map(|(dt, _)| *dt);
    let mut bars: Vec<DailyBar> = matching.into_iter().map(|(_, b)| b).collect();
    if agg_factor == 1 {
        fill_volume_ratio(&mut bars);
    }

    let next_cursor = if has_more {
        oldest_dt.and_then(|dt| next_before_cursor(dt, period))
    } else {
        None
    };

    let name = if !instrument.name.is_empty() {
        instrument.name.to_string()
    } else {
        reply_name
    };
    // TDX Ex encodes US minute bar timestamps in Beijing time (`Asia/Shanghai`).
    let timezone = if instrument.market == "US" && period.is_minute() {
        "Asia/Shanghai".to_string()
    } else {
        instrument.timezone.to_string()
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
        timezone,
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
