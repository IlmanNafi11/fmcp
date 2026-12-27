//! Password reset token persistence.
//!
//! Only `token_hash = sha256_hex(plaintext)` is stored; the plaintext lives in
//! the email link the caller sends and is never persisted or logged. A token is
//! consumed exactly once (`used_at` set) and expires at `expires_at`.

use std::time::Duration;

use fmcp_core::error::FmcpError;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::{Store, now_rfc3339};

/// Lifetime of a reset link (fixed per design).
pub const RESET_TOKEN_TTL: Duration = Duration::from_secs(30 * 60);
/// Minimum gap between two reset emails for the same admin (fixed per design).
pub const RESEND_COOLDOWN: Duration = Duration::from_secs(45);

/// Row of `password_reset_tokens`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ResetToken {
    pub id: String,
    pub admin_id: String,
    pub token_hash: String,
    pub created_at: String,
    pub expires_at: String,
    pub used_at: Option<String>,
}

/// A token ready to be stored.
#[derive(Debug, Clone)]
pub struct NewResetToken {
    pub id: String,
    pub admin_id: String,
    pub token_hash: String,
    pub created_at: String,
    pub expires_at: String,
}

/// Insert one reset-token row on an open transaction. Shared by the
/// replace and consume paths so the five-column INSERT has one home.
async fn insert_reset_token_row(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    token: &NewResetToken,
) -> Result<(), FmcpError> {
    sqlx::query(
        "INSERT INTO password_reset_tokens \
         (id, admin_id, token_hash, created_at, expires_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&token.id)
    .bind(&token.admin_id)
    .bind(&token.token_hash)
    .bind(&token.created_at)
    .bind(&token.expires_at)
    .execute(&mut **tx)
    .await
    .map_err(crate::map_db_error)?;
    Ok(())
}

fn add_duration_rfc3339(base: &str, delta: Duration) -> Result<String, FmcpError> {
    let parsed = OffsetDateTime::parse(base, &Rfc3339)
        .map_err(|e| FmcpError::Storage(format!("corrupt timestamp {base:?}: {e}")))?;
    let delta = time::Duration::try_from(delta)
        .map_err(|_| FmcpError::Config("reset duration out of range".into()))?;
    parsed
        .checked_add(delta)
        .ok_or_else(|| FmcpError::Internal("timestamp overflow".into()))?
        .format(&Rfc3339)
        .map_err(|e| FmcpError::Internal(format!("timestamp formatting failed: {e}")))
}

impl ResetToken {
    /// True while the token can still be used: unused and not expired.
    pub fn is_active(&self, now: &str) -> bool {
        self.used_at.is_none() && self.expires_at.as_str() > now
    }
}

impl Store {
    /// Delete the admin's unused tokens and insert `token` in one transaction
    /// so the partial unique index (`WHERE used_at IS NULL`) always holds.
    pub async fn replace_active_reset_token(&self, token: &NewResetToken) -> Result<(), FmcpError> {
        crate::immediate_tx(self.pool(), async |tx| {
            sqlx::query("DELETE FROM password_reset_tokens WHERE admin_id = ? AND used_at IS NULL")
                .bind(&token.admin_id)
                .execute(&mut **tx)
                .await
                .map_err(FmcpError::Database)?;
            insert_reset_token_row(tx, token).await?;
            Ok(())
        })
        .await
    }

    /// Insert a token without clearing prior rows; the partial unique index
    /// rejects a second unused token for the same admin.
    pub async fn insert_reset_token(&self, token: &NewResetToken) -> Result<(), FmcpError> {
        crate::immediate_tx(self.pool(), async |tx| {
            insert_reset_token_row(tx, token).await
        })
        .await
    }

    /// The admin's single active (unused) token, if any.
    pub async fn active_reset_token_for_admin(
        &self,
        admin_id: &str,
    ) -> Result<Option<ResetToken>, FmcpError> {
        sqlx::query_as::<_, ResetToken>(
            "SELECT id, admin_id, token_hash, created_at, expires_at, used_at \
             FROM password_reset_tokens WHERE admin_id = ? AND used_at IS NULL \
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(admin_id)
        .fetch_optional(self.pool())
        .await
        .map_err(FmcpError::Database)
    }

    /// Look a token up by its stored hash (any state; caller checks activity).
    pub async fn reset_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ResetToken>, FmcpError> {
        sqlx::query_as::<_, ResetToken>(
            "SELECT id, admin_id, token_hash, created_at, expires_at, used_at \
             FROM password_reset_tokens WHERE token_hash = ?",
        )
        .bind(token_hash)
        .fetch_optional(self.pool())
        .await
        .map_err(FmcpError::Database)
    }

    /// Consume `token_hash` and apply the password change in one transaction:
    /// set `used_at`, update the admin's hash, delete every session of that
    /// admin, and delete the admin's remaining reset tokens. Returns the admin
    /// id when the token was active at `now`; `None` when missing, used, or
    /// expired (nothing is changed).
    pub async fn consume_reset_token(
        &self,
        token_hash: &str,
        new_password_hash: &str,
        now: &str,
    ) -> Result<Option<String>, FmcpError> {
        crate::immediate_tx(self.pool(), async |tx| {
            // Write first: the active check lives in the UPDATE's WHERE, so
            // no read precedes the write, and `BEGIN IMMEDIATE` already holds
            // the write lock, so the upgrade hazard cannot occur.
            let consumed = sqlx::query_as::<_, (String,)>(
                "UPDATE password_reset_tokens SET used_at = ? \
                 WHERE token_hash = ? AND used_at IS NULL AND expires_at > ? \
                 RETURNING admin_id",
            )
            .bind(now)
            .bind(token_hash)
            .bind(now)
            .fetch_optional(&mut **tx)
            .await
            .map_err(FmcpError::Database)?;
            let Some((admin_id,)) = consumed else {
                return Ok(None);
            };
            sqlx::query("UPDATE admin_users SET password_hash = ? WHERE id = ?")
                .bind(new_password_hash)
                .bind(&admin_id)
                .execute(&mut **tx)
                .await
                .map_err(FmcpError::Database)?;
            sqlx::query("DELETE FROM sessions WHERE admin_id = ?")
                .bind(&admin_id)
                .execute(&mut **tx)
                .await
                .map_err(FmcpError::Database)?;
            sqlx::query("DELETE FROM password_reset_tokens WHERE admin_id = ?")
                .bind(&admin_id)
                .execute(&mut **tx)
                .await
                .map_err(FmcpError::Database)?;
            Ok(Some(admin_id))
        })
        .await
    }

    /// Delete the admin's unused tokens; returns how many were removed.
    pub async fn delete_unused_reset_tokens(&self, admin_id: &str) -> Result<u64, FmcpError> {
        let result =
            sqlx::query("DELETE FROM password_reset_tokens WHERE admin_id = ? AND used_at IS NULL")
                .bind(admin_id)
                .execute(self.pool())
                .await
                .map_err(FmcpError::Database)?;
        Ok(result.rows_affected())
    }

    /// Delete tokens whose `expires_at` is at or before `now`; used tokens are
    /// always eligible.
    pub async fn delete_expired_reset_tokens(&self, now: &str) -> Result<u64, FmcpError> {
        let result = sqlx::query(
            "DELETE FROM password_reset_tokens WHERE expires_at <= ? OR used_at IS NOT NULL",
        )
        .bind(now)
        .execute(self.pool())
        .await
        .map_err(FmcpError::Database)?;
        Ok(result.rows_affected())
    }
}

impl Store {
    /// RFC3339 timestamp `base + RESET_TOKEN_TTL`; used by the service.
    pub fn reset_token_expiry(base: &str) -> Result<String, FmcpError> {
        add_duration_rfc3339(base, RESET_TOKEN_TTL)
    }

    /// RFC3339 timestamp `base + RESEND_COOLDOWN`; used by the service.
    pub fn resend_cooldown_until(base: &str) -> Result<String, FmcpError> {
        add_duration_rfc3339(base, RESEND_COOLDOWN)
    }

    /// Current time as RFC3339 (single source for reset timestamps).
    pub fn now_rfc3339() -> Result<String, FmcpError> {
        now_rfc3339()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    async fn setup() -> (tempfile::TempDir, Store, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).await.unwrap();
        let admin = store.insert_admin("a@b.c", "old-hash").await.unwrap();
        (dir, store, admin.id)
    }

    fn token(admin_id: &str, hash: &str, created: &str, expires: &str) -> NewResetToken {
        NewResetToken {
            id: uuid::Uuid::new_v4().to_string(),
            admin_id: admin_id.into(),
            token_hash: hash.into(),
            created_at: created.into(),
            expires_at: expires.into(),
        }
    }

    #[tokio::test]
    async fn second_unused_token_for_same_admin_is_rejected() {
        let (_d, s, admin) = setup().await;
        s.insert_reset_token(&token(
            &admin,
            "h1",
            "2026-12-23T00:00:00Z",
            "2026-12-23T00:30:00Z",
        ))
        .await
        .unwrap();
        let err = s
            .insert_reset_token(&token(
                &admin,
                "h2",
                "2026-12-23T00:01:00Z",
                "2026-12-23T00:31:00Z",
            ))
            .await
            .unwrap_err();
        assert!(
            matches!(err, FmcpError::Conflict(_)),
            "partial unique index must reject: {err:?}"
        );
    }

    #[tokio::test]
    async fn replace_active_token_keeps_one_unused_row() {
        let (_d, s, admin) = setup().await;
        s.replace_active_reset_token(&token(
            &admin,
            "h1",
            "2026-12-23T00:00:00Z",
            "2026-12-23T00:30:00Z",
        ))
        .await
        .unwrap();
        s.replace_active_reset_token(&token(
            &admin,
            "h2",
            "2026-12-23T00:02:00Z",
            "2026-12-23T00:32:00Z",
        ))
        .await
        .unwrap();
        let active = s
            .active_reset_token_for_admin(&admin)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(active.token_hash, "h2");
        assert!(s.reset_token_by_hash("h1").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn consume_is_single_use_and_revokes_sessions() {
        let (_d, s, admin) = setup().await;
        s.replace_active_reset_token(&token(
            &admin,
            "h1",
            "2026-12-23T00:00:00Z",
            "2026-12-23T00:30:00Z",
        ))
        .await
        .unwrap();
        s.insert_session(&Session {
            id: "s1".into(),
            admin_id: admin.clone(),
            expires_at: "2999-01-01T00:00:00Z".into(),
        })
        .await
        .unwrap();
        let got = s
            .consume_reset_token("h1", "new-hash", "2026-12-23T00:10:00Z")
            .await
            .unwrap();
        assert_eq!(got.as_deref(), Some(admin.as_str()));
        let row = s.get_admin_by_id(&admin).await.unwrap().unwrap();
        assert_eq!(row.password_hash, "new-hash");
        assert!(
            s.get_session("s1").await.unwrap().is_none(),
            "sessions revoked"
        );
        assert!(
            s.reset_token_by_hash("h1").await.unwrap().is_none(),
            "token deleted"
        );
        // Replay of the same hash finds nothing.
        assert_eq!(
            s.consume_reset_token("h1", "other", "2026-12-23T00:11:00Z")
                .await
                .unwrap(),
            None
        );
    }

    /// C5: concurrent callers on one token must not surface a
    /// database-locked error. `consume_reset_token` used a deferred `BEGIN`
    /// (read, then upgrade); with several callers racing, one caller's
    /// write commits between another's read and write, SQLite returns
    /// `SQLITE_BUSY_SNAPSHOT` (517) which `busy_timeout` does not retry,
    /// and the user sees "reset failed". `BEGIN IMMEDIATE` takes the write
    /// lock up front, so the upgrade cannot fail. Exactly one caller wins.
    #[tokio::test]
    async fn concurrent_consume_never_reports_database_locked() {
        let (_d, s, admin) = setup().await;
        s.replace_active_reset_token(&token(
            &admin,
            "h1",
            "2026-12-23T00:00:00Z",
            "2026-12-23T00:30:00Z",
        ))
        .await
        .unwrap();
        let now = "2026-12-23T00:10:00Z";
        let mut tasks = Vec::new();
        for i in 0..8 {
            let s = s.clone();
            tasks.push(tokio::spawn(async move {
                s.consume_reset_token("h1", &format!("hash-{i}"), now).await
            }));
        }
        let mut winners = 0;
        for t in tasks {
            match t.await.unwrap() {
                Ok(Some(_)) => winners += 1,
                Ok(None) => {}
                Err(e) => panic!("concurrent consume must not error: {e:?}"),
            }
        }
        assert_eq!(winners, 1, "exactly one caller consumes the token");
    }

    #[tokio::test]
    async fn expired_or_used_token_is_not_consumed() {
        let (_d, s, admin) = setup().await;
        s.replace_active_reset_token(&token(
            &admin,
            "h1",
            "2026-12-23T00:00:00Z",
            "2026-12-23T00:30:00Z",
        ))
        .await
        .unwrap();
        // Boundary: now == expires_at means expired.
        assert_eq!(
            s.consume_reset_token("h1", "new-hash", "2026-12-23T00:30:00Z")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            s.get_admin_by_id(&admin)
                .await
                .unwrap()
                .unwrap()
                .password_hash,
            "old-hash"
        );
        // One second before expiry still works.
        assert!(
            s.consume_reset_token("h1", "new-hash", "2026-12-23T00:29:59Z")
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(
            s.consume_reset_token("h1", "third", "2026-12-23T00:29:59Z")
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn expired_and_used_rows_are_pruned() {
        let (_d, s, admin) = setup().await;
        s.insert_reset_token(&token(
            &admin,
            "old",
            "2026-12-23T00:00:00Z",
            "2026-12-23T00:10:00Z",
        ))
        .await
        .unwrap();
        // Mark the old row used so a fresh unused row can coexist.
        sqlx::query("UPDATE password_reset_tokens SET used_at = ? WHERE token_hash = 'old'")
            .bind("2026-12-23T00:05:00Z")
            .execute(s.pool())
            .await
            .unwrap();
        s.insert_reset_token(&token(
            &admin,
            "live",
            "2026-12-23T00:20:00Z",
            "2026-12-23T00:50:00Z",
        ))
        .await
        .unwrap();
        assert_eq!(
            s.delete_expired_reset_tokens("2026-12-23T00:25:00Z")
                .await
                .unwrap(),
            1
        );
        assert!(s.reset_token_by_hash("old").await.unwrap().is_none());
        assert!(s.reset_token_by_hash("live").await.unwrap().is_some());
        assert_eq!(s.delete_unused_reset_tokens(&admin).await.unwrap(), 1);
        assert!(s.reset_token_by_hash("live").await.unwrap().is_none());
    }

    #[test]
    fn expiry_helpers_add_the_fixed_durations() {
        let base = "2026-12-23T00:00:00Z";
        assert_eq!(
            Store::reset_token_expiry(base).unwrap(),
            "2026-12-23T00:30:00Z"
        );
        assert_eq!(
            Store::resend_cooldown_until(base).unwrap(),
            "2026-12-23T00:00:45Z"
        );
        let row = ResetToken {
            id: "1".into(),
            admin_id: "a".into(),
            token_hash: "h".into(),
            created_at: base.into(),
            expires_at: "2026-12-23T00:30:00Z".into(),
            used_at: None,
        };
        assert!(row.is_active("2026-12-23T00:29:59Z"));
        assert!(!row.is_active("2026-12-23T00:30:00Z"));
    }
}
