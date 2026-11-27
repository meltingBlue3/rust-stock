CREATE TABLE price_alerts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    market TEXT NOT NULL,
    kind TEXT NOT NULL,
    symbol TEXT NOT NULL,
    name TEXT NOT NULL,
    rule_type TEXT NOT NULL,
    threshold REAL NOT NULL,
    cooldown_seconds INTEGER NOT NULL DEFAULT 300,
    once_per_day INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_triggered_at INTEGER,
    last_triggered_date TEXT,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    removed_at TEXT
);

CREATE INDEX price_alerts_active_idx
    ON price_alerts (removed_at, enabled, market, kind, symbol);

CREATE TABLE alert_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    alert_id INTEGER NOT NULL,
    market TEXT NOT NULL,
    kind TEXT NOT NULL,
    symbol TEXT NOT NULL,
    name TEXT NOT NULL,
    rule_type TEXT NOT NULL,
    threshold REAL NOT NULL,
    trigger_price REAL NOT NULL,
    change_percent REAL,
    quote_time TEXT NOT NULL,
    source TEXT NOT NULL,
    triggered_at INTEGER NOT NULL,
    triggered_at_text TEXT NOT NULL,
    acknowledged_at TEXT
);

CREATE INDEX alert_events_recent_idx
    ON alert_events (triggered_at DESC, id DESC);

CREATE TABLE app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

PRAGMA user_version = 2;
