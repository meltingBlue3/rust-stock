use std::{collections::HashSet, time::Duration};

use encoding_rs::GBK;

use super::*;

const SECURITY_LIST: u16 = 0x044d;
const FINANCE_INFO: u16 = 0x0010;
const HEARTBEAT: u16 = 0x0004;
const HISTORY_TRANSACTION: u16 = 0x0fb5;
const LIST_PAGE_SIZE: u32 = 500;
const SECURITY_RECORD_SIZE: usize = 37;

#[derive(Clone, Copy, Debug, PartialEq)]
struct OpeningTrade {
    price: f64,
    lots: f64,
}

fn historical_opening_page(
    payload: &[u8],
    symbol: &str,
) -> Result<(usize, Option<OpeningTrade>), TdxStdError> {
    let mut pos = 0;
    let count = usize::from(read_u16_le(payload, &mut pos)?);
    if count == 0 {
        return Ok((0, None));
    }
    // The four bytes after the count are reserved in 0x0fb5. The first price on a page is absolute.
    pos = 6;
    let minutes = read_u16_le(payload, &mut pos)?;
    if minutes >= 24 * 60 {
        return Err(TdxStdError::InvalidRecord);
    }
    let price = decode_var_price(payload, &mut pos)? as f64 / base_unit(symbol);
    let lots = decode_var_price(payload, &mut pos)?.max(0) as f64;
    decode_var_price(payload, &mut pos)?; // Direction.
    decode_var_price(payload, &mut pos)?; // Reserved field.
    Ok((count, Some(OpeningTrade { price, lots })))
}

fn add_minute_open(
    bars: &mut Vec<DailyBar>,
    next: &mut DailyBar,
    time: String,
    trade: OpeningTrade,
) {
    let OpeningTrade { price, lots } = trade;
    let previous = next.change_value.map(|change| next.close - change);
    let mut opening = DailyBar {
        trading_date: time,
        open: price,
        high: price,
        low: price,
        close: price,
        volume: lots,
        amount: round_ties_even(lots * price * 100.0, 2),
        turnover_rate: None,
        change_value: None,
        change_percent: None,
        amplitude: None,
        volume_ratio: None,
    };
    let update_change = |bar: &mut DailyBar, prior: f64| {
        bar.change_value = Some(round_ties_even(bar.close - prior, 2));
        bar.change_percent = Some(round_ties_even((bar.close / prior - 1.0) * 100.0, 2));
        bar.amplitude = Some(round_ties_even((bar.high - bar.low) / prior * 100.0, 2));
    };
    if let Some(previous) = previous.filter(|p| *p > 0.0) {
        update_change(&mut opening, previous);
    }
    update_change(next, price);
    bars.push(opening);
}

fn turnover_rate(
    volume: f64,
    float_shares_in_ten_thousands: f64,
    period: KlinePeriod,
) -> Option<f64> {
    // Standard daily bars report shares. Weekly bars report lots.
    let shares_per_unit = if period == KlinePeriod::Week {
        100.0
    } else {
        1.0
    };
    let rate = (volume * shares_per_unit / float_shares_in_ten_thousands).round() / 100.0;
    (rate > 0.0 && rate <= 1000.0).then_some(rate)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Stock {
    pub market: Market,
    pub code: String,
    pub name: String,
}

use serde::Serialize;

impl Stock {
    pub fn board(&self) -> Option<&'static str> {
        let prefix = self.code.get(..3)?;
        match (self.market, prefix) {
            (Market::Sh, "600" | "601" | "603" | "605")
            | (Market::Sz, "000" | "001" | "002" | "003") => Some("main"),
            (Market::Sh, "688" | "689") => Some("star"),
            (Market::Sz, "300" | "301" | "302") => Some("gem"),
            (Market::Bj, _) if matches!(self.code.get(..2), Some("43" | "83" | "87" | "92")) => {
                Some("bj")
            }
            _ => None,
        }
    }
}

fn list_request(market: Market, start: u32) -> [u8; 26] {
    let mut frame = [0u8; 26];
    frame[0] = 0x0c;
    frame[1..5].copy_from_slice(&next_seq_id().to_le_bytes());
    frame[5] = 1;
    frame[6..8].copy_from_slice(&16u16.to_le_bytes());
    frame[8..10].copy_from_slice(&16u16.to_le_bytes());
    frame[10..12].copy_from_slice(&SECURITY_LIST.to_le_bytes());
    frame[12..14].copy_from_slice(&market.code_u16().to_le_bytes());
    frame[14..18].copy_from_slice(&start.to_le_bytes());
    frame[18..22].copy_from_slice(&LIST_PAGE_SIZE.to_le_bytes());
    frame
}

