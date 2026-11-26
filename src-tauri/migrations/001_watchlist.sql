CREATE TABLE watchlist (
    id INTEGER PRIMARY KEY,
    market TEXT NOT NULL,
    kind TEXT NOT NULL,
    symbol TEXT NOT NULL,
    name TEXT NOT NULL,
    sort_order INTEGER NOT NULL,
    added_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    removed_at TEXT
);

CREATE UNIQUE INDEX watchlist_active_instrument
    ON watchlist (market, kind, symbol) WHERE removed_at IS NULL;

PRAGMA user_version = 1;
