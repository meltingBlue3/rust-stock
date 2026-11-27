use std::path::PathBuf;

use rusqlite::Connection;
use serde::Serialize;
use tauri::State;

use crate::{
    instrument::{Instrument, SAMPLE},
    tdx_mac::{self, Adjust, DailyKLinePage, MacClientConfig, Market},
    tencent::{self, Quote},
    watchlist::{self, WatchItem},
};

pub(crate) struct AppState {
    pub database_path: PathBuf,
    pub quote_client: reqwest::Client,
    pub mac_config: MacClientConfig,
}

#[derive(Serialize)]
pub(crate) struct Workspace {
    instrument: Instrument,
    watchlist: Vec<WatchItem>,
}

#[derive(Serialize)]
pub(crate) struct FollowResult {
    quote: Quote,
    watchlist: Vec<WatchItem>,
}

async fn with_database<T: Send + 'static>(
    path: PathBuf,
    operation: impl FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut connection = watchlist::open(&path)?;
        operation(&mut connection)
    })
    .await
    .map_err(|error| format!("本地数据库任务失败（{error}）。"))?
    .map_err(|error| format!("无法读写本地数据库（{error:#}）。"))
}

fn resolve_daily_kline_params<'a>(
    input: &str,
    adjust: Option<Adjust>,
    limit: Option<usize>,
    before: Option<&'a str>,
) -> Result<(Instrument, Market, Adjust, usize, Option<&'a str>), String> {
    let instrument = Instrument::lookup(input)?;
    let market = Market::from_code(instrument.market).map_err(|error| error.to_string())?;
    let effective_adjust = adjust.unwrap_or(Adjust::Qfq);
    let cutoff = before.map(str::trim).filter(|value| !value.is_empty());
    let effective_limit = match cutoff {
        Some(_) => limit.unwrap_or(tdx_mac::DEFAULT_PAGE_LIMIT),
        None => limit.unwrap_or(tdx_mac::DEFAULT_INITIAL_LIMIT),
    };
    Ok((
        instrument,
        market,
        effective_adjust,
        effective_limit,
        cutoff,
    ))
}

pub(crate) async fn fetch_daily_kline_page(
    input: &str,
    adjust: Option<Adjust>,
    limit: Option<usize>,
    before: Option<&str>,
    mac_config: &MacClientConfig,
) -> Result<DailyKLinePage, String> {
    let (instrument, market, effective_adjust, effective_limit, cutoff) =
        resolve_daily_kline_params(input, adjust, limit, before)?;

    let mut page = match cutoff {
        Some(before_date) => tdx_mac::fetch_daily_kline_before(
            market,
            instrument.symbol,
            effective_limit,
            before_date,
            effective_adjust,
            mac_config,
        )
        .await
        .map_err(|error| error.to_string())?,
        None => tdx_mac::fetch_daily_kline(
            market,
            instrument.symbol,
            effective_limit,
            effective_adjust,
            mac_config,
        )
        .await
        .map_err(|error| error.to_string())?,
    };

    if page.name.is_empty() {
        page.name = instrument.name.to_string();
    }
    Ok(page)
}

#[cfg(test)]
async fn fetch_daily_kline_page_with_connector<C, Fut, S>(
    input: &str,
    adjust: Option<Adjust>,
    limit: Option<usize>,
    before: Option<&str>,
    mac_config: &MacClientConfig,
    connect: C,
) -> Result<DailyKLinePage, String>
where
    C: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<S, tdx_mac::MacError>>,
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (instrument, market, effective_adjust, effective_limit, cutoff) =
        resolve_daily_kline_params(input, adjust, limit, before)?;
    let mut page = tdx_mac::fetch_daily_kline_with_connector(
        market,
        instrument.symbol,
        effective_limit,
        cutoff,
        effective_adjust,
        mac_config,
        connect,
    )
    .await
    .map_err(|error| error.to_string())?;
    if page.name.is_empty() {
        page.name = instrument.name.to_string();
    }
    Ok(page)
}

