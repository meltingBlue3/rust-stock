use std::{fs, path::Path, time::Duration};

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
        Instrument::from_parts(&self.market, &self.symbol)
    }
}

pub(crate) fn open(path: &Path) -> Result<Connection> {
    fs::create_dir_all(path.parent().context("无法获取本地数据目录")?)?;
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version =
        transaction.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
    match version {
        0 => {
            transaction.execute_batch(include_str!("../migrations/001_watchlist.sql"))?;
            transaction.execute_batch(include_str!("../migrations/002_alerts.sql"))?;
        }
        1 => {
            transaction.execute_batch(include_str!("../migrations/002_alerts.sql"))?;
        }
        2 => (),
        other => bail!("当前应用无法读取版本为 {other} 的本地数据库"),
    }
    transaction.commit()?;
    Ok(connection)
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
    instrument: Instrument,
    quoted_name: &str,
) -> Result<()> {
    transaction.execute(
        "INSERT INTO watchlist (market, kind, symbol, name, sort_order)
         VALUES (?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM watchlist))
         ON CONFLICT (market, kind, symbol) WHERE removed_at IS NULL DO NOTHING",
        params![
            instrument.market,
            instrument.kind,
            instrument.symbol,
            quoted_name
        ],
    )?;
    Ok(())
}

pub(crate) fn remove(transaction: &Transaction<'_>, instrument: Instrument) -> Result<()> {
    transaction.execute(
        "UPDATE watchlist SET removed_at = CURRENT_TIMESTAMP
         WHERE market = ?1 AND kind = ?2 AND symbol = ?3 AND removed_at IS NULL",
        params![instrument.market, instrument.kind, instrument.symbol],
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
            assert_eq!(version, 2);
            assert!(list(&connection).unwrap().is_empty());
            update(&mut connection, |tx| add(tx, SAMPLE, SAMPLE.name)).unwrap();
            update(&mut connection, |tx| add(tx, SAMPLE, SAMPLE.name)).unwrap();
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
            update(&mut connection, |tx| remove(tx, SAMPLE)).unwrap();
        }
        let mut connection = open(&path).unwrap();
        assert!(list(&connection).unwrap().is_empty());
        update(&mut connection, |tx| add(tx, SAMPLE, SAMPLE.name)).unwrap();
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
    fn upgrades_phase1_v1_database_to_v2_preserving_watchlist() {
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

        let upgraded = open(&path).unwrap();
        let version: u32 = upgraded
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 2);
        let items = list(&upgraded).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].symbol, "002241");

        // Confirm v2 tables exist and are queryable
        let alert_count: i64 = upgraded
            .query_row("SELECT COUNT(*) FROM price_alerts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(alert_count, 0);
    }
}
