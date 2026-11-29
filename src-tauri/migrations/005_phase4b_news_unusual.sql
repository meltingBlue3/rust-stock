CREATE TABLE research_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE research_policy (
    url TEXT PRIMARY KEY,
    department TEXT NOT NULL,
    published TEXT NOT NULL,
    title TEXT NOT NULL
) WITHOUT ROWID;

CREATE INDEX research_policy_date ON research_policy (published DESC);

CREATE TABLE research_unusual (
    source TEXT NOT NULL CHECK (source IN ('eastmoney', 'tdx')),
    trade_date TEXT NOT NULL,
    trade_time TEXT NOT NULL,
    market TEXT NOT NULL,
    code TEXT NOT NULL,
    type_name TEXT NOT NULL,
    type_code INTEGER NOT NULL,
    name TEXT NOT NULL,
    value TEXT NOT NULL,
    direction INTEGER NOT NULL,
    volume REAL,
    price REAL,
    change_percent REAL,
    amount REAL,
    industry TEXT NOT NULL,
    concepts TEXT NOT NULL,
    event_key TEXT NOT NULL,
    PRIMARY KEY (source, trade_date, trade_time, market, code, type_name, event_key)
) WITHOUT ROWID;

CREATE INDEX research_unusual_stock ON research_unusual (source, market, code, trade_date);

PRAGMA user_version = 5;
