-- Server icons + one slug namespace for the public MCP endpoints.
--
-- `endpoint_slugs` is the single authority for `/mcp/{slug}`: a slug names
-- at most one MCP server or one virtual MCP, so a lookup can never be
-- ambiguous between the two tables. `mcp_servers.slug` and
-- `virtual_mcps.slug` stay as the display value; both repos claim/release
-- their registry row in the same transaction as the row write.
CREATE TABLE endpoint_slugs (
    slug TEXT PRIMARY KEY,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('server', 'vmcp')),
    target_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (target_kind, target_id),
    CHECK (slug NOT IN ('sse', 'messages'))
);

-- Backfill: servers first (they own the word on a pre-existing cross-table
-- collision), then virtual MCPs whose slug no server took. Reserved route
-- segments are never registered.
INSERT INTO endpoint_slugs (slug, target_kind, target_id, created_at)
SELECT slug, 'server', id, strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
FROM mcp_servers
WHERE slug NOT IN ('sse', 'messages');

INSERT OR IGNORE INTO endpoint_slugs (slug, target_kind, target_id, created_at)
SELECT slug, 'vmcp', id, strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
FROM virtual_mcps
WHERE slug NOT IN ('sse', 'messages');

-- Optional square icon, SVG/PNG/ICO, at most 64 KB, stored inline. The four
-- columns are set together or all NULL (triggers below); the format, square
-- shape and SVG safety are validated by the handler before the write.
ALTER TABLE mcp_servers ADD COLUMN icon_mime TEXT
    CHECK (icon_mime IS NULL OR icon_mime IN ('image/svg+xml', 'image/png', 'image/x-icon'));
ALTER TABLE mcp_servers ADD COLUMN icon_sha256 TEXT;
ALTER TABLE mcp_servers ADD COLUMN icon_bytes BLOB;
ALTER TABLE mcp_servers ADD COLUMN icon_size INTEGER
    CHECK (icon_size IS NULL OR (icon_size > 0 AND icon_size <= 65536));

CREATE TRIGGER mcp_servers_icon_all_or_none_insert
BEFORE INSERT ON mcp_servers
WHEN (NEW.icon_bytes IS NULL) <> (NEW.icon_mime IS NULL)
  OR (NEW.icon_bytes IS NULL) <> (NEW.icon_sha256 IS NULL)
  OR (NEW.icon_bytes IS NULL) <> (NEW.icon_size IS NULL)
BEGIN
    SELECT RAISE(ABORT, 'icon columns must be set together or all NULL');
END;

CREATE TRIGGER mcp_servers_icon_all_or_none_update
BEFORE UPDATE ON mcp_servers
WHEN (NEW.icon_bytes IS NULL) <> (NEW.icon_mime IS NULL)
  OR (NEW.icon_bytes IS NULL) <> (NEW.icon_sha256 IS NULL)
  OR (NEW.icon_bytes IS NULL) <> (NEW.icon_size IS NULL)
BEGIN
    SELECT RAISE(ABORT, 'icon columns must be set together or all NULL');
END;
