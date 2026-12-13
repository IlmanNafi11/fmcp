-- D2: server-scoped key grants. `server_id` scopes a grant to one
-- originating upstream server inside its target; '' = unscoped legacy
-- grant (target-wide), same sentinel convention as tool_pattern.
-- SQLite cannot extend a table-level UNIQUE inline, so the table is
-- rebuilt with the extended UNIQUE (key_id, target_kind, target_id,
-- server_id, tool_pattern, mode): the same exact tool on two different
-- upstream servers is now two distinct grants. Existing rows all carry
-- server_id = '' (default), so the copy preserves every legacy grant
-- and cannot violate the new UNIQUE.
CREATE TABLE virtual_key_grants_new (
    id TEXT PRIMARY KEY,
    key_id TEXT NOT NULL REFERENCES virtual_keys (id) ON DELETE CASCADE,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('server', 'vmcp')),
    target_id TEXT NOT NULL,
    server_id TEXT NOT NULL DEFAULT '',
    tool_pattern TEXT NOT NULL DEFAULT '',
    mode TEXT NOT NULL CHECK (mode IN ('all', 'include', 'exclude')),
    UNIQUE (key_id, target_kind, target_id, server_id, tool_pattern, mode)
);

INSERT INTO virtual_key_grants_new
    (id, key_id, target_kind, target_id, server_id, tool_pattern, mode)
SELECT id, key_id, target_kind, target_id, '', tool_pattern, mode
FROM virtual_key_grants;

DROP TABLE virtual_key_grants;

ALTER TABLE virtual_key_grants_new RENAME TO virtual_key_grants;

CREATE INDEX IF NOT EXISTS idx_virtual_key_grants_key ON virtual_key_grants (key_id);