fn read_list(payload: &[u8], market: Market) -> Result<(u32, Vec<Stock>), TdxStdError> {
    let mut pos = 0;
    let count = u32::from(read_u16_le(payload, &mut pos)?);
    let data = payload
        .get(2..2 + count as usize * SECURITY_RECORD_SIZE)
        .ok_or_else(|| TdxStdError::Truncated("证券列表".into()))?;
    let list = data
        .as_chunks::<SECURITY_RECORD_SIZE>()
        .0
        .iter()
        .filter_map(|row| {
            let code = &row[..6];
            if !code.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let code = std::str::from_utf8(code).ok()?.to_owned();
            let name = GBK
                .decode(&row[8..24])
                .0
                .trim_matches(char::from(0))
                .trim()
                .to_owned();
            let stock = Stock {
                market,
                name: if name.is_empty() { code.clone() } else { name },
                code,
            };
            stock.board()?;
            Some(stock)
        })
        .collect();
    Ok((count, list))
}

pub(crate) struct Session {
    stream: TcpStream,
    host: String,
    io_timeout: Duration,
}

impl Session {
    pub async fn connect(config: &TdxStdConfig) -> Result<Self, TdxStdError> {
        let (stream, host) = run_std_on_candidates(config, |mut stream, _| async {
            handshake_hello1(&mut stream).await?;
            Ok(stream)
        })
        .await?;
        Ok(Self {
            stream,
            host,
            io_timeout: config.io_timeout,
        })
    }

    async fn exchange(&mut self, frame: &[u8], method: u16) -> Result<Vec<u8>, TdxStdError> {
        timeout(
            self.io_timeout,
            exchange_frame(&mut self.stream, frame, method),
        )
        .await
        .map_err(|_| TdxStdError::Timeout)?
    }

    pub async fn stocks(&mut self, market: Market) -> Result<Vec<Stock>, TdxStdError> {
        let mut stocks = Vec::new();
        let mut seen = HashSet::new();
        let mut start = 0;
        loop {
            let payload = self
                .exchange(&list_request(market, start), SECURITY_LIST)
                .await?;
            let (count, page) = read_list(&payload, market)?;
            stocks.extend(
                page.into_iter()
                    .filter(|stock| seen.insert(stock.code.clone())),
            );
            if count < LIST_PAGE_SIZE {
                return Ok(stocks);
            }
            start += count;
            if start > 50_000 {
                return Err(TdxStdError::DuplicatePage {
                    start: start as u16,
                });
            }
        }
    }

    pub async fn bars(
        &mut self,
        stock: &Stock,
        period: KlinePeriod,
        limit: usize,
        before: Option<KlineCutoff>,
        turnover: bool,
    ) -> Result<Vec<DailyBar>, TdxStdError> {
        let adjust = if crate::instrument::is_on_exchange_fund_code(&stock.code) {
            Adjust::None
        } else {
            Adjust::Qfq
        };
        let key = format!("{}:stock:{}", stock.market.suffix(), stock.code);
        let mut page = read_kline_from_stream(
            &mut self.stream,
            &self.host,
            stock.market,
            &stock.code,
            key,
            &stock.name,
            period,
            limit,
            before,
            adjust,
            adjust,
            self.io_timeout,
        )
        .await?;
        if period == KlinePeriod::Min1 {
            page.bars = self.with_minute_opens(stock, page.bars).await?;
        }
        if turnover && let Ok(Some(shares)) = self.float_shares(stock).await {
            for bar in &mut page.bars {
                bar.turnover_rate = turnover_rate(bar.volume, shares, period);
            }
        }
        Ok(page.bars)
    }

    async fn with_minute_opens(
        &mut self,
        stock: &Stock,
        bars: Vec<DailyBar>,
    ) -> Result<Vec<DailyBar>, TdxStdError> {
        let mut completed: Vec<DailyBar> = Vec::with_capacity(bars.len());
        let mut server_day = None;
        for mut bar in bars {
            if let Some(day) = bar.trading_date.strip_suffix(" 09:31") {
                let time = format!("{day} 09:30");
                if completed
                    .last()
                    .is_none_or(|prior| prior.trading_date != time)
                {
                    let day = NaiveDate::parse_from_str(day, "%Y-%m-%d")
                        .map_err(|_| TdxStdError::InvalidRecord)?;
                    let server_day = match server_day {
                        Some(day) => day,
                        None => *server_day.insert(self.server_day().await?),
                    };
                    let historical = (day != server_day).then_some(day);
                    if let Some(trade) = self.first_trade(stock, historical).await? {
                        add_minute_open(&mut completed, &mut bar, time, trade);
                    }
                }
            }
            completed.push(bar);
        }
        Ok(completed)
    }

