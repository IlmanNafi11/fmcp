-- ADR-011: gateway request telemetry lives in the same `events` table as
-- supervisor lifecycle rows, with a frozen virtual-key label and 30-day
-- age retention (no row-count cap). SQLite cannot extend the level CHECK
-- inline and has no ADD COLUMN for CHECKs on existing columns, so the
-- table is rebuilt: every legacy row copies with explicit ids, kind =
-- 'lifecycle' and null gateway fields. Inserting explicit ids into the
-- AUTOINCREMENT table keeps `sqlite_sequence` at max(id), so later
-- inserts never reuse an id.
CREATE TABLE events_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    level TEXT NOT NULL CHECK (level IN ('debug', 'info', 'warn', 'error')),
    kind TEXT NOT NULL DEFAULT 'lifecycle' CHECK (kind IN ('lifecycle', 'gateway')),
    server_id TEXT,
    vmcp_id TEXT,
    endpoint TEXT CHECK (endpoint IN ('server', 'vmcp', 'union')),
    virtual_key_id TEXT,
    virtual_key_display_id TEXT,
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    outcome TEXT CHECK (outcome IN ('ok', 'error')),
    message TEXT NOT NULL,
    detail TEXT
);

INSERT INTO events_new
    (id, at, level, kind, server_id, vmcp_id, endpoint, virtual_key_id,
     virtual_key_display_id, duration_ms, outcome, message, detail)
SELECT id, at, level, 'lifecycle', server_id, NULL, NULL, NULL, NULL, NULL, NULL,
       message, detail
FROM events;

DROP TABLE events;

ALTER TABLE events_new RENAME TO events;

CREATE INDEX IF NOT EXISTS idx_events_at ON events (at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_events_kind_at ON events (kind, at);
CREATE INDEX IF NOT EXISTS idx_events_server ON events (server_id);
CREATE INDEX IF NOT EXISTS idx_events_key ON events (virtual_key_id);
