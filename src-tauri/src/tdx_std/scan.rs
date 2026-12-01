use std::{collections::HashSet, time::Duration};

use encoding_rs::GBK;

use super::*;

const SECURITY_LIST: u16 = 0x044d;
const FINANCE_INFO: u16 = 0x0010;
const LIST_PAGE_SIZE: u32 = 500;
const SECURITY_RECORD_SIZE: usize = 37;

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
        .chunks_exact(SECURITY_RECORD_SIZE)
        .filter_map(|row| {
            let code = row.get(..6)?;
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
        if turnover && let Ok(Some(shares)) = self.float_shares(stock).await {
            for bar in &mut page.bars {
                bar.turnover_rate = turnover_rate(bar.volume, shares, period);
            }
        }
        Ok(page.bars)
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
