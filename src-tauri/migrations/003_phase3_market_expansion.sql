-- Phase 3 incremental schema migration (v2 -> v3).
-- Preserves existing `watchlist`, `price_alerts`, `alert_events`, and `app_settings` tables untouched.

-- 1) Full tick-by-tick cache (5-minute TTL, overwritten atomically on force refresh)
CREATE TABLE tick_cache_meta (
    instrument_key TEXT NOT NULL,
    trade_date     TEXT NOT NULL,
    source         TEXT NOT NULL,
    row_count      INTEGER NOT NULL,
    fetched_at     INTEGER NOT NULL,
    PRIMARY KEY (instrument_key, trade_date)
);

CREATE TABLE tick_cache_rows (
    instrument_key TEXT NOT NULL,
    trade_date     TEXT NOT NULL,
    seq            INTEGER NOT NULL,
    trade_time     TEXT NOT NULL,
    price          REAL NOT NULL,
    vol            INTEGER NOT NULL,
    trade_num      INTEGER NOT NULL DEFAULT 0,
    side           INTEGER NOT NULL,
    PRIMARY KEY (instrument_key, trade_date, seq)
);

-- 2) Followed funds (independent from stock/ETF watchlist, soft-deleted via removed_at)
CREATE TABLE followed_funds (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    code           TEXT NOT NULL,
    name           TEXT NOT NULL,
    fund_type      TEXT NOT NULL DEFAULT '',
    is_on_exchange INTEGER NOT NULL DEFAULT 0,
    sort_order     INTEGER NOT NULL DEFAULT 0,
    added_at       TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    removed_at     TEXT
);

CREATE UNIQUE INDEX followed_funds_active
    ON followed_funds (code) WHERE removed_at IS NULL;

-- 3) Cross-market trading calendar / holiday cache (CN / HK / US)
CREATE TABLE market_calendar_cache (
    market     TEXT NOT NULL,
    trade_date TEXT NOT NULL,
    is_trading INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (market, trade_date)
);

PRAGMA user_version = 3;
