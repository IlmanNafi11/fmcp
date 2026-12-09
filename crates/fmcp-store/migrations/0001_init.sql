-- Base schema: app_meta, admin_users, sessions.
-- TEXT ids are uuid v4, filled by the caller (or the store helpers).
CREATE TABLE app_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE admin_users (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    admin_id TEXT NOT NULL REFERENCES admin_users (id) ON DELETE CASCADE,
    expires_at TEXT NOT NULL
);
