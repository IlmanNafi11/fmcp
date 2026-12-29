-- Virtual MCP enabled flag (ADR-006). A virtual MCP is served on the
-- gateway while enabled = 1; disabling keeps its row, slug registry entry,
-- rules and key grants, but hides it from `/mcp` and `/mcp/{slug}`.
-- The default 1 backfills every existing row without a rewrite statement.
ALTER TABLE virtual_mcps ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1
    CHECK (enabled IN (0, 1));
