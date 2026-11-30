use chrono::{Datelike, Utc, Weekday};
use serde::Serialize;
use tauri::State;

use crate::{instrument::Instrument, tdx_mac, tdx_std};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AuctionRow {
    time: String,
    price: f64,
    matched: u32,
    unmatched: u32,
    side: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AuctionPage {
    source: &'static str,
    host: String,
    timezone: &'static str,
    exchange_date: String,
    start: &'static str,
    boundary: Option<&'static str>,
    end: &'static str,
    status: &'static str,
    opening_only: bool,
    rows: Vec<AuctionRow>,
}

pub(crate) fn parse_rows(
    payload: &[u8],
    header: usize,
    count: usize,
    mac: bool,
) -> Result<Vec<AuctionRow>, String> {
    let truncated = || "竞价明细响应不完整。".to_string();
    let end = count
        .checked_mul(16)
        .and_then(|n| header.checked_add(n))
        .ok_or_else(truncated)?;
    let records = payload.get(header..end).ok_or_else(truncated)?;
    let mut rows = Vec::with_capacity(count);
    for record in records.chunks_exact(16) {
        let read =
            |offset: usize| u32::from_le_bytes(record[offset..offset + 4].try_into().unwrap());
        let (seconds, price_offset) = if mac {
            (read(0) % 86400, 4)
        } else {
            (
                u32::from(u16::from_le_bytes([record[0], record[1]])) * 60 + u32::from(record[15]),
                2,
            )
        };
        let price = f64::from(f32::from_bits(read(price_offset)));
        if !price.is_finite() || price <= 0.0 || seconds >= 86400 || (!mac && record[15] >= 60) {
            continue;
        }
        let unmatched = read(price_offset + 8) as i32;
        rows.push(AuctionRow {
            time: format!(
                "{:02}:{:02}:{:02}",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            ),
            price,
            matched: read(price_offset + 4),
            unmatched: unmatched.unsigned_abs(),
            side: if unmatched < 0 {
                "sell"
            } else if unmatched > 0 {
                "buy"
            } else {
                "balanced"
            },
        });
    }
    rows.sort_by(|a, b| a.time.cmp(&b.time));
    Ok(rows)
}

pub(crate) struct AuctionRouter {
    pub std: tdx_std::TdxStdConfig,
    pub mac: tdx_mac::MacClientConfig,
}

#[tauri::command]
pub(crate) async fn auction_series(
    instrument_key: String,
    router: State<'_, AuctionRouter>,
) -> Result<AuctionPage, String> {
    let instrument = Instrument::lookup(&instrument_key)?;
    let (source, start, boundary, end, tz, mut rows, host) = match instrument.market.as_ref() {
        "SH" | "SZ" | "BJ" => {
            let market =
                tdx_mac::Market::from_code(&instrument.market).map_err(|e| e.to_string())?;
            let (rows, host) = tdx_std::fetch_auction(market, &instrument.symbol, &router.std)
                .await
                .map_err(|e| e.to_string())?;
            (
                "通达信标准 StockAuction",
                "09:15",
                Some("09:20"),
                "09:25",
                chrono_tz::Asia::Shanghai,
                rows,
                host,
            )
        }
        "HK" | "US" => {
            let hk = instrument.market == "HK";
            let (rows, host) =
                tdx_mac::fetch_auction(if hk { 3 } else { 4 }, &instrument.symbol, &router.mac)
                    .await
                    .map_err(|e| e.to_string())?;
            if hk {
                (
                    "通达信 MAC MACAuction",
                    "09:00",
                    Some("09:15"),
                    "09:22",
                    chrono_tz::Asia::Hong_Kong,
                    rows,
                    host,
                )
            } else {
                (
                    "通达信 MAC MACAuction",
                    "09:00",
                    None,
                    "09:30",
                    chrono_tz::America::New_York,
                    rows,
                    host,
                )
            }
        }
        _ => return Err(format!("{} 市场暂无集合竞价数据源。", instrument.market)),
    };
    let opening_only = instrument.market != "US";
    if opening_only {
        rows.retain(|row| {
            row.time
                .get(..5)
                .is_some_and(|minute| minute >= start && minute <= end)
        });
    }
    let now = Utc::now().with_timezone(&tz);
    let time = now.format("%H:%M").to_string();
    let status = if matches!(now.weekday(), Weekday::Sat | Weekday::Sun) || time.as_str() >= end {
        "closed"
    } else if time.as_str() >= start {
        "live"
    } else {
        "before"
    };
    Ok(AuctionPage {
        source,
        host,
        timezone: tz.name(),
        exchange_date: now.date_naive().to_string(),
        start,
        boundary,
        end,
        status,
        opening_only,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_standard_and_mac_records() {
        let mut standard = vec![1, 0];
        standard.extend(560u16.to_le_bytes());
        standard.extend(12.5f32.to_le_bytes());
        standard.extend(345u32.to_le_bytes());
        standard.extend((-90i32).to_le_bytes());
        standard.extend([0, 12]);
        let mut mac = vec![0; 36];
        mac.extend(33612u32.to_le_bytes());
        mac.extend(12.5f32.to_le_bytes());
        mac.extend(345u32.to_le_bytes());
        mac.extend((-90i32).to_le_bytes());
        let expected = AuctionRow {
            time: "09:20:12".into(),
            price: 12.5,
            matched: 345,
            unmatched: 90,
            side: "sell",
        };
        assert_eq!(
            parse_rows(&standard, 2, 1, false).unwrap(),
            std::slice::from_ref(&expected)
        );
        assert_eq!(parse_rows(&mac, 36, 1, true).unwrap(), [expected]);
        assert!(parse_rows(&mac, 36, 2, true).is_err());
    }

    #[tokio::test]
    #[ignore = "read-only checks against TDX standard and MAC main hosts"]
    async fn live_phase4c_auction_routes() {
        let std = tdx_std::TdxStdConfig::default();
        let mac = tdx_mac::MacClientConfig::default();
        let (cn, hk, us) = tokio::join!(
            tdx_std::fetch_auction(tdx_mac::Market::Sz, "002241", &std),
            tdx_mac::fetch_auction(3, "00700", &mac),
            tdx_mac::fetch_auction(4, "AAPL", &mac),
        );
        let mut failures = vec![];
        for (label, result) in [
            ("002241.SZ", cn.map_err(|e| e.to_string())),
            ("00700.HK", hk.map_err(|e| e.to_string())),
            ("AAPL.US", us.map_err(|e| e.to_string())),
        ] {
            match result {
                Ok((rows, host)) => println!(
                    "{label} {host}: {} rows, first {:?}, last {:?}",
                    rows.len(),
                    rows.first(),
                    rows.last()
                ),
                Err(reason) => failures.push(format!("{label}: {reason}")),
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
