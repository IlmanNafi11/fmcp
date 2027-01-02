//! `fmcp-store`: SQLite persistence for FMCP.
//!
//! One `Store` owns a `SqlitePool`; migrations are embedded from `./migrations`
//! and applied on every boot (idempotent). WAL + foreign keys are enabled at
//! connection time.

pub mod accounts;
pub mod catalog;
pub mod events;

use std::path::Path;
use std::time::Duration;

use fmcp_core::error::FmcpError;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};

pub mod mcp_servers;
pub mod oauth_credentials;
pub mod reset_tokens;
pub mod server_icons;
pub mod slug_registry;
pub mod r#virtual;

mod reseal;
pub use accounts::{
    Account, AccountSecrets, AccountWriteHook, AccountsRepo, NewAccount, UpdateAccount,
};
pub use events::EventsRepo;
pub use mcp_servers::{AuthSummary, McpServerSummary, McpServersRepo};
pub use oauth_credentials::{OAuthCredentialRepo, StoredCredentials};
pub use reset_tokens::{NewResetToken, RESEND_COOLDOWN, RESET_TOKEN_TTL, ResetToken};
pub use server_icons::{IconChange, IconMeta, MAX_ICON_BYTES, ServerIcon, ServerIconRepo};
pub use slug_registry::{SlugRegistryRepo, SlugTarget, TargetKind, is_reserved_slug};
pub use r#virtual::VirtualRepo;

/// Row of `admin_users`. `password_hash` is a credential: the manual `Debug`
/// impl redacts it so accidental `{:?}` logging never leaks the hash.
#[derive(Clone, sqlx::FromRow)]
pub struct AdminUser {
    pub id: String,
    pub email: String,
    pub password_hash: String,
    pub created_at: String,
}

impl std::fmt::Debug for AdminUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminUser")
            .field("id", &self.id)
            .field("email", &self.email)
            .field("password_hash", &"<redacted>")
            .field("created_at", &self.created_at)
            .finish()
    }
}

/// Row of `sessions`. `id` is the SHA-256 hex hash of the plaintext session
/// id — the plaintext is never persisted. Callers presenting a plaintext id
/// must hash before lookup/delete (see `fmcp-auth::session`); the store
/// itself treats `id` as an opaque stored key.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Session {
    pub id: String,
    pub admin_id: String,
    pub expires_at: String,
}

#[derive(Debug, Clone)]
pub struct Store {
    pool: sqlx::SqlitePool,
}

pub(crate) fn map_db_error(e: sqlx::Error) -> FmcpError {
    if let sqlx::Error::Database(db) = &e
        && db.is_unique_violation()
    {
        return FmcpError::Conflict(db.to_string());
    }
    FmcpError::Database(e)
}

/// One place states which mode a transaction opens in, so the write-first
/// rule cannot be missed at one site. `BEGIN IMMEDIATE` takes the RESERVED
/// (write) lock up front: a transaction that reads first and upgrades to a
/// write later can fail with `SQLITE_BUSY_SNAPSHOT` when another writer
/// commits in between, and `busy_timeout` does not retry that error. Every
/// write transaction in this crate opens here; the body commits on `Ok`
/// and rolls back on `Err`.
pub(crate) async fn immediate_tx<T>(
    pool: &sqlx::SqlitePool,
    f: impl AsyncFnOnce(&mut sqlx::Transaction<'_, sqlx::Sqlite>) -> Result<T, FmcpError>,
) -> Result<T, FmcpError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(FmcpError::Database)?;
    let out = f(&mut tx).await?;
    tx.commit().await.map_err(FmcpError::Database)?;
    Ok(out)
}