#[tauri::command]
pub(crate) async fn open_workspace(state: State<'_, AppState>) -> Result<Workspace, String> {
    let watchlist = with_database(state.database_path.clone(), |connection| {
        watchlist::list(connection)
    })
    .await?;
    Ok(Workspace {
        instrument: SAMPLE,
        watchlist,
    })
}

#[tauri::command]
pub(crate) async fn quote_stock(
    input: String,
    state: State<'_, AppState>,
) -> Result<Quote, String> {
    tencent::fetch(&state.quote_client, Instrument::lookup(&input)?).await
}

#[tauri::command]
pub(crate) async fn daily_kline(
    input: String,
    adjust: Option<Adjust>,
    limit: Option<usize>,
    before: Option<String>,
    state: State<'_, AppState>,
) -> Result<DailyKLinePage, String> {
    fetch_daily_kline_page(&input, adjust, limit, before.as_deref(), &state.mac_config).await
}

#[tauri::command]
pub(crate) async fn follow_stock(
    input: String,
    state: State<'_, AppState>,
) -> Result<FollowResult, String> {
    let instrument = Instrument::lookup(&input)?;
    let quote = tencent::fetch(&state.quote_client, instrument).await?;
    let name = quote.name.clone();
    let watchlist = with_database(state.database_path.clone(), move |connection| {
        watchlist::update(connection, |tx| watchlist::add(tx, instrument, &name))
    })
    .await?;
    Ok(FollowResult { quote, watchlist })
}

