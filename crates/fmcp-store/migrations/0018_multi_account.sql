-- Multi-account per MCP server, expand phase (ADR-013).
--
-- Creates `mcp_server_accounts` and backfills exactly one primary account per
-- existing server row (duplicate legacy server rows stay separate and are not
-- merged). Every existing VMCP rule, virtual-key grant and OAuth credential
-- row is pointed at the server's primary account. Legacy server-keyed columns
-- stay intact so the old read/write paths keep working until the account
-- path is green and migration 0020 drops them.
CREATE TABLE mcp_server_accounts (
    id TEXT PRIMARY KEY,
    server_id TEXT NOT NULL REFERENCES mcp_servers (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    handle TEXT NOT NULL CHECK (length(handle) >= 4 AND handle NOT GLOB '*[^a-z0-9]*'),
    is_primary INTEGER NOT NULL DEFAULT 0 CHECK (is_primary IN (0, 1)),
    email TEXT,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    auth_config_enc TEXT NOT NULL DEFAULT '',
    env_enc TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX idx_accounts_server ON mcp_server_accounts (server_id);
CREATE UNIQUE INDEX uq_accounts_server_handle ON mcp_server_accounts (server_id, handle);
CREATE UNIQUE INDEX uq_account_primary_per_server
    ON mcp_server_accounts (server_id) WHERE is_primary = 1;

WITH primary_accounts AS MATERIALIZED (
    SELECT
        id AS server_id,
        lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-4' ||
            substr(lower(hex(randomblob(2))), 2) || '-' ||
            substr('89ab', abs(random()) % 4 + 1, 1) ||
            substr(lower(hex(randomblob(2))), 2) || '-' ||
            lower(hex(randomblob(6))) AS account_id,
        name,
        auth_config_enc,
        env_enc,
        created_at,
        updated_at
    FROM mcp_servers
)
INSERT INTO mcp_server_accounts
    (id, server_id, name, handle, is_primary, email, enabled, auth_config_enc, env_enc, created_at, updated_at)
SELECT
    account_id,
    server_id,
    name,
    substr(replace(account_id, '-', ''), 1, 8),
    1,
    NULL,
    1,
    auth_config_enc,
    env_enc,
    created_at,
    updated_at
FROM primary_accounts;

-- OAuth credentials are keyed by account (ADR-013/Q6). The table is
-- rebuilt so one server can hold one row per account while legacy
-- `server_id` stays as a plain column for the expand phase; 0020 drops it
-- and makes account_id the primary key. Existing rows point at the
-- server's primary account and keep their ciphertext (re-sealed under
-- `oauth_cred:{account_id}` by the boot pass before serving).
CREATE TABLE oauth_credentials_new (
    account_id TEXT REFERENCES mcp_server_accounts (id) ON DELETE CASCADE,
    server_id TEXT NOT NULL REFERENCES mcp_servers (id) ON DELETE CASCADE,
    credentials_enc TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

INSERT INTO oauth_credentials_new (account_id, server_id, credentials_enc, updated_at)
SELECT
    (SELECT a.id FROM mcp_server_accounts a
     WHERE a.server_id = o.server_id AND a.is_primary = 1),
    o.server_id,
    o.credentials_enc,
    o.updated_at
FROM oauth_credentials o;

DROP TABLE oauth_credentials;
ALTER TABLE oauth_credentials_new RENAME TO oauth_credentials;
CREATE UNIQUE INDEX uq_oauth_credentials_account
    ON oauth_credentials (account_id) WHERE account_id IS NOT NULL;
CREATE INDEX idx_oauth_credentials_server ON oauth_credentials (server_id);

-- VMCP rules target accounts. The old UNIQUE (vmcp_id, server_id,
-- tool_pattern, mode) would forbid two accounts of one server sharing a
-- pattern, so the table is rebuilt with account_id in the key while the
-- legacy server_id column stays for the expand phase. Insert order keeps
-- rowid = attach order.
CREATE TABLE virtual_mcp_tools_new (
    id TEXT PRIMARY KEY,
    vmcp_id TEXT NOT NULL REFERENCES virtual_mcps (id) ON DELETE CASCADE,
    server_id TEXT NOT NULL REFERENCES mcp_servers (id) ON DELETE CASCADE,
    account_id TEXT REFERENCES mcp_server_accounts (id) ON DELETE CASCADE,
    tool_pattern TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('include', 'exclude'))
);

INSERT INTO virtual_mcp_tools_new (id, vmcp_id, server_id, account_id, tool_pattern, mode)
SELECT t.id, t.vmcp_id, t.server_id, a.id, t.tool_pattern, t.mode
FROM virtual_mcp_tools t
LEFT JOIN mcp_server_accounts a ON a.server_id = t.server_id AND a.is_primary = 1
ORDER BY t.rowid;

DROP TABLE virtual_mcp_tools;
ALTER TABLE virtual_mcp_tools_new RENAME TO virtual_mcp_tools;
CREATE INDEX idx_virtual_mcp_tools_vmcp ON virtual_mcp_tools (vmcp_id);
CREATE INDEX idx_virtual_mcp_tools_account ON virtual_mcp_tools (account_id);
CREATE UNIQUE INDEX uq_virtual_mcp_tools_scope
    ON virtual_mcp_tools (vmcp_id, server_id, COALESCE(account_id, ''), tool_pattern, mode);

-- Virtual-key grants target accounts. A legacy server grant maps to the
-- target server's primary account; a VMCP grant scoped by server_id maps to
-- that server's primary account; a target-wide VMCP grant fans out to the
-- primary account of every member server of that VMCP (primary_only). A
-- target-wide VMCP grant with no member server keeps one row with a NULL
-- account_id for the 0020 cleanup audit.
CREATE TABLE virtual_key_grants_new (
    id TEXT PRIMARY KEY,
    key_id TEXT NOT NULL REFERENCES virtual_keys (id) ON DELETE CASCADE,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('server', 'vmcp')),
    target_id TEXT NOT NULL,
    server_id TEXT NOT NULL DEFAULT '',
    account_id TEXT REFERENCES mcp_server_accounts (id) ON DELETE CASCADE,
    tool_pattern TEXT NOT NULL DEFAULT '',
    mode TEXT NOT NULL CHECK (mode IN ('all', 'include', 'exclude'))
);