/// Read-only snapshot transaction: several SELECTs that must see one
/// consistent database state (e.g. totals and their facets). No write
/// happens, so a deferred BEGIN cannot hit the upgrade hazard; use
/// [`immediate_tx`] for anything that writes.
pub(crate) async fn read_tx<T>(
    pool: &sqlx::SqlitePool,
    f: impl AsyncFnOnce(&mut sqlx::Transaction<'_, sqlx::Sqlite>) -> Result<T, FmcpError>,
) -> Result<T, FmcpError> {
    let mut tx = pool.begin().await.map_err(FmcpError::Database)?;
    let out = f(&mut tx).await?;
    tx.commit().await.map_err(FmcpError::Database)?;
    Ok(out)
}

pub(crate) fn now_rfc3339() -> Result<String, FmcpError> {
    // Delegates to the single core implementation; the Result wrapper keeps
    // existing store-internal call sites (`now_rfc3339()?`) unchanged.
    let now = fmcp_core::datetime::now_rfc3339();
    if now.is_empty() {
        Err(FmcpError::Internal("timestamp formatting failed".into()))
    } else {
        Ok(now)
    }
}

/// The documented 0020 audit query (docs/architecture/data.md and the 0020
/// header): grants with no account cannot survive the 0020 rebuild.
const AUDIT_NULL_ACCOUNT_GRANTS: &str =
    "SELECT COUNT(*) FROM virtual_key_grants WHERE account_id IS NULL";

/// Run the 0020 audit before migrating when 0020 is still pending: a grant
/// with no account surfaces as an explicit, actionable error naming the
/// offending row count and the audit query, instead of an opaque NOT NULL
/// crash mid-migration. The 0020 constraint itself stays the hard gate.
async fn precheck_pending_0020(pool: &SqlitePool) -> Result<(), FmcpError> {
    let has_migrations: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_one(pool)
    .await
    .map_err(FmcpError::Database)?;
    if has_migrations == 0 {
        return Ok(());
    }
    let applied: i64 = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
        .fetch_one(pool)
        .await
        .map_err(FmcpError::Database)?;
    if applied >= 20 {
        return Ok(());
    }
    let has_account_column: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('virtual_key_grants') WHERE name = 'account_id'",
    )
    .fetch_one(pool)
    .await
    .map_err(FmcpError::Database)?;
    if has_account_column == 0 {
        return Ok(());
    }
    let null_grants: i64 = sqlx::query_scalar(AUDIT_NULL_ACCOUNT_GRANTS)
        .fetch_one(pool)
        .await
        .map_err(FmcpError::Database)?;
    if null_grants > 0 {
        return Err(FmcpError::Storage(format!(
            "boot pre-check failed: {null_grants} virtual key grant(s) have no account \
             (account_id IS NULL) and migration 0020 cannot rebuild them. Resolve or delete \
             those grants before boot; audit query: {AUDIT_NULL_ACCOUNT_GRANTS}"
        )));
    }
    Ok(())
}

impl Store {
    /// Shared pool for sibling repos (registry, oauth credentials, catalog).
    pub fn pool(&self) -> &sqlx::SqlitePool {
        &self.pool
    }

