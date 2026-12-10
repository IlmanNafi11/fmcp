-- Virtual keys and their grants. Only sha256(token) is stored, never the
-- plaintext `fmk_...` token; `token_prefix` (8 chars) is for display only.
-- Grants reference servers/VMCPs by id without a FK (polymorphic target);
-- the application layer validates targets. `tool_pattern` is stored as ''
-- when absent so the UNIQUE index treats two pattern-less grants as equal
-- (SQLite UNIQUE treats NULLs as distinct).
CREATE TABLE virtual_keys (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    token_prefix TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT,
    revoked_at TEXT,
    last_used_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_virtual_keys_hash ON virtual_keys (token_hash);

CREATE TABLE virtual_key_grants (
    id TEXT PRIMARY KEY,
    key_id TEXT NOT NULL REFERENCES virtual_keys (id) ON DELETE CASCADE,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('server', 'vmcp')),
    target_id TEXT NOT NULL,
    tool_pattern TEXT NOT NULL DEFAULT '',
    mode TEXT NOT NULL CHECK (mode IN ('all', 'include', 'exclude')),
    UNIQUE (key_id, target_kind, target_id, tool_pattern, mode)
);

CREATE INDEX IF NOT EXISTS idx_virtual_key_grants_key ON virtual_key_grants (key_id);
