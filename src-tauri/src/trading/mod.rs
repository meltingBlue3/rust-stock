pub(crate) mod import;
pub(crate) mod plans;

use std::path::PathBuf;

use anyhow::{Result, ensure};
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use futures_util::{StreamExt, stream};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::{
    alerts::{MarketSessionKind, beijing_now, beijing_offset},
    commands::AppState,
    instrument::Instrument,
    kline::{KlineCutoff, KlinePeriod},
    kline_router::KlineRouter,
    tdx_mac::Adjust,
    tencent_kline,
    watchlist::with_database,
};

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Direction {
    Buy,
    Sell,
}

impl Direction {
    fn as_str(self) -> &'static str {
        match self {
            Direction::Buy => "buy",
            Direction::Sell => "sell",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Trade {
    id: Option<i64>,
    instrument_key: String,
    direction: Direction,
    price: f64,
    quantity: i64,
    fee: f64,
    trading_time: NaiveDateTime,
    stop_loss: f64,
    take_profit: f64,
    reason: String,
    notes: String,
    #[serde(default)]
    execution_id: String,
}

impl Trade {
    fn validate(&mut self) -> Result<()> {
        let stock = Instrument::lookup(&self.instrument_key).map_err(anyhow::Error::msg)?;
        self.instrument_key = stock.storage_key();
        ensure!(
            self.price > 0.0
                && self.quantity > 0
                && self.quantity <= 9_007_199_254_740_991
                && [self.price, self.fee, self.stop_loss, self.take_profit]
                    .iter()
                    .all(|v| v.is_finite() && *v >= 0.0)
                && (self.price * self.quantity as f64).is_finite(),
            "成交价格、数量、费用或止盈止损价无效。"
        );
        self.trading_time = self.trading_time.date().and_time(
            chrono::Timelike::with_nanosecond(&self.trading_time.time(), 0)
                .expect("valid whole second"),
        );
        Ok(())
    }

    fn settlement_date(&self) -> Result<NaiveDate> {
        let instrument = Instrument::lookup(&self.instrument_key).map_err(anyhow::Error::msg)?;
        let entered = self
            .trading_time
            .and_local_timezone(beijing_offset())
            .single()
            .ok_or_else(|| anyhow::anyhow!("交易时间超出支持范围。"))?;
        Ok(instrument.timezone.parse::<chrono_tz::Tz>().map_or_else(
            |_| entered.date_naive(),
            |zone| entered.with_timezone(&zone).date_naive(),
        ))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TradeRow {
    #[serde(flatten)]
    input: Trade,
    instrument: Instrument,
    close_price: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Journal {
    records: Vec<TradeRow>,
    receipt: Option<import::Receipt>,
    today: NaiveDate,
}

fn insert(conn: &Connection, trade: &Trade) -> Result<()> {
    conn.execute(
        "INSERT INTO trading_records(instrument_key,direction,price,quantity,fee,trading_time,stop_loss,take_profit,reason,notes,execution_id,settlement_date)
         VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
        params![trade.instrument_key, trade.direction.as_str(), trade.price, trade.quantity, trade.fee, trade.trading_time,
            trade.stop_loss, trade.take_profit, trade.reason, trade.notes, trade.execution_id, trade.settlement_date()?],
    )?;
    Ok(())
}

fn read(conn: &Connection, today: NaiveDate) -> Result<Journal> {
    let mut stmt = conn.prepare(
        "SELECT id,instrument_key,direction,price,quantity,fee,trading_time,stop_loss,take_profit,reason,notes,execution_id,close_price
         FROM trading_records WHERE removed_at IS NULL ORDER BY trading_time,id",
    )?;
    let records = stmt
        .query_map([], |row| {
            let key: String = row.get(1)?;
            let instrument = Instrument::lookup(&key).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    1,
                    rusqlite::types::Type::Text,
                    error.into(),
                )
            })?;
            Ok(TradeRow {
                input: Trade {
                    id: row.get(0)?,
                    instrument_key: key,
                    direction: if row.get::<_, String>(2)? == "buy" {
                        Direction::Buy
                    } else {
                        Direction::Sell
                    },
                    price: row.get(3)?,
                    quantity: row.get(4)?,
                    fee: row.get(5)?,
                    trading_time: row.get(6)?,
                    stop_loss: row.get(7)?,
                    take_profit: row.get(8)?,
                    reason: row.get(9)?,
                    notes: row.get(10)?,
                    execution_id: row.get(11)?,
                },
                instrument,
                close_price: row.get(12)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let receipt: Option<String> = conn
        .query_row(
            "SELECT receipt FROM trading_imports ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(Journal {
        records,
        today,
        receipt: receipt
            .map(|json| serde_json::from_str(&json))
            .transpose()?,
    })
}

#[tauri::command]
pub(crate) async fn trading_journal(state: State<'_, AppState>) -> Result<Journal, String> {
    with_database(state.database_path.clone(), |conn| {
        read(conn, beijing_now().date_naive())
    })
    .await
}

#[tauri::command]
pub(crate) async fn trading_save(
    mut trade: Trade,
    state: State<'_, AppState>,
) -> Result<(), String> {
    trade.validate().map_err(|error| error.to_string())?;
    let day = trade.trading_time.date();
    with_database(state.database_path.clone(), move |conn| {
        if let Some(id) = trade.id {
            ensure!(conn.execute(
                "UPDATE trading_records SET
                  close_price=CASE WHEN instrument_key=?1 AND settlement_date=?12 THEN close_price END,
                  close_attempt_at=CASE WHEN instrument_key=?1 AND settlement_date=?12 AND close_price IS NOT NULL THEN close_attempt_at END,
                  instrument_key=?1,direction=?2,price=?3,quantity=?4,fee=?5,trading_time=?6,stop_loss=?7,take_profit=?8,reason=?9,notes=?10,settlement_date=?12
                 WHERE id=?11 AND removed_at IS NULL",
                params![trade.instrument_key, trade.direction.as_str(), trade.price, trade.quantity, trade.fee,
                    trade.trading_time, trade.stop_loss, trade.take_profit, trade.reason, trade.notes, id, trade.settlement_date()?],
            )? == 1, "交易记录不存在。");
        } else {
            insert(conn, &trade)?;
        }
        Ok(())
    }).await?;
    if day < beijing_now().date_naive() {
        let path = state.database_path.clone();
        let router = state.kline_router.clone();
        let client = state.quote_client.clone();
        tauri::async_runtime::spawn(async move {
            let _ = backfill(path, &router, &client).await;
        });
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn trading_delete(id: i64, state: State<'_, AppState>) -> Result<(), String> {
    with_database(state.database_path.clone(), move |conn| {
        conn.execute("UPDATE trading_records SET removed_at=CURRENT_TIMESTAMP WHERE id=? AND removed_at IS NULL", [id])?;
        Ok(())
    }).await
}

#[tauri::command]
pub(crate) async fn trading_frequency(
    key: String,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    with_database(state.database_path.clone(), move |conn| {
        let key = Instrument::lookup(&key).map_err(anyhow::Error::msg)?.storage_key();
        let now = beijing_now().naive_local();
        let (same, all): (i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(instrument_key=?1 AND trading_time>=?2),0), COUNT(*) FROM trading_records
             WHERE removed_at IS NULL AND direction='buy' AND trading_time BETWEEN ?3 AND ?4",
            params![key, now - Duration::hours(24), now - Duration::days(7), now],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(if same > 0 { Some("该标的在过去 24 小时内已有买入记录。".into()) }
        else if all >= 5 { Some(format!("过去 7 天已买入 {all} 次。")) }
        else { None })
    }).await
}

#[tauri::command]
pub(crate) async fn trading_backfill(state: State<'_, AppState>) -> Result<bool, String> {
    backfill(
        state.database_path.clone(),
        &state.kline_router,
        &state.quote_client,
    )
    .await
}

fn session_finished(instrument: &Instrument, day: NaiveDate, now: DateTime<Utc>) -> bool {
    let Some(kind) =
        MarketSessionKind::from_instrument_parts(&instrument.market, &instrument.symbol)
    else {
        return day < now.with_timezone(&beijing_offset()).date_naive();
    };
    let local = now.with_timezone(&kind.timezone());
    let close = NaiveTime::from_hms_opt(
        if kind == MarketSessionKind::Cn {
            15
        } else {
            16
        },
        0,
        0,
    )
    .unwrap();
    day < local.date_naive() || (day == local.date_naive() && local.time() >= close)
}

async fn backfill(
    path: PathBuf,
    router: &KlineRouter,
    client: &reqwest::Client,
) -> Result<bool, String> {
    let now = beijing_now();
    let today = now.date_naive();
    let stamp = now.timestamp();
    let (jobs, reused) = with_database(path.clone(), move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Reuse a recorded close for the same instrument and exchange date.
        let reused = tx.execute(
            "UPDATE trading_records AS missing SET close_price = (
                SELECT existing.close_price FROM trading_records AS existing
                WHERE existing.instrument_key=missing.instrument_key AND existing.settlement_date=missing.settlement_date
                AND existing.close_price IS NOT NULL AND existing.removed_at IS NULL ORDER BY existing.id LIMIT 1
             ) WHERE missing.close_price IS NULL AND missing.removed_at IS NULL AND date(missing.trading_time)<?1
               AND EXISTS (SELECT 1 FROM trading_records AS existing WHERE existing.instrument_key=missing.instrument_key
                AND existing.settlement_date=missing.settlement_date AND existing.close_price IS NOT NULL AND existing.removed_at IS NULL)",
            [today],
        )?;
        let jobs = {
            let mut stmt = tx.prepare(
                "SELECT instrument_key,settlement_date FROM trading_records
                 WHERE removed_at IS NULL AND close_price IS NULL AND date(trading_time)<?1
                 AND (close_attempt_at IS NULL OR close_attempt_at<?2)
                 GROUP BY instrument_key,settlement_date ORDER BY settlement_date DESC LIMIT 16",
            )?;
            stmt.query_map(params![today, stamp - 300], |row| Ok((row.get::<_, String>(0)?, row.get::<_, NaiveDate>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (key, day) in &jobs {
            tx.execute("UPDATE trading_records SET close_attempt_at=? WHERE instrument_key=? AND settlement_date=?
                        AND removed_at IS NULL AND close_price IS NULL", params![stamp, key, day])?;
        }
        tx.commit()?;
        Ok((jobs, reused > 0))
    }).await?;
    let settlements = stream::iter(jobs)
        .map(|(key, day)| async move {
            let instrument = Instrument::lookup(&key).ok()?;
            if !session_finished(&instrument, day, now.with_timezone(&Utc)) {
                return None;
            }
            if instrument.supports_a_share_kline()
                || matches!(instrument.market.as_ref(), "HK" | "US")
            {
                if let Ok(Some(price)) =
                    tencent_kline::fetch_legacy_close(client, &instrument, day, today).await
                {
                    return Some((key, day, price));
                }
                // Older Tencent queries do not cover every US security. Keep the exchange-day fallback there.
                if instrument.market != "US" {
                    return None;
                }
            }
            let cutoff = KlineCutoff::Date(day.succ_opt()?);
            let page = router
                .fetch(
                    &instrument,
                    KlinePeriod::Day,
                    Adjust::None,
                    3,
                    Some(cutoff),
                    None,
                )
                .await
                .ok()?;
            if page.actual_adjust != Adjust::None {
                return None;
            }
            let price = page
                .bars
                .iter()
                .find(|bar| bar.trading_date == day.to_string())?
                .close;
            (price.is_finite() && price > 0.0).then_some((key, day, price))
        })
        .buffer_unordered(4)
        .filter_map(std::future::ready)
        .collect::<Vec<_>>()
        .await;
    if settlements.is_empty() {
        return Ok(reused);
    }
    with_database(path, move |conn| {
        let tx = conn.transaction()?;
        for (key, day, price) in settlements {
            tx.execute("UPDATE trading_records SET close_price=? WHERE instrument_key=? AND settlement_date=?
                        AND removed_at IS NULL AND close_price IS NULL", params![price,key,day])?;
        }
        tx.commit()?;
        Ok(true)
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_fills_use_exchange_date_without_recording_an_unfinished_close() {
        let text = "2026-12-02T00:30:00";
        let input = Trade {
            id: None,
            instrument_key: "US:stock:AAPL".into(),
            direction: Direction::Buy,
            price: 100.0,
            quantity: 1,
            fee: 0.0,
            trading_time: text.parse().unwrap(),
            stop_loss: 0.0,
            take_profit: 0.0,
            reason: String::new(),
            notes: String::new(),
            execution_id: String::new(),
        };
        let day = input.settlement_date().unwrap();
        assert_eq!(day.to_string(), "2026-12-01");
        let inst = Instrument::lookup(&input.instrument_key).unwrap();
        assert!(!session_finished(
            &inst,
            day,
            "2026-12-01T20:59:00Z".parse().unwrap()
        ));
        assert!(session_finished(
            &inst,
            day,
            "2026-12-01T21:01:00Z".parse().unwrap()
        ));
    }
}
