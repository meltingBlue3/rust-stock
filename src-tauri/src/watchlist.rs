use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use serde::Serialize;

use crate::instrument::Instrument;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct WatchItem {
    pub(crate) market: String,
    pub(crate) kind: String,
    pub(crate) symbol: String,
    pub(crate) name: String,
}

impl WatchItem {
    pub(crate) fn instrument(&self) -> Option<Instrument> {
        Instrument::from_key(&self.market, &self.kind, &self.symbol)
    }
}

pub(crate) fn open(path: &Path) -> Result<Connection> {
    fs::create_dir_all(path.parent().context("无法获取本地数据目录")?)?;
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "foreign_keys", true)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version =
        transaction.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
    const MIGRATIONS: [&str; 8] = [
        include_str!("../migrations/001_watchlist.sql"),
        include_str!("../migrations/002_alerts.sql"),
        include_str!("../migrations/003_phase3_market_expansion.sql"),
        include_str!("../migrations/004_phase4a_market_board.sql"),
        include_str!("../migrations/005_phase4b_news_unusual.sql"),
        include_str!("../migrations/006_phase4c_signals.sql"),
        include_str!("../migrations/007_phase4d_scan.sql"),
        include_str!("../migrations/008_phase4e_trading.sql"),
    ];
    if version as usize > MIGRATIONS.len() {
        bail!("当前应用无法读取版本为 {version} 的本地数据库");
    }
    for migration in &MIGRATIONS[version as usize..] {
        transaction.execute_batch(migration)?;
    }
    transaction.commit()?;
    Ok(connection)
}

pub(crate) async fn with_database<T: Send + 'static>(
    path: PathBuf,
    operation: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || operation(&mut open(&path)?))
        .await
        .map_err(|error| format!("本地数据库任务失败（{error}）。"))?
        .map_err(|error| format!("无法读写本地数据库（{error:#}）。"))
}

pub(crate) fn list(connection: &Connection) -> Result<Vec<WatchItem>> {
    let mut statement = connection.prepare(
        "SELECT market, kind, symbol, name FROM watchlist
         WHERE removed_at IS NULL ORDER BY sort_order, id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(WatchItem {
            market: row.get(0)?,
            kind: row.get(1)?,
            symbol: row.get(2)?,
            name: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn add(
    transaction: &Transaction<'_>,
    instrument: &Instrument,
    quoted_name: &str,
) -> Result<()> {
    transaction.execute(
        "INSERT INTO watchlist (market, kind, symbol, name, sort_order)
         VALUES (?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM watchlist))
         ON CONFLICT (market, kind, symbol) WHERE removed_at IS NULL DO NOTHING",
        params![
            instrument.market.as_ref(),
            instrument.kind.as_ref(),
            instrument.symbol.as_ref(),
            quoted_name
        ],
    )?;
    Ok(())
}

pub(crate) fn remove(transaction: &Transaction<'_>, instrument: &Instrument) -> Result<()> {
    transaction.execute(
        "UPDATE price_alerts SET enabled=0, removed_at=CURRENT_TIMESTAMP WHERE market=? AND kind=? AND symbol=?
         AND watch_shortcut IS NOT NULL AND removed_at IS NULL",
        params![instrument.market, instrument.kind, instrument.symbol],
    )?;
    transaction.execute(
        "UPDATE watchlist SET removed_at = CURRENT_TIMESTAMP
         WHERE market = ?1 AND kind = ?2 AND symbol = ?3 AND removed_at IS NULL",
        params![
            instrument.market.as_ref(),
            instrument.kind.as_ref(),
            instrument.symbol.as_ref()
        ],
    )?;
    Ok(())
}

pub(crate) fn update(
    connection: &mut Connection,
    change: impl FnOnce(&Transaction<'_>) -> Result<()>,
) -> Result<Vec<WatchItem>> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    change(&transaction)?;
    let watchlist = list(&transaction)?;
    transaction.commit()?;
    Ok(watchlist)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::SAMPLE;

    #[test]
    fn follows_and_soft_deletes_across_database_reopens() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("stock.sqlite3");
        {
            let mut connection = open(&path).unwrap();
            let version: u32 = connection
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .unwrap();
            assert_eq!(version, 8);
            assert!(list(&connection).unwrap().is_empty());
            update(&mut connection, |tx| add(tx, &SAMPLE, SAMPLE.name.as_ref())).unwrap();
            update(&mut connection, |tx| add(tx, &SAMPLE, SAMPLE.name.as_ref())).unwrap();
        }
        {
            let mut connection = open(&path).unwrap();
            let entries = list(&connection).unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].symbol, "002241");
            assert_eq!(entries[0].market, "SZ");
            assert_eq!(entries[0].kind, "stock");
            assert_eq!(entries[0].name, SAMPLE.name);
            assert_eq!(entries[0].instrument().unwrap().symbol, "002241");
            update(&mut connection, |tx| remove(tx, &SAMPLE)).unwrap();
        }
        let mut connection = open(&path).unwrap();
        assert!(list(&connection).unwrap().is_empty());
        update(&mut connection, |tx| add(tx, &SAMPLE, SAMPLE.name.as_ref())).unwrap();
        let history: (i64, i64) = connection
            .query_row(
                "SELECT COUNT(*), COUNT(removed_at) FROM watchlist",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(history, (2, 1));
        assert_eq!(list(&connection).unwrap().len(), 1);
    }

    #[test]
    fn upgrades_old_databases_to_v8_and_stores_multimarket_keys() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("stock.sqlite3");
        {
            let raw = Connection::open(&path).unwrap();
            raw.execute_batch(include_str!("../migrations/001_watchlist.sql"))
                .unwrap();
            raw.execute(
                "INSERT INTO watchlist (market, kind, symbol, name, sort_order) VALUES ('SZ', 'stock', '002241', '歌尔股份', 1)",
                [],
            )
            .unwrap();
        }

        let mut upgraded = open(&path).unwrap();
        let version: u32 = upgraded
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 8);
        let items = list(&upgraded).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].symbol, "002241");

        // Confirm v2 & v3 tables exist and are queryable
        for table in [
            "price_alerts",
            "tick_cache_meta",
            "tick_cache_rows",
            "followed_funds",
            "market_calendar_cache",
        ] {
            let count: i64 = upgraded
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0);
        }

        // Composite key (market, kind, symbol) stores colliding & multi-market instruments cleanly
        for code in [
            "000001.SZ",
            "000001.SH",
            "02202.HK",
            "002202.SZ",
            "920799.BJ",
            "AAPL.US",
            "510300.SH",
            "100.NDX",
        ] {
            let inst = Instrument::lookup(code).unwrap();
            update(&mut upgraded, |tx| add(tx, &inst, inst.name.as_ref())).unwrap();
        }
        let all = list(&upgraded).unwrap();
        assert_eq!(all.len(), 9);
        assert!(all.iter().all(|item| item.instrument().is_some()));
        // Verify 000001.SZ and 000001.SH round-trip to distinct Instrument identities
        let sz_000001 = all
            .iter()
            .find(|i| i.market == "SZ" && i.symbol == "000001")
            .unwrap()
            .instrument()
            .unwrap();
        let sh_000001 = all
            .iter()
            .find(|i| i.market == "SH" && i.symbol == "000001")
            .unwrap()
            .instrument()
            .unwrap();
        assert_eq!(sz_000001.storage_key(), "SZ:stock:000001");
        assert_eq!(sh_000001.storage_key(), "SH:index:000001");
    }
}
