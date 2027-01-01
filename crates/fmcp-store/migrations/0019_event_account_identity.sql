-- Event account identity snapshots (ADR-013, U17).
--
-- Gateway tool-call rows record the selected account id and a frozen copy of
-- its display label at emit time; lifecycle rows and older rows keep NULL.
-- The snapshot survives account rename or deletion. Columns stay nullable
-- during the expand phase; account_id is a plain TEXT (no FK) so events remain
-- independent of account lifecycle and 30-day retention.
ALTER TABLE events ADD COLUMN account_id TEXT;
ALTER TABLE events ADD COLUMN account_label TEXT;
CREATE INDEX IF NOT EXISTS idx_events_account ON events (account_id);
