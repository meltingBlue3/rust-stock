ALTER TABLE watchlist ADD COLUMN cost_price REAL NOT NULL DEFAULT 0;
ALTER TABLE watchlist ADD COLUMN shares INTEGER NOT NULL DEFAULT 0;
ALTER TABLE watchlist ADD COLUMN entry_price REAL NOT NULL DEFAULT 0;
ALTER TABLE watchlist ADD COLUMN take_profit REAL NOT NULL DEFAULT 0;
ALTER TABLE watchlist ADD COLUMN stop_loss REAL NOT NULL DEFAULT 0;
ALTER TABLE price_alerts ADD COLUMN watch_shortcut TEXT;
CREATE UNIQUE INDEX price_alerts_watch_shortcut
    ON price_alerts (market, kind, symbol, watch_shortcut)
    WHERE removed_at IS NULL AND watch_shortcut IS NOT NULL;

CREATE TABLE watch_labels (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL CHECK (kind IN ('group', 'concept')),
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    sort_order INTEGER NOT NULL,
    UNIQUE (kind, name_key)
);

CREATE TABLE watch_label_members (
    watch_id INTEGER NOT NULL REFERENCES watchlist(id) ON DELETE CASCADE,
    label_id INTEGER NOT NULL REFERENCES watch_labels(id) ON DELETE CASCADE,
    PRIMARY KEY (watch_id, label_id)
);

CREATE TABLE trading_records (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    instrument_key TEXT NOT NULL,
    direction TEXT NOT NULL CHECK (direction IN ('buy', 'sell')),
    price REAL NOT NULL,
    quantity INTEGER NOT NULL,
    fee REAL NOT NULL,
    trading_time TEXT NOT NULL,
    settlement_date TEXT NOT NULL,
    stop_loss REAL NOT NULL,
    take_profit REAL NOT NULL,
    reason TEXT NOT NULL,
    notes TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    close_price REAL,
    close_attempt_at INTEGER,
    removed_at TEXT
);

CREATE INDEX trading_records_time ON trading_records(trading_time, id) WHERE removed_at IS NULL;
CREATE INDEX trading_records_dedupe ON trading_records(instrument_key, direction, trading_time, price, quantity, execution_id) WHERE removed_at IS NULL;
CREATE INDEX trading_records_settlement ON trading_records(instrument_key, settlement_date) WHERE removed_at IS NULL;

CREATE TABLE trading_imports (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    receipt TEXT NOT NULL
);

CREATE TABLE operation_plans (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    instrument_key TEXT NOT NULL,
    start_date TEXT NOT NULL,
    end_date TEXT,
    status TEXT NOT NULL CHECK (status IN ('pending', 'executing', 'completed', 'expired')),
    enable_alert INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    details TEXT NOT NULL,
    removed_at TEXT
);

CREATE TABLE operation_plan_rule_state (
    plan_id INTEGER NOT NULL REFERENCES operation_plans(id),
    scenario INTEGER NOT NULL,
    inside_trigger INTEGER NOT NULL DEFAULT 0,
    stop_at INTEGER,
    first_date TEXT,
    second_date TEXT,
    PRIMARY KEY (plan_id, scenario)
);

CREATE TABLE operation_plan_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    plan_id INTEGER NOT NULL REFERENCES operation_plans(id),
    instrument_key TEXT NOT NULL,
    scenario INTEGER NOT NULL,
    title TEXT NOT NULL,
    rule TEXT NOT NULL,
    price REAL NOT NULL,
    day TEXT NOT NULL,
    triggered_at INTEGER NOT NULL,
    local INTEGER NOT NULL,
    acknowledged_at TEXT
);

CREATE INDEX operation_plan_events_day ON operation_plan_events(day, id);

PRAGMA user_version = 8;
