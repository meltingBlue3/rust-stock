
CREATE TABLE all_stock_info (
    secucode TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    market TEXT NOT NULL,
    industry TEXT NOT NULL,
    concepts TEXT NOT NULL,
    trade_date TEXT,
    price REAL,
    change_rate REAL,
    payload TEXT NOT NULL
);
CREATE INDEX all_stock_info_date ON all_stock_info(trade_date DESC, secucode);
CREATE TABLE stock_snapshot_status (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    synced_at INTEGER NOT NULL,
    complete INTEGER NOT NULL
);
PRAGMA user_version = 7;
