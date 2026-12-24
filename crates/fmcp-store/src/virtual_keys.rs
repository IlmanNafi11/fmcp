//! Virtual-key repo implementation, split out of `super::virtual`.
//!
//! `VirtualRepo` stays the single public type (re-exported through
//! `fmcp_store::r#virtual`); this submodule only holds its virtual-key
//! method impl block so the VMCP half and the key half can evolve
//! independently without breaking external `fmcp_store::VirtualRepo`
//! imports.

use std::collections::HashMap;

use fmcp_core::crypto::{generate_virtual_key, sha256_hex};
use fmcp_core::error::FmcpError;
use sqlx::SqliteConnection;
use time::OffsetDateTime;

use crate::r#virtual::{
    Grant, GrantMode, GrantTarget, GrantsSummary, KEY_COLUMNS, KeyStatus, KeyWithSummary, NewKey,
    NewKeyWithGrants, UpdateKey, VirtualKey, VirtualRepo, map_db_error, now_rfc3339,
};

/// Insert one grant row for `key_id` on `conn` (the caller owns the tx).
async fn insert_grant(
    conn: &mut SqliteConnection,
    key_id: &str,
    grant: &Grant,
) -> Result<(), FmcpError> {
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
    .execute(&mut *conn)
    .await
    .map_err(map_db_error)?;
    Ok(())
}

/// Replace every grant row of `key_id` on `conn` with `grants`.
async fn replace_grants(
    conn: &mut SqliteConnection,
    key_id: &str,
    grants: &[Grant],
) -> Result<(), FmcpError> {
    sqlx::query("DELETE FROM virtual_key_grants WHERE key_id = ?")
        .bind(key_id)
        .execute(&mut *conn)
        .await
        .map_err(FmcpError::Database)?;
    for grant in grants {
        insert_grant(conn, key_id, grant).await?;
    }
    Ok(())
}

/// A fresh key row (id, display label, timestamps, lineage, token). The token
/// is returned exactly once; only its SHA-256 hash is persisted.
fn mint_key(
    name: String,
    expiry_preset: Option<String>,
    expires_at: Option<String>,
    created_by_email: Option<String>,
    rotation_count: i64,
    rotated_from_id: Option<String>,
    created_at: String,
) -> (VirtualKey, String) {
    let plaintext = generate_virtual_key();
    let id = uuid::Uuid::new_v4().to_string();
    let key = VirtualKey {
        display_id: format!("fmk_…{}", &id[..4.min(id.len())]),
        id,
        name,
        created_at,
        expires_at,
        revoked_at: None,
        last_used_at: None,
        expiry_preset,
        created_by_email,
        rotation_count,
        rotated_from_id,
    };
    (key, plaintext)
}

