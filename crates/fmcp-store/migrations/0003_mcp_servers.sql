-- Upstream MCP registry. Names (slug), transport, and wiring are plaintext;
-- secret-bearing JSON (env, auth config) is AES-256-GCM ciphertext with the
-- `v1:<nonce>:<ct>` token format from `fmcp_core::crypto`.
CREATE TABLE mcp_servers (
    id TEXT PRIMARY KEY,
    slug TEXT NOT NULL,
    name TEXT NOT NULL,
    transport TEXT NOT NULL,
    url TEXT,
    command TEXT,
    args_json TEXT NOT NULL,
    env_enc TEXT NOT NULL,
    auth_mode TEXT NOT NULL,
    auth_config_enc TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    verified_at TEXT
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_mcp_servers_slug_unique ON mcp_servers (slug);
CREATE INDEX IF NOT EXISTS idx_mcp_servers_enabled ON mcp_servers (enabled);