#[tauri::command]
pub(crate) async fn unfollow_stock(
    input: String,
    state: State<'_, AppState>,
) -> Result<Vec<WatchItem>, String> {
    let instrument = Instrument::lookup(&input)?;
    with_database(state.database_path.clone(), move |connection| {
        watchlist::update(connection, |tx| watchlist::remove(tx, instrument))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

    use super::*;

    const QFQ_START0_FRAME: &[u8] =
        include_bytes!("../tests/fixtures/mac-sz002241-daily-qfq-start0.frame.bin");
    const QFQ_START699_FRAME: &[u8] =
        include_bytes!("../tests/fixtures/mac-sz002241-daily-qfq-start699.frame.bin");
    const NONE_START699_FRAME: &[u8] =
        include_bytes!("../tests/fixtures/mac-sz002241-daily-none-start699.frame.bin");

    fn build_empty_mac_frame(start: u32) -> Vec<u8> {
        let mut payload = vec![0u8; 33];
        payload[0..2].copy_from_slice(&0u16.to_le_bytes()); // SZ
        payload[2..8].copy_from_slice(b"002241");
        payload[24] = 4; // Daily
        payload[27..29].copy_from_slice(&0u16.to_le_bytes()); // raw_count = 0
        payload[29..33].copy_from_slice(&start.to_le_bytes());

        let mut frame = vec![0u8; 16 + payload.len()];
        frame[10..12].copy_from_slice(&0x122eu16.to_le_bytes());
        let len = payload.len() as u16;
        frame[12..14].copy_from_slice(&len.to_le_bytes());
        frame[14..16].copy_from_slice(&len.to_le_bytes());
        frame[16..].copy_from_slice(&payload);
        frame
    }

    fn spawn_fixture_mac_stream() -> DuplexStream {
        let (client, mut server) = tokio::io::duplex(65_536);
        tokio::spawn(async move {
            let mut req = [0u8; 58];
            while server.read_exact(&mut req).await.is_ok() {
                let start = u32::from_le_bytes([req[40], req[41], req[42], req[43]]);
                let adjust = u16::from_le_bytes([req[46], req[47]]);
                let response: Vec<u8> = match (adjust, start) {
                    (1, 0) => QFQ_START0_FRAME.to_vec(),
                    (1, 699) => QFQ_START699_FRAME.to_vec(),
                    (0, 699) => NONE_START699_FRAME.to_vec(),
                    _ => build_empty_mac_frame(start),
                };
                if server.write_all(&response).await.is_err() {
                    break;
                }
            }
        });
        client
    }

    #[tokio::test]
    async fn daily_kline_command_serves_recent_and_earlier_pages_and_exhaustion() {
        let mock_host = "mock-tdx-mac:7709".to_string();
        let config = MacClientConfig {
            hosts: vec![mock_host.clone()],
            probe_timeout: Duration::from_secs(1),
            io_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_secs(3),
        };

        // Initial page via alias lookup with blank `before` string treated as recent page.
        let page1 = fetch_daily_kline_page_with_connector(
            "gegf",
            None,
            None,
            Some("   "),
            &config,
            |_addr| async move { Ok(spawn_fixture_mac_stream()) },
        )
        .await
        .unwrap();
        assert_eq!(page1.code, "002241.SZ");
        assert_eq!(page1.name, "歌尔股份");
        assert_eq!(page1.source, "tdx-mac");
        assert_eq!(page1.source_label, "通达信 MAC");
        assert_eq!(page1.host.as_deref(), Some(mock_host.as_str()));
        assert_eq!(page1.period, "101");
        assert_eq!(page1.requested_adjust, Adjust::Qfq);
        assert_eq!(page1.actual_adjust, Adjust::Qfq);
        assert_eq!(page1.bars.len(), 800);
        assert_eq!(page1.oldest_trading_date.as_deref(), Some("2023-08-08"));
        assert_eq!(page1.latest_trading_date.as_deref(), Some("2026-11-26"));
        assert_eq!(page1.next_before_date.as_deref(), Some("2023-08-07"));
        assert!(page1.has_more);

        // Verify JSON wire format expected by the React frontend.
        let json = serde_json::to_value(&page1).unwrap();
        assert_eq!(json["sourceLabel"], "通达信 MAC");
        assert_eq!(json["requestedAdjust"], "qfq");
        assert_eq!(json["actualAdjust"], "qfq");
        assert_eq!(json["nextBeforeDate"], "2023-08-07");
        assert_eq!(json["hasMore"], true);
        assert_eq!(json["bars"][799]["tradingDate"], "2026-11-26");

        // Second page using next_before_date from page1.
        let page2 = fetch_daily_kline_page_with_connector(
            "002241.SZ",
            Some(Adjust::Qfq),
            None,
            page1.next_before_date.as_deref(),
            &config,
            |_addr| async move { Ok(spawn_fixture_mac_stream()) },
        )
        .await
        .unwrap();
        assert_eq!(page2.bars.len(), 400);
        assert_eq!(page2.oldest_trading_date.as_deref(), Some("2021-12-14"));
        assert_eq!(page2.latest_trading_date.as_deref(), Some("2023-08-07"));
        assert!(page2.has_more);
        assert!(page2.bars.last().unwrap().trading_date < page1.bars.first().unwrap().trading_date);

        // Cutoff older than all available fixture bars resolves cleanly to exhausted empty page.
        let exhausted = fetch_daily_kline_page_with_connector(
            "sz002241",
            Some(Adjust::Qfq),
            Some(400),
            Some("2020-01-01"),
            &config,
            |_addr| async move { Ok(spawn_fixture_mac_stream()) },
        )
        .await
        .unwrap();
        assert_eq!(exhausted.code, "002241.SZ");
        assert_eq!(exhausted.name, "歌尔股份");
        assert!(exhausted.bars.is_empty());
        assert!(!exhausted.has_more);
        assert_eq!(exhausted.next_before_date, None);
    }

    #[tokio::test]
    async fn daily_kline_command_validates_instrument_and_parameters() {
        let config = MacClientConfig::default();

        let unknown = fetch_daily_kline_page("600519.SH", None, None, None, &config)
            .await
            .unwrap_err();
        assert!(unknown.contains("002241.SZ"));

        let bad_date = fetch_daily_kline_page("002241", None, None, Some("not-a-date"), &config)
            .await
            .unwrap_err();
        assert!(bad_date.contains("无效的截止日期"));

        let zero_limit = fetch_daily_kline_page("002241", None, Some(0), None, &config)
            .await
            .unwrap_err();
        assert!(zero_limit.contains("大于 0"));
    }
}
