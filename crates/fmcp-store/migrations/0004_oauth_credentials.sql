-- OAuth2 credentials per upstream server (plan 02 task 4). The whole
-- credential payload (client id/secret, access + refresh token) is sealed
-- with AES-256-GCM; only the owning server id is readable and the row
-- cascades when that server is deleted.
CREATE TABLE oauth_credentials (
    server_id TEXT PRIMARY KEY REFERENCES mcp_servers (id) ON DELETE CASCADE,
    credentials_enc TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