async fn insert_key_row(
    conn: &mut SqliteConnection,
    key: &VirtualKey,
    plaintext: &str,
) -> Result<(), FmcpError> {
    sqlx::query(
        "INSERT INTO virtual_keys \
         (id, name, token_hash, display_id, created_at, expires_at, expiry_preset, \
          created_by_email, rotation_count, rotated_from_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&key.id)
    .bind(&key.name)
    .bind(sha256_hex(plaintext))
    .bind(&key.display_id)
    .bind(&key.created_at)
    .bind(&key.expires_at)
    .bind(&key.expiry_preset)
    .bind(&key.created_by_email)
    .bind(key.rotation_count)
    .bind(&key.rotated_from_id)
    .execute(&mut *conn)
    .await
    .map_err(map_db_error)?;
    Ok(())
}

/// Distinct target ids in first-seen order and the scoped-row count for one
/// key's stored grant rows: `(target_kind, target_id, server_id, tool_pattern)`.
fn summarize(rows: &[(String, String, String, String)]) -> GrantsSummary {
    let mut summary = GrantsSummary::default();
    for (kind, target_id, server_id, pattern) in rows {
        let bucket = if kind == "server" {
            &mut summary.server_ids
        } else {
            &mut summary.vmcp_ids
        };
        if !bucket.contains(target_id) {
            bucket.push(target_id.clone());
        }
        // A server-target grant stores its own id as `server_id`; that is
        // the target itself, not a scope. Only a different scope or a tool
        // pattern counts as a scoped row.
        let scoped = !pattern.is_empty() || (!server_id.is_empty() && server_id != target_id);
        if scoped {
            summary.scoped_rows += 1;
        }
    }
    summary
}

async fn load_grants(conn: &mut SqliteConnection, key_id: &str) -> Result<Vec<Grant>, FmcpError> {
    let rows: Vec<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT target_kind, target_id, server_id, tool_pattern, mode \
         FROM virtual_key_grants WHERE key_id = ? \
         ORDER BY target_kind, target_id, server_id, mode",
    )
    .bind(key_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(FmcpError::Database)?;
    rows.into_iter()
        .map(|(kind, target_id, server_id, pattern, mode)| {
            Ok(Grant {
                target: GrantTarget::from_wire(&kind, &target_id)?,
                server_id: Some(server_id).filter(|s| !s.is_empty()),
                tool_pattern: Some(pattern).filter(|p| !p.is_empty()),
                mode: GrantMode::from_wire(&mode)?,
            })
        })
        .collect()
}

/// Same stored grant set, ignoring row order: duplicate rows collapsed.
fn same_grants(a: &[Grant], b: &[Grant]) -> bool {
    let mut left: Vec<_> = a.iter().collect();
    let mut right: Vec<_> = b.iter().collect();
    left.sort_by_key(|g| format!("{g:?}"));
    right.sort_by_key(|g| format!("{g:?}"));
    left == right
}

impl VirtualRepo {
    // --- Virtual keys ---

    /// Create a key and return it together with the plaintext token. The
    /// token is returned exactly once — only its SHA-256 hash is persisted;
    /// `display_id` is a non-secret label derived from the key UUID.
    ///
    /// Kept for test fixtures and callers that create ungranted keys in the
    /// store; the HTTP path goes through [`VirtualRepo::create_key_with_grants`].
    pub async fn create_key(&self, input: &NewKey) -> Result<(VirtualKey, String), FmcpError> {
        let (key, plaintext) = mint_key(
            input.name.clone(),
            None,
            input.expires_at.clone(),
            None,
            0,
            None,
            now_rfc3339()?,
        );
        let mut conn = self.pool.acquire().await.map_err(FmcpError::Database)?;
        insert_key_row(&mut conn, &key, &plaintext).await?;
        Ok((key, plaintext))
    }

    /// Create a key together with its expiry preset, owner and grants in one
    /// `BEGIN IMMEDIATE` transaction. An empty grant set is refused before
    /// anything is written, and any failure rolls back the key row too.
    pub async fn create_key_with_grants(
        &self,
        input: &NewKeyWithGrants,
    ) -> Result<(VirtualKey, String), FmcpError> {
        if input.grants.is_empty() {
            return Err(FmcpError::Conflict(
                "grants: at least one server or virtual mcp".into(),
            ));
        }
        let (key, plaintext) = mint_key(
            input.name.clone(),
            input.expiry_preset.clone(),
            input.expires_at.clone(),
            input.created_by_email.clone(),
            0,
            None,
            now_rfc3339()?,
        );
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(FmcpError::Database)?;
        insert_key_row(&mut tx, &key, &plaintext).await?;
        for grant in &input.grants {
            insert_grant(&mut tx, &key.id, grant).await?;
        }
        tx.commit().await.map_err(FmcpError::Database)?;
        Ok((key, plaintext))
    }

    /// Edit name, expiry preset and grants atomically. Absent fields keep the
    /// stored value; a present `grants` is a full replacement (non-empty).
    /// `expires_at` is recomputed only when the key is Active and the preset
    /// differs from the stored preset — re-sending the same preset keeps the
    /// stored absolute timestamp. A change that would land on a non-Active
    /// key returns `KeyNotActive`; an identical body is a
    /// no-op success.
    pub async fn update_key(&self, id: &str, input: &UpdateKey) -> Result<VirtualKey, FmcpError> {
        if let Some(grants) = &input.grants
            && grants.is_empty()
        {
            return Err(FmcpError::Conflict(
                "grants: at least one server or virtual mcp".into(),
            ));
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(FmcpError::Database)?;
        let stored = sqlx::query_as::<_, VirtualKey>(&format!("{KEY_COLUMNS} WHERE id = ?"))
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(FmcpError::Database)?
            .ok_or_else(|| FmcpError::NotFound("virtual key not found".into()))?;
        let stored_grants = load_grants(&mut tx, id).await?;
        let preset_changed = input
            .expiry_preset
            .as_deref()
            .is_some_and(|preset| stored.expiry_preset.as_deref() != Some(preset));
        let name_changed = input
            .name
            .as_deref()
            .is_some_and(|name| name != stored.name);
        let grants_changed = input
            .grants
            .as_deref()
            .is_some_and(|grants| !same_grants(grants, &stored_grants));
        let changes = name_changed || preset_changed || grants_changed;
        let active = stored.status_at(OffsetDateTime::now_utc()) == KeyStatus::Active;
        if changes && !active {
            return Err(FmcpError::KeyNotActive);
        }
        let name = input.name.clone().unwrap_or_else(|| stored.name.clone());
        let expiry_preset = input
            .expiry_preset
            .clone()
            .or_else(|| stored.expiry_preset.clone());
        let expires_at = if preset_changed {
            input.expires_at.clone()
        } else {
            stored.expires_at.clone()
        };
        sqlx::query(
            "UPDATE virtual_keys SET name = ?, expiry_preset = ?, expires_at = ? WHERE id = ?",
        )
        .bind(&name)
        .bind(&expiry_preset)
        .bind(&expires_at)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(map_db_error)?;
        if let Some(grants) = &input.grants {
            replace_grants(&mut tx, id, grants).await?;
        }
        let updated = sqlx::query_as::<_, VirtualKey>(&format!("{KEY_COLUMNS} WHERE id = ?"))
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(FmcpError::Database)?;
        tx.commit().await.map_err(FmcpError::Database)?;
        Ok(updated)
    }

    /// Rotate a key: in one `BEGIN IMMEDIATE` transaction, conditionally
    /// revoke the old key (one winner under concurrency), insert a fresh
    /// replacement with the same name, preset, absolute expiry and grants,
    /// and copy every grant row. A failed replacement insert rolls the revoke
    /// back, so the old key stays active. A missing key is `NotFound`; a
    /// revoked or expired key is `KeyNotActive`.
    pub async fn rotate_key(
        &self,
        id: &str,
        actor_email: Option<&str>,
    ) -> Result<(VirtualKey, String), FmcpError> {
        let now = OffsetDateTime::now_utc();
        let now_ts = now_rfc3339()?;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(FmcpError::Database)?;
        let old = sqlx::query_as::<_, VirtualKey>(&format!("{KEY_COLUMNS} WHERE id = ?"))
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(FmcpError::Database)?
            .ok_or_else(|| FmcpError::NotFound("virtual key not found".into()))?;
        if old.status_at(now) != KeyStatus::Active {
            return Err(FmcpError::KeyNotActive);
        }
        let revoked = sqlx::query(
            "UPDATE virtual_keys SET revoked_at = ? \
             WHERE id = ? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)",
        )
        .bind(&now_ts)
        .bind(id)
        .bind(&now_ts)
        .execute(&mut *tx)
        .await
        .map_err(FmcpError::Database)?;
        if revoked.rows_affected() == 0 {
            return Err(FmcpError::KeyNotActive);
        }
        let grants = load_grants(&mut tx, id).await?;
        let (replacement, plaintext) = mint_key(
            old.name.clone(),
            old.expiry_preset.clone(),
            old.expires_at.clone(),
            actor_email.map(str::to_owned),
            old.rotation_count + 1,
            Some(old.id.clone()),
            now_ts.clone(),
        );
        insert_key_row(&mut tx, &replacement, &plaintext).await?;
        for grant in &grants {
            insert_grant(&mut tx, &replacement.id, grant).await?;
        }
        tx.commit().await.map_err(FmcpError::Database)?;
        Ok((replacement, plaintext))
    }

    pub async fn list_keys(&self) -> Result<Vec<VirtualKey>, FmcpError> {
        sqlx::query_as(KEY_COLUMNS)
            .fetch_all(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    /// Keys plus their grant summaries from two queries (no per-key N+1).
    pub async fn list_keys_with_summary(&self) -> Result<Vec<KeyWithSummary>, FmcpError> {
        let keys = self.list_keys().await?;
        let rows: Vec<(String, String, String, String, String)> = sqlx::query_as(
            "SELECT key_id, target_kind, target_id, server_id, tool_pattern \
             FROM virtual_key_grants ORDER BY key_id, rowid",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        let mut by_key: HashMap<String, Vec<(String, String, String, String)>> = HashMap::new();
        for (key_id, kind, target_id, server_id, pattern) in rows {
            by_key
                .entry(key_id)
                .or_default()
                .push((kind, target_id, server_id, pattern));
        }
        Ok(keys
            .into_iter()
            .map(|key| {
                let summary = by_key
                    .get(&key.id)
                    .map(|rows| summarize(rows))
                    .unwrap_or_default();
                KeyWithSummary { key, summary }
            })
            .collect())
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
        replace_grants(&mut tx, key_id, grants).await?;
        tx.commit().await.map_err(FmcpError::Database)?;
        Ok(())
    }

    pub async fn grants_for_key(&self, key_id: &str) -> Result<Vec<Grant>, FmcpError> {
        let mut conn = self.pool.acquire().await.map_err(FmcpError::Database)?;
        load_grants(&mut conn, key_id).await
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
