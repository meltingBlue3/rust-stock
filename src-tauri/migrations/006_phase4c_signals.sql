CREATE TABLE chart_drawing (
    id INTEGER PRIMARY KEY,
    instrument_key TEXT NOT NULL,
    period TEXT NOT NULL,
    tool TEXT NOT NULL,
    anchors TEXT NOT NULL,
    saved_at INTEGER NOT NULL
);
CREATE INDEX chart_drawing_scope ON chart_drawing (instrument_key, period, id);

CREATE TABLE signal_config (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    settings TEXT NOT NULL
);

CREATE TABLE signal_pool (
    instrument_key TEXT PRIMARY KEY,
    periods TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE signal_baseline (
    instrument_key TEXT NOT NULL,
    period TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    bar_epoch INTEGER NOT NULL,
    quiet_kinds TEXT NOT NULL,
    PRIMARY KEY (instrument_key, period)
) WITHOUT ROWID;

CREATE TABLE signal_event (
    id INTEGER PRIMARY KEY,
    instrument_key TEXT NOT NULL,
    name TEXT NOT NULL,
    period TEXT NOT NULL,
    kind TEXT NOT NULL,
    bar_epoch INTEGER NOT NULL,
    signal TEXT NOT NULL,
    triggered_at INTEGER NOT NULL,
    mode TEXT NOT NULL,
    origin TEXT NOT NULL,
    source TEXT NOT NULL,
    industry TEXT NOT NULL DEFAULT '',
    concepts TEXT NOT NULL DEFAULT '',
    delivery TEXT NOT NULL DEFAULT '',
    UNIQUE (instrument_key, period, bar_epoch, kind)
);
CREATE INDEX signal_event_feed ON signal_event (triggered_at DESC, id DESC);
CREATE INDEX signal_event_stats ON signal_event (bar_epoch, id);

PRAGMA user_version = 6;
