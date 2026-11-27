use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use chrono::NaiveDate;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    instrument::Instrument,
    tdx_mac::{self, MacClientConfig, Market, round_ties_even},
    tdx_mac_ex::{self, MacExClientConfig},
    tdx_std::{self, MAX_FULL_TICKS, TdxStdConfig},
    timeshare::{enumerate_candidate_trading_dates, market_today_date},
    watchlist,
};

pub const TICK_CACHE_TTL_SECONDS: i64 = 300;
const SUPER_LARGE_MIN: f64 = 1_000_000.0;
const LARGE_MIN: f64 = 200_000.0;
const MEDIUM_MIN: f64 = 40_000.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TickRow {
    pub seq: i64,
    pub date: String,
    pub time: String,
    pub price: f64,
    pub volume: u64,
    pub amount: f64,
    pub trade_num: u32,
    /// `0 = BUY`, `1 = SELL`, `2 = NEUTRAL`.
    pub side: u8,
    pub side_label: String,
    /// `1 = 超大单`, `2 = 大单`, `3 = 中单`, `4 = 小单`.
    pub tier: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TickBucketStat {
    pub tier: u8,
    pub key: String,
    pub label: String,
    pub min_amount: f64,
    pub max_amount: Option<f64>,
    pub buy_count: u64,
    pub sell_count: u64,
    pub neutral_count: u64,
    pub buy_amount: f64,
    pub sell_amount: f64,
    pub neutral_amount: f64,
    pub total_amount: f64,
    pub net_inflow: f64,
    pub buy_percent: f64,
    pub sell_percent: f64,
    pub neutral_percent: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetInflowPoint {
    pub date: String,
    pub time: String,
    pub super_net: f64,
    pub large_net: f64,
    pub medium_net: f64,
    pub small_net: f64,
    pub main_net: f64,
    pub total_net: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TickCacheMeta {
    pub hit: bool,
    pub skipped: bool,
    pub fetched_at: i64,
    pub ttl_seconds: i64,
    pub expires_in_seconds: i64,
    pub row_count: usize,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TickBundle {
    pub code: String,
    pub instrument_key: String,
    pub name: String,
    pub market: String,
    pub kind: String,
    pub supported: bool,
    pub unsupported_reason: Option<String>,
    pub trade_dates: Vec<String>,
    pub is_multi_day: bool,
    pub source: String,
    pub source_label: String,
    pub host: Option<String>,
    pub currency: String,
    pub volume_unit: String,
    pub price_decimals: u8,
    pub truncated: bool,
    pub coverage_warning: Option<String>,
    pub total_ticks: usize,
    pub total_amount: f64,
    pub total_net_inflow: f64,
    pub main_net_inflow: f64,
    pub bucket_stats: Vec<TickBucketStat>,
    pub net_inflow_series: Vec<NetInflowPoint>,
    pub cache_meta: TickCacheMeta,
    /// Strictly chronological ascending order (`oldest -> newest`).
    pub ticks: Vec<TickRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawTickInput {
    pub date: String,
    pub time: String,
    pub price: f64,
    pub volume: u64,
    pub trade_num: u32,
    pub side: u8,
}

pub fn now_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Indices (SH/SZ/BJ/CSI/GLOBAL) do not expose order-level buy/sell ticks.
pub fn supports_tick_transactions(instrument: &Instrument) -> bool {
    instrument.kind != "index"
        && matches!(instrument.market.as_ref(), "SH" | "SZ" | "BJ" | "HK" | "US")
}

/// Multiplier converting wire tick volume to share/unit count for transaction amount calculation:
/// - `SH/SZ/BJ` stocks & ETFs: TDX wire `vol` is in hands (`手` = 100 shares).
/// - `HK/US` stocks: TDX Ex wire `vol` is already in shares (`股`).
pub fn tick_volume_multiplier(instrument: &Instrument) -> f64 {
    match instrument.market.as_ref() {
        "SH" | "SZ" | "BJ" => 100.0,
        _ => 1.0,
    }
}

pub fn classify_amount_tier(amount: f64) -> u8 {
    if amount >= SUPER_LARGE_MIN {
        1
    } else if amount >= LARGE_MIN {
        2
    } else if amount >= MEDIUM_MIN {
        3
    } else {
        4
    }
}

pub fn side_label(side: u8) -> &'static str {
    match side {
        0 => "买",
        1 => "卖",
        _ => "中性",
    }
}

pub fn build_unsupported_tick_bundle(instrument: &Instrument) -> TickBundle {
    let now = now_unix_seconds();
    TickBundle {
        code: instrument.ts_code(),
        instrument_key: instrument.storage_key(),
        name: instrument.name.to_string(),
        market: instrument.market.to_string(),
        kind: instrument.kind.to_string(),
        supported: false,
        unsupported_reason: Some(
            "指数类标的不提供逐笔买卖成交明细，可查看分时走势与成交量。".to_string(),
        ),
        trade_dates: Vec::new(),
        is_multi_day: false,
        source: String::new(),
        source_label: String::new(),
        host: None,
        currency: instrument.currency.to_string(),
        volume_unit: instrument.volume_unit.to_string(),
        price_decimals: instrument.price_decimals,
        truncated: false,
        coverage_warning: None,
        total_ticks: 0,
        total_amount: 0.0,
        total_net_inflow: 0.0,
        main_net_inflow: 0.0,
        bucket_stats: empty_bucket_stats(),
        net_inflow_series: Vec::new(),
        cache_meta: TickCacheMeta {
            hit: false,
            skipped: false,
            fetched_at: now,
            ttl_seconds: TICK_CACHE_TTL_SECONDS,
            expires_in_seconds: 0,
            row_count: 0,
            source: String::new(),
        },
        ticks: Vec::new(),
    }
}

pub fn empty_bucket_stats() -> Vec<TickBucketStat> {
    vec![
        TickBucketStat {
            tier: 1,
            key: "super".into(),
            label: "超大单(≥100万)".into(),
            min_amount: SUPER_LARGE_MIN,
            max_amount: None,
            buy_count: 0,
            sell_count: 0,
            neutral_count: 0,
            buy_amount: 0.0,
            sell_amount: 0.0,
            neutral_amount: 0.0,
            total_amount: 0.0,
            net_inflow: 0.0,
            buy_percent: 0.0,
            sell_percent: 0.0,
            neutral_percent: 0.0,
        },
        TickBucketStat {
            tier: 2,
            key: "large".into(),
            label: "大单(20-100万)".into(),
            min_amount: LARGE_MIN,
            max_amount: Some(SUPER_LARGE_MIN),
            buy_count: 0,
            sell_count: 0,
            neutral_count: 0,
            buy_amount: 0.0,
            sell_amount: 0.0,
            neutral_amount: 0.0,
            total_amount: 0.0,
            net_inflow: 0.0,
            buy_percent: 0.0,
            sell_percent: 0.0,
            neutral_percent: 0.0,
        },
        TickBucketStat {
            tier: 3,
            key: "medium".into(),
            label: "中单(4-20万)".into(),
            min_amount: MEDIUM_MIN,
            max_amount: Some(LARGE_MIN),
            buy_count: 0,
            sell_count: 0,
            neutral_count: 0,
            buy_amount: 0.0,
            sell_amount: 0.0,
            neutral_amount: 0.0,
            total_amount: 0.0,
            net_inflow: 0.0,
            buy_percent: 0.0,
            sell_percent: 0.0,
            neutral_percent: 0.0,
        },
        TickBucketStat {
            tier: 4,
            key: "small".into(),
            label: "小单(<4万)".into(),
            min_amount: 0.0,
            max_amount: Some(MEDIUM_MIN),
            buy_count: 0,
            sell_count: 0,
            neutral_count: 0,
            buy_amount: 0.0,
            sell_amount: 0.0,
            neutral_amount: 0.0,
            total_amount: 0.0,
            net_inflow: 0.0,
            buy_percent: 0.0,
            sell_percent: 0.0,
            neutral_percent: 0.0,
        },
    ]
}

/// Computes full-dataset 4-tier order bucket statistics and minute-aligned cumulative net inflow series
/// over strictly ascending ticks, matching legacy `stock.vue` formulas.
pub fn compute_buckets_and_net_inflow(
    ticks: &[TickRow],
) -> (Vec<TickBucketStat>, Vec<NetInflowPoint>, f64, f64, f64) {
    let mut stats = empty_bucket_stats();
    let mut cum = [0.0f64; 4];
    let mut by_minute: BTreeMap<(String, String), [f64; 4]> = BTreeMap::new();

    for row in ticks {
        let idx = usize::from(row.tier.clamp(1, 4) - 1);
        let bucket = &mut stats[idx];
        match row.side {
            0 => {
                bucket.buy_count += 1;
                bucket.buy_amount += row.amount;
                cum[idx] += row.amount;
            }
            1 => {
                bucket.sell_count += 1;
                bucket.sell_amount += row.amount;
                cum[idx] -= row.amount;
            }
            _ => {
                bucket.neutral_count += 1;
                bucket.neutral_amount += row.amount;
            }
        }
        let minute_key: String = row.time.chars().take(5).collect();
        by_minute.insert((row.date.clone(), minute_key), cum);
    }

    let mut total_amount = 0.0;
    let mut total_net_inflow = 0.0;
    for bucket in &mut stats {
        bucket.buy_amount = round_ties_even(bucket.buy_amount, 2);
        bucket.sell_amount = round_ties_even(bucket.sell_amount, 2);
        bucket.neutral_amount = round_ties_even(bucket.neutral_amount, 2);
        bucket.total_amount = round_ties_even(
            bucket.buy_amount + bucket.sell_amount + bucket.neutral_amount,
            2,
        );
        bucket.net_inflow = round_ties_even(bucket.buy_amount - bucket.sell_amount, 2);
        if bucket.total_amount > 0.0 {
            bucket.buy_percent =
                round_ties_even(bucket.buy_amount / bucket.total_amount * 100.0, 2);
            bucket.sell_percent =
                round_ties_even(bucket.sell_amount / bucket.total_amount * 100.0, 2);
            bucket.neutral_percent =
                round_ties_even(bucket.neutral_amount / bucket.total_amount * 100.0, 2);
        }
        total_amount += bucket.total_amount;
        total_net_inflow += bucket.net_inflow;
    }
    let main_net_inflow = round_ties_even(stats[0].net_inflow + stats[1].net_inflow, 2);

    let series: Vec<NetInflowPoint> = by_minute
        .into_iter()
        .map(|((date, time), vals)| {
            let s = round_ties_even(vals[0], 2);
            let l = round_ties_even(vals[1], 2);
            let m = round_ties_even(vals[2], 2);
            let sm = round_ties_even(vals[3], 2);
            NetInflowPoint {
                date,
                time,
                super_net: s,
                large_net: l,
                medium_net: m,
                small_net: sm,
                main_net: round_ties_even(s + l, 2),
                total_net: round_ties_even(s + l + m + sm, 2),
            }
        })
        .collect();

    (
        stats,
        series,
        round_ties_even(total_amount, 2),
        round_ties_even(total_net_inflow, 2),
        main_net_inflow,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_tick_bundle(
    instrument: &Instrument,
    mut raw_ticks: Vec<RawTickInput>,
    trade_dates: Vec<String>,
    is_multi_day: bool,
    source: &str,
    source_label: &str,
    host: Option<String>,
    cache_meta: TickCacheMeta,
) -> TickBundle {
    if instrument.market == "US" && source == tdx_mac_ex::SOURCE_ID {
        // Cache rows keep wire timestamps. Fresh and cached rows share this conversion.
        raw_ticks.retain_mut(|row| {
            let date = NaiveDate::parse_from_str(&row.date, "%Y-%m-%d").ok();
            let Some(time) = date.and_then(|date| tdx_mac_ex::us_exchange_time(date, &row.time))
            else {
                return false;
            };
            row.time = time;
            true
        });
    }
    raw_ticks.sort_by(|a, b| (&a.date, &a.time).cmp(&(&b.date, &b.time)));

    // Paged sources already trim at this limit, so reaching it cannot prove completeness.
    let truncated = raw_ticks.len() >= MAX_FULL_TICKS;
    if raw_ticks.len() > MAX_FULL_TICKS {
        raw_ticks.drain(0..raw_ticks.len() - MAX_FULL_TICKS);
    }
    let mut coverage = Vec::new();
    if source == tdx_mac_ex::SOURCE_ID {
        coverage.push("通达信扩展行情只提供一批分笔，无法确认全天覆盖");
    }
    if truncated {
        coverage.push("已达到 50,000 笔上限");
    }
    let coverage_warning = (!coverage.is_empty()).then(|| coverage.join("。"));

    let multiplier = tick_volume_multiplier(instrument);
    let decimals = instrument.price_decimals;
    let mut rows: Vec<TickRow> = Vec::with_capacity(raw_ticks.len());

    for (idx, raw) in raw_ticks.into_iter().enumerate() {
        let price = round_ties_even(raw.price, decimals);
        let amount = round_ties_even(raw.price * (raw.volume as f64) * multiplier, 2);
        let tier = classify_amount_tier(amount);
        let side = match raw.side {
            0 => 0,
            1 => 1,
            _ => 2,
        };
        rows.push(TickRow {
            seq: (idx + 1) as i64,
            date: raw.date,
            time: raw.time,
            price,
            volume: raw.volume,
            amount,
            trade_num: raw.trade_num,
            side,
            side_label: side_label(side).to_string(),
            tier,
        });
    }

    let (bucket_stats, net_inflow_series, total_amount, total_net_inflow, main_net_inflow) =
        compute_buckets_and_net_inflow(&rows);
    let total_ticks = rows.len();

    TickBundle {
        code: instrument.ts_code(),
        instrument_key: instrument.storage_key(),
        name: instrument.name.to_string(),
        market: instrument.market.to_string(),
        kind: instrument.kind.to_string(),
        supported: true,
        unsupported_reason: None,
        trade_dates,
        is_multi_day,
        source: source.to_string(),
        source_label: source_label.to_string(),
        host,
        currency: instrument.currency.to_string(),
        volume_unit: instrument.volume_unit.to_string(),
        price_decimals: decimals,
        truncated,
        coverage_warning,
        total_ticks,
        total_amount,
        total_net_inflow,
        main_net_inflow,
        bucket_stats,
        net_inflow_series,
        cache_meta,
        ticks: rows,
    }
}

/// Reads cached ticks for `(instrument_key, trade_date)` if fresh within `TICK_CACHE_TTL_SECONDS`.
pub fn read_cached_ticks(
    conn: &Connection,
    instrument_key: &str,
    trade_date: &str,
    now_unix: i64,
) -> Result<Option<(String, i64, Vec<RawTickInput>)>> {
    let meta: Option<(String, i64, i64)> = conn
        .query_row(
            "SELECT source, row_count, fetched_at FROM tick_cache_meta
             WHERE instrument_key = ?1 AND trade_date = ?2",
            params![instrument_key, trade_date],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;

    let Some((source, _row_count, fetched_at)) = meta else {
        return Ok(None);
    };
    let age = now_unix - fetched_at;
    if !(-60..TICK_CACHE_TTL_SECONDS).contains(&age) {
        return Ok(None);
    }

    let mut stmt = conn.prepare(
        "SELECT trade_time, price, vol, trade_num, side FROM tick_cache_rows
         WHERE instrument_key = ?1 AND trade_date = ?2
         ORDER BY seq ASC",
    )?;
    let iter = stmt.query_map(params![instrument_key, trade_date], |row| {
        Ok(RawTickInput {
            date: trade_date.to_string(),
            time: row.get(0)?,
            price: row.get(1)?,
            volume: row.get::<_, i64>(2)?.max(0) as u64,
            trade_num: row.get::<_, i64>(3)?.max(0) as u32,
            side: row.get::<_, i64>(4)?.clamp(0, 2) as u8,
        })
    })?;
    let rows: Vec<RawTickInput> = iter.collect::<rusqlite::Result<_>>()?;
    Ok(Some((source, fetched_at, rows)))
}

/// Atomically replaces the SQLite tick cache for `(instrument_key, trade_date)`.
pub fn write_cached_ticks(
    conn: &mut Connection,
    instrument_key: &str,
    trade_date: &str,
    source: &str,
    fetched_at: i64,
    rows: &[RawTickInput],
) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "DELETE FROM tick_cache_rows WHERE instrument_key = ?1 AND trade_date = ?2",
        params![instrument_key, trade_date],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO tick_cache_meta
            (instrument_key, trade_date, source, row_count, fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            instrument_key,
            trade_date,
            source,
            rows.len() as i64,
            fetched_at
        ],
    )?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO tick_cache_rows
                (instrument_key, trade_date, seq, trade_time, price, vol, trade_num, side)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        for (idx, row) in rows.iter().enumerate() {
            stmt.execute(params![
                instrument_key,
                trade_date,
                (idx + 1) as i64,
                row.time.as_str(),
                row.price,
                row.volume as i64,
                i64::from(row.trade_num),
                i64::from(row.side),
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Cleans up expired cache entries older than `max_age_seconds` from both meta and row tables.
pub fn cleanup_expired_tick_cache(
    conn: &mut Connection,
    now_unix: i64,
    max_age_seconds: i64,
) -> Result<usize> {
    let cutoff = now_unix.saturating_sub(max_age_seconds);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "DELETE FROM tick_cache_rows
         WHERE (instrument_key, trade_date) IN (
             SELECT instrument_key, trade_date FROM tick_cache_meta WHERE fetched_at <= ?1
         )",
        params![cutoff],
    )?;
    let deleted = tx.execute(
        "DELETE FROM tick_cache_meta WHERE fetched_at <= ?1",
        params![cutoff],
    )?;
    tx.commit()?;
    Ok(deleted)
}

#[derive(Clone)]
pub struct TickRouter {
    pub tdx_std: TdxStdConfig,
    pub tdx_mac: MacClientConfig,
    pub tdx_mac_ex: MacExClientConfig,
}

impl TickRouter {
    pub fn live(
        tdx_std: TdxStdConfig,
        tdx_mac: MacClientConfig,
        tdx_mac_ex: MacExClientConfig,
    ) -> Self {
        Self {
            tdx_std,
            tdx_mac,
            tdx_mac_ex,
        }
    }

    /// Fetches full tick-by-tick data for 1..=5 trading days, reading/writing the 5-minute SQLite cache
    /// unless `skip_cache` is `true` ("强刷直取").
    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_with_cache(
        &self,
        db_path: &Path,
        instrument: &Instrument,
        trade_date: Option<NaiveDate>,
        days: u8,
        skip_cache: bool,
        explicit_dates: Option<&[NaiveDate]>,
        holidays: Option<&HashSet<NaiveDate>>,
    ) -> Result<TickBundle, String> {
        if !supports_tick_transactions(instrument) {
            return Ok(build_unsupported_tick_bundle(instrument));
        }

        let clamped_days = days.clamp(1, 5);
        let market_today = market_today_date(instrument);
        let target_dates: Vec<NaiveDate> = if let Some(list) = explicit_dates {
            let mut sorted = list.to_vec();
            sorted.sort();
            sorted.dedup();
            sorted
        } else if clamped_days > 1 {
            let anchor = trade_date.unwrap_or(market_today);
            enumerate_candidate_trading_dates(anchor, 15, holidays)
        } else {
            vec![trade_date.unwrap_or(market_today)]
        };

        let is_multi_day = clamped_days > 1 || target_dates.len() > 1;
        let key = instrument.storage_key();

        struct PerDayTickResult {
            date: NaiveDate,
            rows: Vec<RawTickInput>,
            source: String,
            host: Option<String>,
            was_hit: bool,
            fetched_at: i64,
        }
        let mut per_day_results: Vec<PerDayTickResult> = Vec::new();
        let mut last_err: Option<String> = None;

        // When explicit_dates were supplied (e.g. from TimeshareBundle.trade_dates), iterate in order.
        // Otherwise when scanning candidates for multi-day, iterate newest->oldest until `clamped_days` found.
        let scanning_candidates = explicit_dates.is_none() && clamped_days > 1;

        for &cand in &target_dates {
            if scanning_candidates && per_day_results.len() >= usize::from(clamped_days) {
                break;
            }
            let date_str = cand.format("%Y-%m-%d").to_string();
            let is_today = cand == market_today && trade_date.is_none();
            let now_unix = now_unix_seconds();

            // 1. Check 5-minute SQLite cache (unless skip_cache)
            if !skip_cache {
                let db_path_buf = db_path.to_path_buf();
                let key_clone = key.clone();
                let date_clone = date_str.clone();
                let cached = tokio::task::spawn_blocking(move || -> Result<_> {
                    let conn = watchlist::open(&db_path_buf)?;
                    read_cached_ticks(&conn, &key_clone, &date_clone, now_unix)
                })
                .await
                .ok()
                .and_then(|res| res.ok())
                .flatten();

                if let Some((src, fetched_at, rows)) = cached
                    && !rows.is_empty()
                {
                    per_day_results.push(PerDayTickResult {
                        date: cand,
                        rows,
                        source: src,
                        host: None,
                        was_hit: true,
                        fetched_at,
                    });
                    continue;
                }
            }

            // 2. Fetch directly from upstream
            match self
                .fetch_single_day_upstream(instrument, cand, is_today)
                .await
            {
                Ok((rows, source, host)) => {
                    if rows.is_empty() {
                        continue;
                    }
                    let fetched_at = now_unix_seconds();
                    let db_path_buf = db_path.to_path_buf();
                    let key_clone = key.clone();
                    let date_clone = date_str.clone();
                    let src_clone = source.clone();
                    let rows_clone = rows.clone();
                    let _ = tokio::task::spawn_blocking(move || -> Result<()> {
                        let mut conn = watchlist::open(&db_path_buf)?;
                        let _ = cleanup_expired_tick_cache(
                            &mut conn,
                            fetched_at,
                            TICK_CACHE_TTL_SECONDS * 24,
                        );
                        write_cached_ticks(
                            &mut conn,
                            &key_clone,
                            &date_clone,
                            &src_clone,
                            fetched_at,
                            &rows_clone,
                        )
                    })
                    .await;

                    per_day_results.push(PerDayTickResult {
                        date: cand,
                        rows,
                        source,
                        host,
                        was_hit: false,
                        fetched_at,
                    });
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }

        if per_day_results.is_empty() {
            if let Some(err) = last_err {
                return Err(err);
            }
            let now = now_unix_seconds();
            return Ok(build_tick_bundle(
                instrument,
                Vec::new(),
                Vec::new(),
                is_multi_day,
                "",
                "暂无分笔",
                None,
                TickCacheMeta {
                    hit: false,
                    skipped: skip_cache,
                    fetched_at: now,
                    ttl_seconds: TICK_CACHE_TTL_SECONDS,
                    expires_in_seconds: 0,
                    row_count: 0,
                    source: String::new(),
                },
            ));
        }

        // Ensure strictly ascending day order (`oldest -> newest`)
        per_day_results.sort_by_key(|item| item.date);

        let missing_dates: Vec<_> = if scanning_candidates {
            Vec::new()
        } else {
            target_dates
                .iter()
                .filter(|&&date| !per_day_results.iter().any(|item| item.date == date))
                .map(ToString::to_string)
                .collect()
        };
        let mut all_ticks = Vec::new();
        let mut trade_dates = Vec::with_capacity(per_day_results.len());
        let mut all_cache_hit = true;
        let mut earliest_fetched = i64::MAX;
        let mut primary_source = String::new();
        let mut primary_host: Option<String> = None;

        for item in per_day_results {
            trade_dates.push(item.date.format("%Y-%m-%d").to_string());
            all_ticks.extend(item.rows);
            all_cache_hit &= item.was_hit;
            earliest_fetched = earliest_fetched.min(item.fetched_at);
            if primary_source.is_empty() {
                primary_source = item.source;
            }
            if primary_host.is_none() {
                primary_host = item.host;
            }
        }

        let now = now_unix_seconds();
        let fetched_at = if earliest_fetched == i64::MAX {
            now
        } else {
            earliest_fetched
        };
        let expires_in = if all_cache_hit {
            (TICK_CACHE_TTL_SECONDS - (now - fetched_at)).max(0)
        } else {
            TICK_CACHE_TTL_SECONDS
        };
        let source_label = match primary_source.as_str() {
            tdx_std::SOURCE_ID => tdx_std::SOURCE_LABEL,
            tdx_mac::SOURCE_ID => tdx_mac::SOURCE_LABEL,
            tdx_mac_ex::SOURCE_ID => tdx_mac_ex::SOURCE_LABEL,
            _ => "通达信分笔",
        };
        let row_count = all_ticks.len().min(MAX_FULL_TICKS);

        let mut bundle = build_tick_bundle(
            instrument,
            all_ticks,
            trade_dates,
            is_multi_day,
            &primary_source,
            source_label,
            primary_host,
            TickCacheMeta {
                hit: all_cache_hit,
                skipped: skip_cache,
                fetched_at,
                ttl_seconds: TICK_CACHE_TTL_SECONDS,
                expires_in_seconds: expires_in,
                row_count,
                source: primary_source.clone(),
            },
        );
        if !missing_dates.is_empty() {
            let missing = format!("缺少 {} 的分笔", missing_dates.join("、"));
            bundle.coverage_warning = Some(match bundle.coverage_warning {
                Some(warning) => format!("{warning}。{missing}"),
                None => missing,
            });
        }
        Ok(bundle)
    }

    async fn fetch_single_day_upstream(
        &self,
        instrument: &Instrument,
        date: NaiveDate,
        is_today: bool,
    ) -> Result<(Vec<RawTickInput>, String, Option<String>), String> {
        let date_str = date.format("%Y-%m-%d").to_string();
        match instrument.market.as_ref() {
            "SH" | "SZ" | "BJ" => {
                let market =
                    Market::from_code(instrument.market.as_ref()).map_err(|e| e.to_string())?;
                let sym = instrument.symbol.as_ref();
                let mut errors: Vec<String> = Vec::new();

                if is_today {
                    match tdx_std::fetch_full_transactions(market, sym, &self.tdx_std).await {
                        Ok((ticks, host)) if !ticks.is_empty() => {
                            let rows = ticks
                                .into_iter()
                                .map(|t| RawTickInput {
                                    date: date_str.clone(),
                                    time: t.time,
                                    price: t.price,
                                    volume: t.volume,
                                    trade_num: t.trade_num,
                                    side: t.side,
                                })
                                .collect();
                            return Ok((rows, tdx_std::SOURCE_ID.to_string(), Some(host)));
                        }
                        Ok(_) => errors.push("通达信标准当日分笔返回空".into()),
                        Err(err) => errors.push(format!("通达信标准当日分笔：{err}")),
                    }
                } else {
                    match tdx_std::fetch_history_full_transactions_with_trans(
                        market,
                        sym,
                        date,
                        &self.tdx_std,
                    )
                    .await
                    {
                        Ok((page, host)) if !page.ticks.is_empty() => {
                            let rows = page
                                .ticks
                                .into_iter()
                                .map(|t| RawTickInput {
                                    date: date_str.clone(),
                                    time: t.time,
                                    price: t.price,
                                    volume: t.volume,
                                    trade_num: t.trade_num,
                                    side: t.side,
                                })
                                .collect();
                            return Ok((rows, tdx_std::SOURCE_ID.to_string(), Some(host)));
                        }
                        Ok(_) => errors.push("通达信标准历史分笔返回空".into()),
                        Err(err) => errors.push(format!("通达信标准历史分笔：{err}")),
                    }
                }
                match tdx_mac::fetch_full_transactions(market, sym, Some(date), &self.tdx_mac).await
                {
                    Ok((ticks, _, host)) if !ticks.is_empty() => {
                        let rows = ticks
                            .into_iter()
                            .map(|t| RawTickInput {
                                date: date_str.clone(),
                                time: t.time,
                                price: t.price,
                                volume: t.volume,
                                trade_num: t.trade_num,
                                side: t.side,
                            })
                            .collect();
                        return Ok((rows, tdx_mac::SOURCE_ID.to_string(), Some(host)));
                    }
                    Ok(_) => errors.push("通达信 MAC 分笔返回空".into()),
                    Err(err) => errors.push(format!("通达信 MAC 分笔：{err}")),
                }
                Err(format!(
                    "获取 {} 在 {} 的分笔成交失败（{}）。",
                    instrument.ts_code(),
                    date.format("%Y-%m-%d"),
                    errors.join("；")
                ))
            }
            "HK" | "US" => {
                // Physical isolation: HK/US NEVER enter TDX MAC main (`0x122f`) or TDX standard (`0x0fc5`/`0x0fc6`).
                match tdx_mac_ex::fetch_history_transactions(instrument, date, &self.tdx_mac_ex)
                    .await
                {
                    Ok((reply, host)) => {
                        let rows = reply
                            .ticks
                            .into_iter()
                            .map(|t| RawTickInput {
                                date: date_str.clone(),
                                time: t.time,
                                price: t.price,
                                volume: t.volume,
                                trade_num: 1,
                                side: t.side,
                            })
                            .collect();
                        Ok((rows, tdx_mac_ex::SOURCE_ID.to_string(), Some(host)))
                    }
                    Err(err) => Err(format!(
                        "获取 {} 在 {} 的分笔成交失败（通达信扩展行情：{err}）。",
                        instrument.ts_code(),
                        date.format("%Y-%m-%d")
                    )),
                }
            }
            _ => Err("该标的不支持逐笔成交查询。".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::SAMPLE;

    #[tokio::test]
    async fn us_extended_ticks_keep_partial_coverage_and_exchange_clock_on_cache_hits() {
        let us = Instrument::lookup("AAPL.US").unwrap();
        let frame = include_bytes!("../tests/fixtures/ex-us-aapl-hist-tx.frame.bin");
        let reply = tdx_mac_ex::decode_raw_ex_history_transaction_frame(frame).unwrap();
        let date = NaiveDate::parse_from_str(&reply.date, "%Y-%m-%d").unwrap();
        let rows: Vec<_> = reply
            .ticks
            .into_iter()
            .map(|tick| RawTickInput {
                date: reply.date.clone(),
                time: tick.time,
                price: tick.price,
                volume: tick.volume,
                trade_num: 1,
                side: tick.side,
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("ticks.sqlite");
        let mut conn = watchlist::open(&db_path).unwrap();
        write_cached_ticks(
            &mut conn,
            &us.storage_key(),
            &reply.date,
            tdx_mac_ex::SOURCE_ID,
            now_unix_seconds(),
            &rows,
        )
        .unwrap();

        let router = TickRouter::live(
            TdxStdConfig::default(),
            MacClientConfig::default(),
            MacExClientConfig::default(),
        );
        let cached = router
            .fetch_with_cache(&db_path, &us, Some(date), 1, false, Some(&[date]), None)
            .await
            .unwrap();
        assert!(cached.cache_meta.hit);
        assert!(cached.coverage_warning.is_some());
        assert!(!cached.truncated);
        assert_eq!(cached.total_ticks, rows.len());
        assert_eq!(cached.trade_dates, ["2026-11-25"]);
        assert_eq!(cached.ticks.first().unwrap().time, "13:26");
        assert_eq!(cached.ticks.last().unwrap().time, "20:00");
        assert!(
            cached
                .net_inflow_series
                .windows(2)
                .all(|w| w[0].time < w[1].time)
        );
    }

    #[test]
    fn computes_exact_4_tier_buckets_and_cumulative_net_inflow_matching_legacy_formulas() {
        // Construct exact boundary ticks for A-share (multiplier = 100):
        // 1. 09:30 BUY  20.00 * 500 lots * 100 = 1,000,000 -> 超大单 (tier 1)
        // 2. 09:30 SELL 20.00 * 100 lots * 100 =   200,000 -> 大单   (tier 2)
        // 3. 09:31 BUY  20.00 *  20 lots * 100 =    40,000 -> 中单   (tier 3)
        // 4. 09:31 SELL 20.00 *  19 lots * 100 =    38,000 -> 小单   (tier 4)
        // 5. 09:31 NEUT 20.00 * 600 lots * 100 = 1,200,000 -> 超大单 (tier 1, neutral -> 0 net)
        let raw = vec![
            RawTickInput {
                date: "2026-11-27".into(),
                time: "09:30:03".into(),
                price: 20.0,
                volume: 500,
                trade_num: 10,
                side: 0,
            },
            RawTickInput {
                date: "2026-11-27".into(),
                time: "09:30:45".into(),
                price: 20.0,
                volume: 100,
                trade_num: 5,
                side: 1,
            },
            RawTickInput {
                date: "2026-11-27".into(),
                time: "09:31:12".into(),
                price: 20.0,
                volume: 20,
                trade_num: 2,
                side: 0,
            },
            RawTickInput {
                date: "2026-11-27".into(),
                time: "09:31:30".into(),
                price: 20.0,
                volume: 19,
                trade_num: 3,
                side: 1,
            },
            RawTickInput {
                date: "2026-11-27".into(),
                time: "09:31:55".into(),
                price: 20.0,
                volume: 600,
                trade_num: 1,
                side: 2,
            },
        ];

        let bundle = build_tick_bundle(
            &SAMPLE,
            raw,
            vec!["2026-11-27".into()],
            false,
            "tdx",
            "通达信标准",
            None,
            TickCacheMeta {
                hit: false,
                skipped: false,
                fetched_at: 1_764_200_000,
                ttl_seconds: 300,
                expires_in_seconds: 300,
                row_count: 5,
                source: "tdx".into(),
            },
        );

        assert!(bundle.supported);
        assert_eq!(bundle.total_ticks, 5);
        assert_eq!(bundle.ticks[0].tier, 1);
        assert_eq!(bundle.ticks[1].tier, 2);
        assert_eq!(bundle.ticks[2].tier, 3);
        assert_eq!(bundle.ticks[3].tier, 4);
        assert_eq!(bundle.ticks[4].tier, 1);

        // Tier 1: buy=1,000,000, sell=0, neutral=1,200,000, total=2,200,000, net=+1,000,000
        let t1 = &bundle.bucket_stats[0];
        assert_eq!(t1.buy_count, 1);
        assert_eq!(t1.neutral_count, 1);
        assert_eq!(t1.total_amount, 2_200_000.0);
        assert_eq!(t1.net_inflow, 1_000_000.0);
        assert_eq!(t1.buy_percent, 45.45);
        assert_eq!(t1.neutral_percent, 54.55);

        // Tier 2: sell=200,000, net=-200,000 -> main_net_inflow = +800,000
        assert_eq!(bundle.bucket_stats[1].net_inflow, -200_000.0);
        assert_eq!(bundle.main_net_inflow, 800_000.0);
        // Tier 3: +40,000; Tier 4: -38,000 -> total_net_inflow = +802,000
        assert_eq!(bundle.bucket_stats[2].net_inflow, 40_000.0);
        assert_eq!(bundle.bucket_stats[3].net_inflow, -38_000.0);
        assert_eq!(bundle.total_net_inflow, 802_000.0);

        // Minute-aligned cumulative net inflow series
        assert_eq!(bundle.net_inflow_series.len(), 2);
        assert_eq!(bundle.net_inflow_series[0].time, "09:30");
        assert_eq!(bundle.net_inflow_series[0].super_net, 1_000_000.0);
        assert_eq!(bundle.net_inflow_series[0].large_net, -200_000.0);
        assert_eq!(bundle.net_inflow_series[0].main_net, 800_000.0);
        assert_eq!(bundle.net_inflow_series[1].time, "09:31");
        assert_eq!(bundle.net_inflow_series[1].total_net, 802_000.0);

        // HK/US use multiplier = 1.0 (shares, not hands)
        let hk = Instrument::lookup("00700.HK").unwrap();
        assert_eq!(tick_volume_multiplier(&hk), 1.0);
        let idx = Instrument::lookup("000001.SH").unwrap();
        assert!(!supports_tick_transactions(&idx));
        assert!(!build_unsupported_tick_bundle(&idx).supported);
    }

    #[test]
    fn sqlite_tick_cache_hits_within_5m_ttl_expires_after_300s_and_overwrites_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("stock.sqlite3");
        let mut conn = watchlist::open(&db_path).unwrap();

        let key = SAMPLE.storage_key();
        let date = "2026-11-27";
        let base_ts: i64 = 1_764_200_000;

        let initial_rows = vec![
            RawTickInput {
                date: date.into(),
                time: "09:30".into(),
                price: 21.80,
                volume: 100,
                trade_num: 12,
                side: 0,
            },
            RawTickInput {
                date: date.into(),
                time: "09:31".into(),
                price: 21.48,
                volume: 250,
                trade_num: 28,
                side: 1,
            },
        ];

        // Miss before write
        assert!(
            read_cached_ticks(&conn, &key, date, base_ts)
                .unwrap()
                .is_none()
        );

        // Write and verify cache hit at +299s (within 5m TTL)
        write_cached_ticks(&mut conn, &key, date, "tdx", base_ts, &initial_rows).unwrap();
        let hit = read_cached_ticks(&conn, &key, date, base_ts + 299)
            .unwrap()
            .expect("should hit cache at 299s");
        assert_eq!(hit.0, "tdx");
        assert_eq!(hit.1, base_ts);
        assert_eq!(hit.2, initial_rows);

        // Expired at exactly +300s
        assert!(
            read_cached_ticks(&conn, &key, date, base_ts + 300)
                .unwrap()
                .is_none()
        );

        // Atomic overwrite on force refresh (`skipCache = true`) replaces row count & content cleanly
        let refreshed_rows = vec![RawTickInput {
            date: date.into(),
            time: "15:00".into(),
            price: 23.18,
            volume: 10894,
            trade_num: 410,
            side: 0,
        }];
        write_cached_ticks(
            &mut conn,
            &key,
            date,
            "tdx-mac",
            base_ts + 305,
            &refreshed_rows,
        )
        .unwrap();
        let hit2 = read_cached_ticks(&conn, &key, date, base_ts + 310)
            .unwrap()
            .expect("should hit refreshed cache");
        assert_eq!(hit2.0, "tdx-mac");
        assert_eq!(hit2.2.len(), 1);
        assert_eq!(hit2.2[0].price, 23.18);

        // Cleanup expired removes stale entries
        let deleted = cleanup_expired_tick_cache(&mut conn, base_ts + 1000, 300).unwrap();
        assert_eq!(deleted, 1);
        let remaining_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM tick_cache_rows", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining_rows, 0);
    }

    #[tokio::test]
    #[ignore = "makes read-only live tick-by-tick requests across CN/HK/US"]
    async fn live_ticks_multimarket_spot_check() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("ticks_live.sqlite3");
        let router = TickRouter::live(
            TdxStdConfig::default(),
            MacClientConfig::default(),
            MacExClientConfig::default(),
        );
        for (code, date_opt) in [
            ("002241.SZ", None),
            ("510300.SH", None),
            ("00700.HK", NaiveDate::from_ymd_opt(2026, 11, 26)),
            ("AAPL.US", NaiveDate::from_ymd_opt(2026, 11, 25)),
            ("000001.SH", None),
        ] {
            let inst = Instrument::lookup(code).unwrap();
            let bundle = router
                .fetch_with_cache(&db_path, &inst, date_opt, 1, false, None, None)
                .await
                .unwrap();
            if inst.kind == "index" {
                assert!(!bundle.supported);
            } else {
                assert!(
                    bundle.supported && bundle.total_ticks > 0,
                    "{code} empty ticks"
                );
                // Verify strict chronological ascending order
                for w in bundle.ticks.windows(2) {
                    assert!(
                        (w[0].date.as_str(), w[0].time.as_str())
                            <= (w[1].date.as_str(), w[1].time.as_str()),
                        "{code} out of order: {:?} > {:?}",
                        (&w[0].date, &w[0].time),
                        (&w[1].date, &w[1].time)
                    );
                }
            }
            println!(
                "ticks {code} ({:?}) -> supported={} src={} count={} totalAmt={:.0} mainNet={:.0} cacheHit={}",
                date_opt,
                bundle.supported,
                bundle.source,
                bundle.total_ticks,
                bundle.total_amount,
                bundle.main_net_inflow,
                bundle.cache_meta.hit,
            );
        }
        // Verify second call for 002241.SZ hits SQLite 5m cache!
        let cached = router
            .fetch_with_cache(&db_path, &SAMPLE, None, 1, false, None, None)
            .await
            .unwrap();
        assert!(cached.cache_meta.hit, "second call should hit 5m cache");
    }
}
