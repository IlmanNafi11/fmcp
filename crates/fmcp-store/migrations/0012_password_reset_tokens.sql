-- Password reset tokens: only sha256(token) is stored, never the plaintext.
-- One unused token per admin is enforced by the partial unique index; a new
-- request deletes the admin's prior unused rows in the same transaction.
CREATE TABLE password_reset_tokens (
    id TEXT PRIMARY KEY,
    admin_id TEXT NOT NULL REFERENCES admin_users (id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    used_at TEXT
);

CREATE UNIQUE INDEX uq_reset_active_admin ON password_reset_tokens (admin_id) WHERE used_at IS NULL;

CREATE INDEX idx_reset_tokens_expires ON password_reset_tokens (expires_at);