    async fn server_day(&mut self) -> Result<NaiveDate, TdxStdError> {
        let mut request = [0x0c, 0, 0, 0, 0, 1, 2, 0, 2, 0, 4, 0];
        request[1..5].copy_from_slice(&next_seq_id().to_le_bytes());
        let payload = self.exchange(&request, HEARTBEAT).await?;
        let packed = payload.get(6..10).ok_or(TdxStdError::InvalidRecord)?;
        let day = u32::from_le_bytes(packed.try_into().unwrap());
        NaiveDate::from_ymd_opt((day / 10_000) as i32, day / 100 % 100, day % 100)
            .ok_or(TdxStdError::InvalidRecord)
    }

    async fn first_trade(
        &mut self,
        stock: &Stock,
        historical: Option<NaiveDate>,
    ) -> Result<Option<OpeningTrade>, TdxStdError> {
        let mut oldest = None;
        let mut start = 0u16;
        loop {
            let (count, first) = if let Some(date) = historical {
                let mut request = encode_history_transaction_trans_request(
                    next_seq_id(),
                    date,
                    stock.market,
                    &stock.code,
                    start,
                    STD_TX_PAGE_SIZE,
                )?;
                // Both historical transaction methods use the same request layout.
                request[10..12].copy_from_slice(&HISTORY_TRANSACTION.to_le_bytes());
                let payload = self.exchange(&request, HISTORY_TRANSACTION).await?;
                historical_opening_page(&payload, &stock.code)?
            } else {
                let request = encode_transaction_data_request(
                    next_seq_id(),
                    stock.market,
                    &stock.code,
                    start,
                    STD_TX_PAGE_SIZE,
                )?;
                let payload = self.exchange(&request, KMSG_TRANSACTIONDATA).await?;
                let trades = parse_transaction_data_payload(&payload, &stock.code)?;
                (
                    trades.len(),
                    trades.first().map(|trade| OpeningTrade {
                        price: trade.price,
                        lots: trade.volume as f64,
                    }),
                )
            };
            if first.is_some() {
                oldest = first;
            }
            if count < usize::from(STD_TX_PAGE_SIZE) {
                return Ok(oldest.filter(|trade| trade.price > 0.0));
            }
            start = start
                .checked_add(STD_TX_PAGE_SIZE)
                .ok_or(TdxStdError::DuplicatePage { start })?;
        }
    }