WITH primaries AS MATERIALIZED (
    SELECT server_id, id FROM mcp_server_accounts WHERE is_primary = 1
)
INSERT INTO virtual_key_grants_new
    (id, key_id, target_kind, target_id, server_id, account_id, tool_pattern, mode)
SELECT
    lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-4' ||
        substr(lower(hex(randomblob(2))), 2) || '-' ||
        substr('89ab', abs(random()) % 4 + 1, 1) ||
        substr(lower(hex(randomblob(2))), 2) || '-' ||
        lower(hex(randomblob(6))),
    g.key_id,
    g.target_kind,
    g.target_id,
    g.server_id,
    p.id,
    g.tool_pattern,
    g.mode
FROM virtual_key_grants g
LEFT JOIN primaries p ON
    (g.target_kind = 'server' AND p.server_id = g.target_id)
    OR (g.target_kind = 'vmcp' AND g.server_id != '' AND p.server_id = g.server_id)
WHERE g.target_kind = 'server' OR g.server_id != '';

WITH primaries AS MATERIALIZED (
    SELECT server_id, id FROM mcp_server_accounts WHERE is_primary = 1
),
members AS MATERIALIZED (
    SELECT DISTINCT vmcp_id, server_id FROM virtual_mcp_tools
)
INSERT INTO virtual_key_grants_new
    (id, key_id, target_kind, target_id, server_id, account_id, tool_pattern, mode)
SELECT
    lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-4' ||
        substr(lower(hex(randomblob(2))), 2) || '-' ||
        substr('89ab', abs(random()) % 4 + 1, 1) ||
        substr(lower(hex(randomblob(2))), 2) || '-' ||
        lower(hex(randomblob(6))),
    g.key_id,
    g.target_kind,
    g.target_id,
    g.server_id,
    p.id,
    g.tool_pattern,
    g.mode
FROM virtual_key_grants g
JOIN members m ON m.vmcp_id = g.target_id
JOIN primaries p ON p.server_id = m.server_id
WHERE g.target_kind = 'vmcp' AND g.server_id = '';

INSERT INTO virtual_key_grants_new
    (id, key_id, target_kind, target_id, server_id, account_id, tool_pattern, mode)
SELECT
    lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-4' ||
        substr(lower(hex(randomblob(2))), 2) || '-' ||
        substr('89ab', abs(random()) % 4 + 1, 1) ||
        substr(lower(hex(randomblob(2))), 2) || '-' ||
        lower(hex(randomblob(6))),
    g.key_id,
    g.target_kind,
    g.target_id,
    g.server_id,
    NULL,
    g.tool_pattern,
    g.mode
FROM virtual_key_grants g
WHERE g.target_kind = 'vmcp'
  AND g.server_id = ''
  AND NOT EXISTS (SELECT 1 FROM virtual_mcp_tools t WHERE t.vmcp_id = g.target_id);

DROP TABLE virtual_key_grants;
ALTER TABLE virtual_key_grants_new RENAME TO virtual_key_grants;
CREATE INDEX idx_virtual_key_grants_key ON virtual_key_grants (key_id);
CREATE INDEX idx_virtual_key_grants_account ON virtual_key_grants (account_id);
CREATE UNIQUE INDEX uq_virtual_key_grants_scope
    ON virtual_key_grants (key_id, target_kind, target_id, server_id, COALESCE(account_id, ''), tool_pattern, mode);
