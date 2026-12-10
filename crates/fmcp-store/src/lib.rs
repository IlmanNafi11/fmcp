//! `fmcp-store`: SQLite persistence for FMCP.
//!
//! One `Store` owns a `SqlitePool`; migrations are embedded from `./migrations`
//! and applied on every boot (idempotent). WAL + foreign keys are enabled at
//! connection time.

pub mod catalog;
pub mod events;

use std::path::Path;

use fmcp_core::error::FmcpError;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

pub mod mcp_servers;
pub mod oauth_credentials;
pub mod r#virtual;
pub use events::EventsRepo;
pub use mcp_servers::{AuthSummary, McpServerSummary, McpServersRepo};
pub use oauth_credentials::{OAuthCredentialRepo, StoredCredentials};
pub use r#virtual::VirtualRepo;

/// Row of `admin_users`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AdminUser {
    pub id: String,
    pub email: String,
    pub password_hash: String,
    pub created_at: String,
}

/// Row of `sessions`.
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

fn map_db_error(e: sqlx::Error) -> FmcpError {
    if let sqlx::Error::Database(db) = &e
        && db.is_unique_violation()
    {
        return FmcpError::Conflict(db.to_string());
    }
    FmcpError::Database(e)
}

fn now_rfc3339() -> Result<String, FmcpError> {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|e| FmcpError::Internal(format!("timestamp formatting failed: {e}")))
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
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await?;
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|e| FmcpError::Storage(format!("migration failed: {e}")))?;
        Ok(Self { pool })
    }

    pub async fn get_meta(&self, key: &str) -> Result<Option<String>, FmcpError> {
        sqlx::query_scalar("SELECT value FROM app_meta WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    pub async fn set_meta(&self, key: &str, value: &str) -> Result<(), FmcpError> {
        sqlx::query(
            "INSERT INTO app_meta (key, value) VALUES (?, ?) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        Ok(())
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
    async fn meta_roundtrip() {
        let (_d, s) = open_store().await;
        assert_eq!(s.get_meta("boot_count").await.unwrap(), None);
        s.set_meta("boot_count", "1").await.unwrap();
        s.set_meta("boot_count", "2").await.unwrap();
        assert_eq!(s.get_meta("boot_count").await.unwrap(), Some("2".into()));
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
}
