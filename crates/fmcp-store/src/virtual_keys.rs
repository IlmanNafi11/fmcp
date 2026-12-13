//! Virtual-key repo implementation, split out of `super::virtual`.
//!
//! `VirtualRepo` stays the single public type (re-exported through
//! `fmcp_store::r#virtual`); this submodule only holds its virtual-key
//! method impl block so the VMCP half and the key half can evolve
//! independently without breaking external `fmcp_store::VirtualRepo`
//! imports.

use fmcp_core::crypto::{generate_virtual_key, sha256_hex};
use fmcp_core::error::FmcpError;

use crate::r#virtual::{
    Grant, GrantMode, GrantTarget, KEY_COLUMNS, NewKey, VirtualKey, VirtualRepo, map_db_error,
    now_rfc3339,
};

impl VirtualRepo {
    // --- Virtual keys ---

    /// Create a key and return it together with the plaintext token. The
    /// token is returned exactly once — only its SHA-256 hash is persisted;
    /// `display_id` is a non-secret label derived from the key UUID.
    pub async fn create_key(&self, input: &NewKey) -> Result<(VirtualKey, String), FmcpError> {
        let plaintext = generate_virtual_key();
        let id = uuid::Uuid::new_v4().to_string();
        let key = VirtualKey {
            display_id: format!("fmk_…{}", &id[..4.min(id.len())]),
            id: id.clone(),
            name: input.name.clone(),
            created_at: now_rfc3339()?,
            expires_at: input.expires_at.clone(),
            revoked_at: None,
            last_used_at: None,
        };
        sqlx::query(
            "INSERT INTO virtual_keys \
             (id, name, token_hash, display_id, created_at, expires_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&key.id)
        .bind(&key.name)
        .bind(sha256_hex(&plaintext))
        .bind(&key.display_id)
        .bind(&key.created_at)
        .bind(&key.expires_at)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok((key, plaintext))
    }

    pub async fn list_keys(&self) -> Result<Vec<VirtualKey>, FmcpError> {
        sqlx::query_as(KEY_COLUMNS)
            .fetch_all(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    pub async fn get_key(&self, id: &str) -> Result<Option<VirtualKey>, FmcpError> {
        sqlx::query_as(&format!("{KEY_COLUMNS} WHERE id = ?"))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    /// Constant-time-compare-friendly lookup: hash first, then index.
    pub async fn get_key_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<VirtualKey>, FmcpError> {
        sqlx::query_as(&format!("{KEY_COLUMNS} WHERE token_hash = ?"))
            .bind(token_hash)
            .fetch_optional(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    /// Revoke in place; the record (and its grants) stay for auditing.
    pub async fn revoke_key(&self, id: &str) -> Result<(), FmcpError> {
        let res = sqlx::query("UPDATE virtual_keys SET revoked_at = ? WHERE id = ?")
            .bind(now_rfc3339()?)
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        if res.rows_affected() == 0 {
            return Err(FmcpError::NotFound("virtual key not found".into()));
        }
        Ok(())
    }

    /// Replace the grant set of a key atomically; unknown key → NotFound.
    pub async fn set_grants(&self, key_id: &str, grants: &[Grant]) -> Result<(), FmcpError> {
        // BEGIN IMMEDIATE takes the RESERVED lock up front. The deferred
        // BEGIN sqlx issues by default lets this connection read first and
        // upgrade to a write later; if another writer commits in between,
        // SQLite returns SQLITE_BUSY_SNAPSHOT immediately (busy_timeout is
        // NOT retried) and the caller sees `database is locked`.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(FmcpError::Database)?;
        let exists: Option<String> = sqlx::query_scalar("SELECT id FROM virtual_keys WHERE id = ?")
            .bind(key_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(FmcpError::Database)?;
        if exists.is_none() {
            return Err(FmcpError::NotFound("virtual key not found".into()));
        }
        sqlx::query("DELETE FROM virtual_key_grants WHERE key_id = ?")
            .bind(key_id)
            .execute(&mut *tx)
            .await
            .map_err(FmcpError::Database)?;
        for grant in grants {
            let (kind, target_id) = grant.target.to_wire();
            sqlx::query(
                "INSERT INTO virtual_key_grants \
                 (id, key_id, target_kind, target_id, server_id, tool_pattern, mode) \
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(key_id)
            .bind(kind)
            .bind(target_id)
            .bind(grant.server_id.as_deref().unwrap_or(""))
            .bind(grant.tool_pattern.as_deref().unwrap_or(""))
            .bind(grant.mode_to_wire())
            .execute(&mut *tx)
            .await
            .map_err(map_db_error)?;
        }
        tx.commit().await.map_err(FmcpError::Database)?;
        Ok(())
    }

    pub async fn grants_for_key(&self, key_id: &str) -> Result<Vec<Grant>, FmcpError> {
        let rows: Vec<(String, String, String, Option<String>, String)> = sqlx::query_as(
            "SELECT target_kind, target_id, server_id, tool_pattern, mode \
             FROM virtual_key_grants WHERE key_id = ? \
             ORDER BY target_kind, target_id, server_id, mode",
        )
        .bind(key_id)
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        rows.into_iter()
            .map(|(kind, target_id, server_id, pattern, mode)| {
                Ok(Grant {
                    target: GrantTarget::from_wire(&kind, &target_id)?,
                    server_id: Some(server_id).filter(|s| !s.is_empty()),
                    tool_pattern: pattern.filter(|p| !p.is_empty()),
                    mode: GrantMode::from_wire(&mode)?,
                })
            })
            .collect()
    }

    /// Hard-delete a key; its grants go with it via FK cascade. Prefer
    /// [`VirtualRepo::revoke_key`] — revocation preserves the audit trail.
    pub async fn delete_key(&self, id: &str) -> Result<(), FmcpError> {
        let res = sqlx::query("DELETE FROM virtual_keys WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
        if res.rows_affected() == 0 {
            return Err(FmcpError::NotFound("virtual key not found".into()));
        }
        Ok(())
    }

    pub async fn touch_last_used(&self, id: &str, now_rfc3339: &str) -> Result<(), FmcpError> {
        sqlx::query("UPDATE virtual_keys SET last_used_at = ? WHERE id = ?")
            .bind(now_rfc3339)
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        Ok(())
    }
}