    /// Open (creating if needed) the database at `db_path` and run migrations.
    pub async fn open(db_path: &Path) -> Result<Self, FmcpError> {
        let options = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await?;
        precheck_pending_0020(&pool).await?;
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|e| FmcpError::Storage(format!("migration failed: {e}")))?;
        Ok(Self { pool })
    }

    pub async fn count_admins(&self) -> Result<i64, FmcpError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM admin_users")
            .fetch_one(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    /// Insert an admin; the email is lowercased and must be unique.
    pub async fn insert_admin(
        &self,
        email: &str,
        password_hash: &str,
    ) -> Result<AdminUser, FmcpError> {
        let admin = AdminUser {
            id: uuid::Uuid::new_v4().to_string(),
            email: email.to_lowercase(),
            password_hash: password_hash.to_owned(),
            created_at: now_rfc3339()?,
        };
        sqlx::query(
            "INSERT INTO admin_users (id, email, password_hash, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(&admin.id)
        .bind(&admin.email)
        .bind(&admin.password_hash)
        .bind(&admin.created_at)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(admin)
    }

    pub async fn get_admin_by_email(&self, email: &str) -> Result<Option<AdminUser>, FmcpError> {
        sqlx::query_as::<_, AdminUser>(
            "SELECT id, email, password_hash, created_at FROM admin_users WHERE email = ?",
        )
        .bind(email.to_lowercase())
        .fetch_optional(&self.pool)
        .await
        .map_err(FmcpError::Database)
    }

    pub async fn get_admin_by_id(&self, id: &str) -> Result<Option<AdminUser>, FmcpError> {
        sqlx::query_as::<_, AdminUser>(
            "SELECT id, email, password_hash, created_at FROM admin_users WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(FmcpError::Database)
    }

    #[cfg(test)]
    pub async fn list_admins(&self) -> Result<Vec<AdminUser>, FmcpError> {
        sqlx::query_as::<_, AdminUser>(
            "SELECT id, email, password_hash, created_at FROM admin_users \
             ORDER BY created_at, email",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)
    }

    pub async fn insert_session(&self, session: &Session) -> Result<(), FmcpError> {
        sqlx::query("INSERT INTO sessions (id, admin_id, expires_at) VALUES (?, ?, ?)")
            .bind(&session.id)
            .bind(&session.admin_id)
            .bind(&session.expires_at)
            .execute(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        Ok(())
    }

    pub async fn get_session(&self, id: &str) -> Result<Option<Session>, FmcpError> {
        sqlx::query_as::<_, Session>("SELECT id, admin_id, expires_at FROM sessions WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    pub async fn delete_session(&self, id: &str) -> Result<(), FmcpError> {
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        Ok(())
    }

    /// Delete and count sessions whose `expires_at` is at or before `now_rfc3339`.
    pub async fn delete_expired_sessions(&self, now_rfc3339: &str) -> Result<u64, FmcpError> {
        let result = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
            .bind(now_rfc3339)
            .execute(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        Ok(result.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn open_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("test.db")).await.unwrap();
        (dir, store)
    }

    #[tokio::test]
    async fn reopen_runs_migrations_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        Store::open(&path).await.unwrap();
        Store::open(&path).await.unwrap(); // boot kedua
    }

    #[tokio::test]
    async fn admin_email_is_lowercased_and_unique() {
        let (_d, s) = open_store().await;
        s.insert_admin("A@B.com", "hash").await.unwrap();
        let err = s.insert_admin("a@b.com", "hash2").await.unwrap_err();
        assert!(matches!(err, FmcpError::Conflict(_)));
        assert_eq!(
            s.get_admin_by_email("a@b.com")
                .await
                .unwrap()
                .unwrap()
                .email,
            "a@b.com"
        );
    }

    #[tokio::test]
    async fn expired_sessions_are_counted_and_deleted() {
        let (_d, s) = open_store().await;
        s.insert_admin("a@b.c", "h").await.unwrap();
        let admin = s.get_admin_by_email("a@b.c").await.unwrap().unwrap();
        s.insert_session(&Session {
            id: "s1".into(),
            admin_id: admin.id.clone(),
            expires_at: "2020-01-01T00:00:00.000Z".into(),
        })
        .await
        .unwrap();
        s.insert_session(&Session {
            id: "s2".into(),
            admin_id: admin.id,
            expires_at: "2999-01-01T00:00:00.000Z".into(),
        })
        .await
        .unwrap();
        assert_eq!(
            s.delete_expired_sessions("2026-01-01T00:00:00.000Z")
                .await
                .unwrap(),
            1
        );
        assert!(s.get_session("s1").await.unwrap().is_none());
        assert!(s.get_session("s2").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn admin_crud_helpers() {
        let (_d, s) = open_store().await;
        assert_eq!(s.count_admins().await.unwrap(), 0);
        s.insert_admin("Root@Example.com", "hash").await.unwrap();
        assert_eq!(s.count_admins().await.unwrap(), 1);
        let listed = s.list_admins().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].email, "root@example.com");
        let by_email = s
            .get_admin_by_email("ROOT@example.com")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(by_email.email, "root@example.com");
        let by_id = s.get_admin_by_id(&by_email.id).await.unwrap().unwrap();
        assert_eq!(by_id.id, by_email.id);
        assert_eq!(by_id.password_hash, "hash");
        assert!(by_id.created_at.contains('T'));
    }

    #[tokio::test]
    async fn delete_session_removes_exactly_one() {
        let (_d, s) = open_store().await;
        s.insert_admin("a@b.c", "h").await.unwrap();
        let admin = s.get_admin_by_email("a@b.c").await.unwrap().unwrap();
        s.insert_session(&Session {
            id: "s1".into(),
            admin_id: admin.id.clone(),
            expires_at: "2999-01-01T00:00:00.000Z".into(),
        })
        .await
        .unwrap();
        s.insert_session(&Session {
            id: "s2".into(),
            admin_id: admin.id,
            expires_at: "2999-01-01T00:00:00.000Z".into(),
        })
        .await
        .unwrap();
        s.delete_session("s1").await.unwrap();
        assert!(s.get_session("s1").await.unwrap().is_none());
        assert!(s.get_session("s2").await.unwrap().is_some());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_writers_do_not_hit_database_locked() {
        // Regression: the 5-connection WAL pool without busy_timeout failed
        // concurrent writers with `database is locked`. busy_timeout(5s) on
        // every connection must let all writers complete.
        let (_d, s) = open_store().await;
        let mut handles = Vec::new();
        for task in 0..8 {
            let store = s.clone();
            handles.push(tokio::spawn(async move {
                for i in 0..20 {
                    store
                        .insert_admin(&format!("w-{task}-{i}@example.test"), "h")
                        .await
                        .unwrap_or_else(|e| panic!("writer {task} iter {i} failed: {e:?}"));
                }
            }));
        }
        for h in handles {
            h.await.unwrap();
        }
        assert_eq!(s.count_admins().await.unwrap(), 160);
    }

    #[tokio::test]
    async fn migration_0017_drops_app_meta_and_keeps_every_other_row() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pre-0017.db");
        let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}?mode=rwc", path.display()))
            .await
            .unwrap();

        // Apply 0001-0016 only, then seed one row per core table.
        let mut pre = sqlx::migrate!("./migrations");
        pre.migrations = std::borrow::Cow::Owned(
            pre.migrations
                .iter()
                .filter(|m| m.version <= 16)
                .cloned()
                .collect(),
        );
        pre.run(&pool).await.unwrap();

        for sql in [
            "INSERT INTO app_meta (key, value) VALUES ('boot_count', '3')",
            "INSERT INTO admin_users (id, email, password_hash, created_at) \
             VALUES ('a1', 'a@x.test', 'h', '2026-01-01T00:00:00Z')",
            "INSERT INTO sessions (id, admin_id, expires_at) \
             VALUES ('s1', 'a1', '2999-01-01T00:00:00Z')",
            "INSERT INTO virtual_keys (id, name, token_hash, display_id, created_at) \
             VALUES ('k1', 'k', 'hash', 'fmk_…k1', '2026-01-01T00:00:00Z')",
            "INSERT INTO events (at, level, message) \
             VALUES ('2026-01-01T00:00:00Z', 'info', 'boot')",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let tables_before: Vec<String> =
            sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(tables_before.iter().any(|t| t == "app_meta"));
        pool.close().await;

        // Boot through Store::open: 0017 drops app_meta.
        let store = Store::open(&path).await.unwrap();
        let tables_after: Vec<String> =
            sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
                .fetch_all(store.pool())
                .await
                .unwrap();
        let mut expected = tables_before.clone();
        expected.retain(|t| t != "app_meta");
        expected.push("mcp_server_accounts".into());
        expected.sort();
        assert_eq!(
            tables_after, expected,
            "app_meta dropped; 0018 adds accounts"
        );
        assert!(store.get_admin_by_id("a1").await.unwrap().is_some());
        assert!(store.get_session("s1").await.unwrap().is_some());
        let keys: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM virtual_keys")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(keys, 1);
        let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(events, 1);
        let legacy_accounts: (Option<String>, Option<String>) =
            sqlx::query_as("SELECT account_id, account_label FROM events WHERE message = 'boot'")
                .fetch_one(store.pool())
                .await
                .unwrap();
        assert_eq!(
            legacy_accounts,
            (None, None),
            "0019 adds nullable event account columns; old rows keep null"
        );
        let account_index: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_events_account'",
        )
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(account_index, 1);
        let version: i64 = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(version, 20);
    }

    #[tokio::test]
    async fn boot_precheck_names_null_account_grants_before_0020_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pre-0020.db");
        let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}?mode=rwc", path.display()))
            .await
            .unwrap();

        // Apply 0001-0019 only, then seed the shape migration 0020 cannot
        // rebuild: a target-wide VMCP grant with no member servers, the
        // expand window 0018 documents, leaves `account_id` NULL.
        let mut pre = sqlx::migrate!("./migrations");
        pre.migrations = std::borrow::Cow::Owned(
            pre.migrations
                .iter()
                .filter(|m| m.version <= 19)
                .cloned()
                .collect(),
        );
        pre.run(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO virtual_keys (id, name, token_hash, display_id, created_at) \
             VALUES ('k1', 'k', 'hash', 'fmk_…k1', '2026-01-01T00:00:00Z')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO virtual_mcps (id, slug, name, description, created_at, updated_at) \
             VALUES ('vmcp-1', 'design', 'Design', NULL, '2026-01-01T00:00:00Z', \
             '2026-01-01T00:00:00Z')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO virtual_key_grants \
             (id, key_id, target_kind, target_id, account_id, tool_pattern, mode) \
             VALUES ('g1', 'k1', 'vmcp', 'vmcp-1', NULL, '', 'all')",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;

        // Boot through Store::open: the pre-check must fail BEFORE 0020,
        // naming the offending row count and the audit SQL, instead of an
        // opaque NOT NULL crash mid-migration.
        let err = Store::open(&path)
            .await
            .expect_err("NULL-account grant must stop boot before 0020");
        let message = err.to_string();
        assert!(
            message.contains("1 virtual key grant"),
            "pre-check must name the offending row count: {message}"
        );
        assert!(
            message.contains("account_id IS NULL"),
            "pre-check must name the audit query: {message}"
        );
    }

    #[test]
    fn admin_user_debug_redacts_password_hash() {
        let admin = AdminUser {
            id: "1".into(),
            email: "a@b.c".into(),
            password_hash: "$argon2id$secret-hash-value".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
        };
        let dbg = format!("{admin:?}");
        assert!(
            !dbg.contains("secret-hash-value"),
            "debug leaked hash: {dbg}"
        );
        assert!(dbg.contains("<redacted>"));
    }
}
