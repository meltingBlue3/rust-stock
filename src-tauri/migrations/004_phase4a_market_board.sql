ALTER TABLE market_calendar_cache ADD COLUMN confirmed INTEGER NOT NULL DEFAULT 0;
UPDATE market_calendar_cache SET confirmed = 1 WHERE is_trading = 0;
-- v3 did not distinguish confirmed open days from weekday fallback.
UPDATE market_calendar_cache SET expires_at = MIN(expires_at, unixepoch()) WHERE is_trading = 1;

CREATE TABLE market_snapshots (
    trade_date TEXT NOT NULL,
    snap_minute TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    source TEXT NOT NULL,
    rise_num INTEGER NOT NULL,
    fall_num INTEGER NOT NULL,
    flat_num INTEGER NOT NULL,
    suspend_num INTEGER NOT NULL,
    limit_up INTEGER NOT NULL,
    limit_down INTEGER NOT NULL,
    up_ratio REAL NOT NULL,
    up_down_ratio REAL NOT NULL,
    limit_ratio REAL NOT NULL,
    sentiment_desc TEXT NOT NULL,
    average_rise REAL NOT NULL,
    sh_counts_json TEXT,
    sz_counts_json TEXT,
    dist_json TEXT NOT NULL,
    indices_json TEXT NOT NULL,
    PRIMARY KEY (trade_date, snap_minute)
) WITHOUT ROWID;

CREATE TABLE sector_fund_flow_snapshots (
    board_type TEXT NOT NULL CHECK (board_type IN ('industry', 'concept')),
    trade_date TEXT NOT NULL,
    snap_minute TEXT NOT NULL,
    bk_code TEXT NOT NULL,
    bk_name TEXT NOT NULL,
    net_inflow_yuan REAL NOT NULL,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (board_type, trade_date, snap_minute, bk_code)
) WITHOUT ROWID;

CREATE INDEX sector_fund_flow_code_date
    ON sector_fund_flow_snapshots (board_type, bk_code, trade_date);

PRAGMA user_version = 4;
