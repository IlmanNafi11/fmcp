-- Plan 04 task 4: supervisor event log.
--
-- Written by the upstream supervisor via the EventSink trait
-- (fmcp-core::events), implemented by fmcp-store::events::EventsRepo.
-- Rows are append-only; retention keeps the newest 10_000 (pruned at boot
-- and every 1_000 appends). `server_id` is a plain TEXT (no FK) so events
-- survive deletion of the server they describe, and list queries order by
-- `at DESC` with an `id DESC` tiebreak (ids are monotonic).
CREATE TABLE events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    level TEXT NOT NULL CHECK (level IN ('info', 'warn', 'error')),
    server_id TEXT,
    message TEXT NOT NULL,
    detail TEXT
);

CREATE INDEX IF NOT EXISTS idx_events_at ON events (at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_events_server ON events (server_id);
