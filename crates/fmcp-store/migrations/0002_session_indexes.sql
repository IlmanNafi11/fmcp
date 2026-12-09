-- Lookup/index support for sessions and admin uniqueness.
CREATE INDEX IF NOT EXISTS idx_sessions_expires ON sessions (expires_at);

CREATE UNIQUE INDEX IF NOT EXISTS idx_admin_email_unique ON admin_users (email);
