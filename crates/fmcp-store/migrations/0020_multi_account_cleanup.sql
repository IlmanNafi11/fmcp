-- Multi-account per MCP server, contract cleanup (ADR-013).
--
-- Runs only after every reader and writer uses accounts: credentials live in
-- mcp_server_accounts, OAuth is keyed by account_id, VMCP rules and virtual-key
-- grants target accounts. This migration rebuilds the three account-scoped
-- tables without their expand-phase server_id column and drops the legacy
-- server credential columns from mcp_servers.
--
-- Pre-flight audit (must be zero before this migration runs):
--   SELECT COUNT(*) FROM virtual_key_grants WHERE account_id IS NULL;
-- A legacy target-wide VMCP grant with no member accounts has no account to
-- fan out to (migration 0018 leaves it NULL); the NOT NULL rebuild below
-- aborts the migration transaction rather than silently dropping the row.
--
-- Rollback: destructive. Take a database backup before boot. To roll back,
-- restore that backup; alternatively recreate the legacy columns from the
-- primary account rows (mcp_servers.auth_config_enc/env_enc from the primary
-- account's sealed payload, and the legacy server_id columns on
-- oauth_credentials, virtual_mcp_tools and virtual_key_grants) and run the
-- previous binary.

-- OAuth credentials are keyed by account only; the legacy server_id column
-- and its index are dropped.
CREATE TABLE oauth_credentials_new (
    account_id TEXT PRIMARY KEY NOT NULL REFERENCES mcp_server_accounts (id) ON DELETE CASCADE,
    credentials_enc TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

INSERT INTO oauth_credentials_new (account_id, credentials_enc, updated_at)
SELECT account_id, credentials_enc, updated_at
FROM oauth_credentials
ORDER BY rowid;

DROP TABLE oauth_credentials;
ALTER TABLE oauth_credentials_new RENAME TO oauth_credentials;
CREATE INDEX idx_oauth_credentials_account ON oauth_credentials (account_id);

-- VMCP rules target accounts only; the server is derived from the account.
CREATE TABLE virtual_mcp_tools_new (
    id TEXT PRIMARY KEY,
    vmcp_id TEXT NOT NULL REFERENCES virtual_mcps (id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES mcp_server_accounts (id) ON DELETE CASCADE,
    tool_pattern TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('include', 'exclude'))
);

INSERT INTO virtual_mcp_tools_new (id, vmcp_id, account_id, tool_pattern, mode)
SELECT id, vmcp_id, account_id, tool_pattern, mode
FROM virtual_mcp_tools
ORDER BY rowid;

DROP TABLE virtual_mcp_tools;
ALTER TABLE virtual_mcp_tools_new RENAME TO virtual_mcp_tools;
CREATE INDEX idx_virtual_mcp_tools_vmcp ON virtual_mcp_tools (vmcp_id);
CREATE INDEX idx_virtual_mcp_tools_account ON virtual_mcp_tools (account_id);
CREATE UNIQUE INDEX uq_virtual_mcp_tools_scope
    ON virtual_mcp_tools (vmcp_id, account_id, tool_pattern, mode);

-- Virtual-key grants target accounts only; the legacy server scope column is
-- dropped and the server is derived from account_id.
CREATE TABLE virtual_key_grants_new (
    id TEXT PRIMARY KEY,
    key_id TEXT NOT NULL REFERENCES virtual_keys (id) ON DELETE CASCADE,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('server', 'vmcp')),
    target_id TEXT NOT NULL,
    account_id TEXT NOT NULL REFERENCES mcp_server_accounts (id) ON DELETE CASCADE,
    tool_pattern TEXT NOT NULL DEFAULT '',
    mode TEXT NOT NULL CHECK (mode IN ('all', 'include', 'exclude'))
);

INSERT INTO virtual_key_grants_new
    (id, key_id, target_kind, target_id, account_id, tool_pattern, mode)
SELECT id, key_id, target_kind, target_id, account_id, tool_pattern, mode
FROM virtual_key_grants
ORDER BY rowid;

DROP TABLE virtual_key_grants;
ALTER TABLE virtual_key_grants_new RENAME TO virtual_key_grants;
CREATE INDEX idx_virtual_key_grants_key ON virtual_key_grants (key_id);
CREATE INDEX idx_virtual_key_grants_account ON virtual_key_grants (account_id);
CREATE UNIQUE INDEX uq_virtual_key_grants_scope
    ON virtual_key_grants (key_id, target_kind, target_id, account_id, tool_pattern, mode);

-- Credentials live on accounts; the legacy server credential mirror is gone.
ALTER TABLE mcp_servers DROP COLUMN env_enc;
ALTER TABLE mcp_servers DROP COLUMN auth_config_enc;