    async fn float_shares(&mut self, stock: &Stock) -> Result<Option<f64>, TdxStdError> {
        let mut frame = [0u8; 21];
        frame[0] = 0x0c;
        frame[1..5].copy_from_slice(&next_seq_id().to_le_bytes());
        frame[6..8].copy_from_slice(&11u16.to_le_bytes());
        frame[8..10].copy_from_slice(&11u16.to_le_bytes());
        frame[10..12].copy_from_slice(&FINANCE_INFO.to_le_bytes());
        frame[12..14].copy_from_slice(&1u16.to_le_bytes());
        frame[14] = stock.market as u8;
        frame[15..21].copy_from_slice(stock.code.as_bytes());
        let body = self.exchange(&frame, FINANCE_INFO).await?;
        if body.get(2) != Some(&(stock.market as u8))
            || body.get(3..9) != Some(stock.code.as_bytes())
        {
            return Ok(None);
        }
        let mut pos = 9;
        Ok(read_f32_le(&body, &mut pos)
            .ok()
            .filter(|n| n.is_finite() && *n > 0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tdx_std::tests::{build_frame, encode_var_price};

    #[tokio::test]
    async fn rebuilds_missing_minute_opens_with_legacy_tick_methods() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut session = Session {
            stream: TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap(),
            host: "fixture".into(),
            io_timeout: Duration::from_secs(2),
        };
        let (mut socket, _) = listener.accept().await.unwrap();
        let server = tokio::spawn(async move {
            let mut heartbeat = [0; 12];
            socket.read_exact(&mut heartbeat).await.unwrap();
            assert_eq!(&heartbeat[10..12], &HEARTBEAT.to_le_bytes());
            let mut payload = vec![0; 6];
            payload.extend(20261130u32.to_le_bytes());
            socket
                .write_all(&build_frame(HEARTBEAT, &payload, false))
                .await
                .unwrap();

            for (start, count, minutes, price, lots) in
                [(0, 600, 640, 1400, 5), (600, 1, 570, 1234, 100)]
            {
                let mut request = [0; 28];
                socket.read_exact(&mut request).await.unwrap();
                assert_eq!(&request[10..12], &0x0fb5u16.to_le_bytes());
                assert_eq!(&request[12..16], &20261127u32.to_le_bytes());
                assert_eq!(&request[18..24], b"600000");
                assert_eq!(&request[24..26], &(start as u16).to_le_bytes());
                let mut payload = (count as u16).to_le_bytes().to_vec();
                payload.extend(12.3f32.to_le_bytes()); // The 0x0fb5 legacy Go fixture's reserved bytes.
                for i in 0..count {
                    payload.extend((minutes as u16).to_le_bytes());
                    for field in [if i == 0 { price } else { 0 }, lots, 2, 7] {
                        payload.extend(encode_var_price(field));
                    }
                }
                socket
                    .write_all(&build_frame(HISTORY_TRANSACTION, &payload, false))
                    .await
                    .unwrap();
            }

            let mut request = [0; 24];
            socket.read_exact(&mut request).await.unwrap();
            assert_eq!(&request[10..12], &KMSG_TRANSACTIONDATA.to_le_bytes());
            let mut payload = 1u16.to_le_bytes().to_vec();
            payload.extend(570u16.to_le_bytes());
            for field in [1300, 50, 1, 2, 0] {
                payload.extend(encode_var_price(field));
            }
            socket
                .write_all(&build_frame(KMSG_TRANSACTIONDATA, &payload, false))
                .await
                .unwrap();
        });
        let stock = Stock {
            market: Market::Sh,
            code: "600000".into(),
            name: "浦发银行".into(),
        };
        let bars = [
            "2026-11-26 09:30",
            "2026-11-26 09:31",
            "2026-11-27 09:31",
            "2026-11-30 09:31",
        ]
        .into_iter()
        .map(|time| DailyBar {
            trading_date: time.into(),
            open: 12.5,
            high: 13.5,
            low: 12.5,
            close: 13.0,
            volume: 100.0,
            amount: 130_000.0,
            turnover_rate: None,
            change_value: Some(1.0),
            change_percent: None,
            amplitude: None,
            volume_ratio: None,
        })
        .collect();
        let bars = session.with_minute_opens(&stock, bars).await.unwrap();
        server.await.unwrap();
        assert_eq!(bars.len(), 6);
        assert_eq!(bars[0].trading_date, "2026-11-26 09:30");
        assert_eq!(bars[2].trading_date, "2026-11-27 09:30");
        assert_eq!(
            (bars[2].close, bars[2].volume, bars[2].amount),
            (12.34, 100.0, 123_400.0)
        );
        assert_eq!(bars[3].change_value, Some(0.66));
        assert_eq!(bars[4].trading_date, "2026-11-30 09:30");
        assert_eq!(
            (bars[4].close, bars[4].volume, bars[4].amount),
            (13.0, 50.0, 65_000.0)
        );
    }

    #[test]
    fn turnover_normalizes_daily_shares_and_weekly_lots() {
        assert_eq!(
            turnover_rate(4_775_406.0, 125_008.156_25, KlinePeriod::Day),
            Some(0.38)
        );
        assert_eq!(
            turnover_rate(218_791.0, 125_008.156_25, KlinePeriod::Week),
            Some(1.75)
        );
    }

    #[test]
    fn list_decodes_gbk_and_excludes_funds() {
        let mut body = 2u16.to_le_bytes().to_vec();
        for (code, name) in [(b"600519", "贵州茅台"), (b"510300", "沪深300ETF")] {
            let mut row = [0; SECURITY_RECORD_SIZE];
            row[..6].copy_from_slice(code);
            let (encoded, _, _) = GBK.encode(name);
            row[8..8 + encoded.len()].copy_from_slice(&encoded);
            body.extend(row);
        }
        let (count, stocks) = read_list(&body, Market::Sh).unwrap();
        assert_eq!(count, 2);
        assert_eq!(stocks.len(), 1);
        assert_eq!(stocks[0].name, "贵州茅台");
        assert!(read_list(&body[..30], Market::Sh).is_err());
    }
}
