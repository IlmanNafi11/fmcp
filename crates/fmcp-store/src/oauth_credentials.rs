//! Encrypted OAuth2 credential store (`oauth_credentials`).
//!
//! One row per account (ADR-013/Q6); the payload is JSON sealed with
//! AES-256-GCM via [`Crypto`] under `oauth_cred:{account_id}`. During the
//! expand phase the legacy `server_id` column is still written for old
//! readers, and a key that names a server with no account row falls back to
//! the legacy server-keyed row (`account_id IS NULL`, context
//! `oauth_cred:{server_id}`) so pre-account data and boot recovery keep
//! working. Migration 0020 drops that fallback with the legacy column.

use std::sync::Arc;

use async_trait::async_trait;
use fmcp_core::crypto::Crypto;
use fmcp_core::error::FmcpError;
use fmcp_mcp::auth::CredentialBackend;
use fmcp_mcp::error::UpstreamError;
pub use fmcp_mcp::types::StoredCredentials;
use sqlx::SqlitePool;

#[derive(Clone)]
pub struct OAuthCredentialRepo {
    pool: SqlitePool,
    crypto: Arc<Crypto>,
}

struct ResolvedTarget {
    account_id: String,
    server_id: String,
    by_account_id: bool,
}

impl OAuthCredentialRepo {
    pub fn new(pool: SqlitePool, crypto: Arc<Crypto>) -> Self {
        Self { pool, crypto }
    }

    /// Pool handle for tests/diagnostics; never exposes secrets.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    fn context(account_id: &str) -> String {
        format!("oauth_cred:{account_id}")
    }

    fn legacy_context(server_id: &str) -> String {
        format!("oauth_cred:{server_id}")
    }

    /// Resolve a credential key to its account row: an exact account id
    /// first, then the server's primary account when the caller passed a
    /// server id. `None` means no account exists and the legacy
    /// server-keyed row applies.
    async fn resolve_target(&self, key: &str) -> Result<Option<ResolvedTarget>, FmcpError> {
        let exact: Option<(String, String)> =
            sqlx::query_as("SELECT id, server_id FROM mcp_server_accounts WHERE id = ?")
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
        if let Some((account_id, server_id)) = exact {
            return Ok(Some(ResolvedTarget {
                account_id,
                server_id,
                by_account_id: true,
            }));
        }
        let primary: Option<(String, String)> = sqlx::query_as(
            "SELECT id, server_id FROM mcp_server_accounts \
             WHERE server_id = ? AND is_primary = 1",
        )
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        Ok(primary.map(|(account_id, server_id)| ResolvedTarget {
            account_id,
            server_id,
            by_account_id: false,
        }))
    }

    fn decrypt_payload(&self, enc: &str, context: &str) -> Result<StoredCredentials, FmcpError> {
        let json = self.crypto.decrypt_ctx(enc, context)?;
        serde_json::from_str(&json)
            .map_err(|e| FmcpError::Storage(format!("corrupt oauth credentials: {e}")))
    }

    fn decrypt_with_fallback(
        &self,
        enc: &str,
        context: &str,
        legacy_server_id: &str,
    ) -> Result<String, FmcpError> {
        if let Ok(json) = self.crypto.decrypt_ctx(enc, context) {
            return Ok(json);
        }
        let legacy_context = Self::legacy_context(legacy_server_id);
        if let Ok(json) = self.crypto.decrypt_ctx(enc, &legacy_context) {
            return Ok(json);
        }
        self.crypto.decrypt_ctx(enc, "")
    }

    /// Boot re-seal for OAuth rows: moves legacy ciphertext (old
    /// `oauth_cred:{server_id}` context or pre-AAD `v1:`) and rows with a
    /// NULL account id to the server's primary account and the
    /// `oauth_cred:{account_id}` context, in one `BEGIN IMMEDIATE`
    /// transaction. Already-current rows are untouched, so the pass is
    /// idempotent. Any decrypt failure propagates — boot must stop rather
    /// than serve unreadable credentials silently.
    pub async fn migrate_legacy_secrets(&self) -> Result<u64, FmcpError> {
        crate::immediate_tx(self.pool(), async |tx| {
            let rows: Vec<(i64, Option<String>, String, String)> = sqlx::query_as(
                "SELECT rowid, account_id, server_id, credentials_enc \
                 FROM oauth_credentials ORDER BY rowid",
            )
            .fetch_all(&mut **tx)
            .await
            .map_err(FmcpError::Database)?;
            let mut updated = 0u64;
            for (rowid, account_id, server_id, enc) in rows {
                let was_null = account_id.is_none();
                let target_account: Option<String> = match account_id {
                    Some(id) => Some(id),
                    None => sqlx::query_scalar(
                        "SELECT id FROM mcp_server_accounts \
                         WHERE server_id = ? AND is_primary = 1",
                    )
                    .bind(&server_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(FmcpError::Database)?,
                };
                match target_account {
                    Some(account_id) => {
                        let new_context = Self::context(&account_id);
                        if self.decrypt_payload(&enc, &new_context).is_ok() {
                            if was_null {
                                sqlx::query(
                                    "UPDATE oauth_credentials SET account_id = ? WHERE rowid = ?",
                                )
                                .bind(&account_id)
                                .bind(rowid)
                                .execute(&mut **tx)
                                .await
                                .map_err(FmcpError::Database)?;
                                updated += 1;
                            }
                            continue;
                        }
                        let json = self.decrypt_with_fallback(&enc, &new_context, &server_id)?;
                        let resealed = self.crypto.encrypt_ctx(&json, &new_context)?;
                        sqlx::query(
                            "UPDATE oauth_credentials SET account_id = ?, credentials_enc = ? \
                             WHERE rowid = ?",
                        )
                        .bind(&account_id)
                        .bind(&resealed)
                        .bind(rowid)
                        .execute(&mut **tx)
                        .await
                        .map_err(FmcpError::Database)?;
                        updated += 1;
                    }
                    None => {
                        // No account row exists (legacy fixture): keep the
                        // server-keyed legacy row, upgrading v1 to the old
                        // server context only.
                        let legacy_context = Self::legacy_context(&server_id);
                        if self.decrypt_payload(&enc, &legacy_context).is_ok() {
                            continue;
                        }
                        let json = self.crypto.decrypt_ctx(&enc, "")?;
                        let resealed = self.crypto.encrypt_ctx(&json, &legacy_context)?;
                        sqlx::query(
                            "UPDATE oauth_credentials SET credentials_enc = ? WHERE rowid = ?",
                        )
                        .bind(&resealed)
                        .bind(rowid)
                        .execute(&mut **tx)
                        .await
                        .map_err(FmcpError::Database)?;
                        updated += 1;
                    }
                }
            }
            Ok(updated)
        })
        .await
    }

    pub async fn load(&self, key: &str) -> Result<Option<StoredCredentials>, FmcpError> {
        match self.resolve_target(key).await? {
            Some(target) => {
                let enc: Option<String> = sqlx::query_scalar(
                    "SELECT credentials_enc FROM oauth_credentials WHERE account_id = ?",
                )
                .bind(&target.account_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
                if let Some(enc) = enc {
                    return self
                        .decrypt_payload(&enc, &Self::context(&target.account_id))
                        .map(Some);
                }
                // Pre-boot legacy row for this server (account link null).
                let legacy: Option<String> = sqlx::query_scalar(
                    "SELECT credentials_enc FROM oauth_credentials \
                     WHERE server_id = ? AND account_id IS NULL",
                )
                .bind(&target.server_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
                match legacy {
                    Some(enc) => self
                        .decrypt_payload(&enc, &Self::legacy_context(&target.server_id))
                        .map(Some),
                    None => Ok(None),
                }
            }
            None => {
                let legacy: Option<String> = sqlx::query_scalar(
                    "SELECT credentials_enc FROM oauth_credentials \
                     WHERE server_id = ? AND account_id IS NULL",
                )
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
                match legacy {
                    Some(enc) => self
                        .decrypt_payload(&enc, &Self::legacy_context(key))
                        .map(Some),
                    None => Ok(None),
                }
            }
        }
    }

    pub async fn save(&self, key: &str, creds: &StoredCredentials) -> Result<(), FmcpError> {
        let json = serde_json::to_string(creds)
            .map_err(|e| FmcpError::Storage(format!("serialize oauth credentials: {e}")))?;
        let now = crate::now_rfc3339()?;
        match self.resolve_target(key).await? {
            Some(target) => {
                let enc = self
                    .crypto
                    .encrypt_ctx(&json, &Self::context(&target.account_id))?;
                let updated = sqlx::query(
                    "UPDATE oauth_credentials SET credentials_enc = ?, updated_at = ? \
                     WHERE account_id = ?",
                )
                .bind(&enc)
                .bind(&now)
                .bind(&target.account_id)
                .execute(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
                if updated.rows_affected() == 0 {
                    sqlx::query(
                        "INSERT INTO oauth_credentials \
                         (account_id, server_id, credentials_enc, updated_at) \
                         VALUES (?, ?, ?, ?)",
                    )
                    .bind(&target.account_id)
                    .bind(&target.server_id)
                    .bind(&enc)
                    .bind(&now)
                    .execute(&self.pool)
                    .await
                    .map_err(crate::map_db_error)?;
                }
            }
            None => {
                let enc = self.crypto.encrypt_ctx(&json, &Self::legacy_context(key))?;
                let updated = sqlx::query(
                    "UPDATE oauth_credentials SET credentials_enc = ?, updated_at = ? \
                     WHERE server_id = ? AND account_id IS NULL",
                )
                .bind(&enc)
                .bind(&now)
                .bind(key)
                .execute(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
                if updated.rows_affected() == 0 {
                    sqlx::query(
                        "INSERT INTO oauth_credentials \
                         (account_id, server_id, credentials_enc, updated_at) \
                         VALUES (NULL, ?, ?, ?)",
                    )
                    .bind(key)
                    .bind(&enc)
                    .bind(&now)
                    .execute(&self.pool)
                    .await
                    .map_err(crate::map_db_error)?;
                }
            }
        }
        Ok(())
    }

    pub async fn clear(&self, key: &str) -> Result<(), FmcpError> {
        match self.resolve_target(key).await? {
            Some(target) if target.by_account_id => {
                sqlx::query("DELETE FROM oauth_credentials WHERE account_id = ?")
                    .bind(&target.account_id)
                    .execute(&self.pool)
                    .await
                    .map_err(FmcpError::Database)?;
            }
            Some(target) => {
                // Server-id key resolved to the primary account: clear every
                // row of that server (server-level disconnect path).
                sqlx::query("DELETE FROM oauth_credentials WHERE server_id = ?")
                    .bind(&target.server_id)
                    .execute(&self.pool)
                    .await
                    .map_err(FmcpError::Database)?;
            }
            None => {
                sqlx::query(
                    "DELETE FROM oauth_credentials WHERE server_id = ? AND account_id IS NULL",
                )
                .bind(key)
                .execute(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
            }
        }
        Ok(())
    }
}

#[async_trait]
impl CredentialBackend for OAuthCredentialRepo {
    async fn load(&self, account_id: &str) -> Result<Option<StoredCredentials>, UpstreamError> {
        self.load(account_id)
            .await
            .map_err(|e| UpstreamError::Protocol(e.to_string()))
    }

    async fn save(&self, account_id: &str, creds: &StoredCredentials) -> Result<(), UpstreamError> {
        self.save(account_id, creds)
            .await
            .map_err(|e| UpstreamError::Protocol(e.to_string()))
    }

    async fn clear(&self, account_id: &str) -> Result<(), UpstreamError> {
        self.clear(account_id)
            .await
            .map_err(|e| UpstreamError::Protocol(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AccountsRepo, NewAccount};
    use fmcp_mcp::types::AuthConfig;
    use std::collections::BTreeMap;

    async fn open_repo() -> (tempfile::TempDir, OAuthCredentialRepo) {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open(&dir.path().join("test.db"))
            .await
            .unwrap();
        let repo = OAuthCredentialRepo::new(
            store.pool().clone(),
            Arc::new(Crypto::from_raw_key([3u8; 32])),
        );
        (dir, repo)
    }

    fn sample() -> StoredCredentials {
        StoredCredentials {
            client_id: "fmcp-client".into(),
            client_secret: Some("cs-secret".into()),
            access_token: "tok-secret-123".into(),
            refresh_token: Some("refresh-secret".into()),
            expires_at: "2999-01-01T00:00:00Z".into(),
            scope: Some("read".into()),
            token_type: Some("Bearer".into()),
        }
    }

    fn crypto() -> Arc<Crypto> {
        Arc::new(Crypto::from_raw_key([3u8; 32]))
    }

    async fn insert_parent(repo: &OAuthCredentialRepo, id: &str) {
        // Slug is UNIQUE: derive it from the id so tests seeding two
        // parents (transplant test) do not collide.
        sqlx::query(
            "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, env_enc, auth_mode, auth_config_enc, enabled, created_at, updated_at) \
             VALUES (?,?,'N','streamable_http',NULL,NULL,'[]','','oauth2_code','',1,'t','t')",
        )
        .bind(id)
        .bind(format!("slug-{id}"))
        .execute(repo.pool())
        .await
        .unwrap();
    }

    async fn seed_accounts(repo: &OAuthCredentialRepo, server_id: &str) -> (String, String) {
        insert_parent(repo, server_id).await;
        let accounts = AccountsRepo::new(repo.pool().clone(), crypto());
        let primary = accounts
            .insert_primary(&NewAccount {
                server_id: server_id.into(),
                name: "Primary".into(),
                email: None,
                enabled: true,
                auth_config: AuthConfig::default(),
                env: BTreeMap::new(),
            })
            .await
            .unwrap();
        let second = accounts
            .insert(&NewAccount {
                server_id: server_id.into(),
                name: "Second".into(),
                email: None,
                enabled: true,
                auth_config: AuthConfig::default(),
                env: BTreeMap::new(),
            })
            .await
            .unwrap();
        (primary.id, second.id)
    }

    #[tokio::test]
    async fn roundtrip_and_clear() {
        // FK: parent server row must exist (cascade target).
        let (_d, repo) = open_repo().await;
        insert_parent(&repo, "srv-1").await;

        assert!(repo.load("srv-1").await.unwrap().is_none());
        let creds = sample();
        repo.save("srv-1", &creds).await.unwrap();
        assert_eq!(repo.load("srv-1").await.unwrap().as_ref(), Some(&creds));

        // Upsert replaces.
        let mut newer = creds.clone();
        newer.access_token = "tok-2".into();
        repo.save("srv-1", &newer).await.unwrap();
        assert_eq!(
            repo.load("srv-1").await.unwrap().unwrap().access_token,
            "tok-2"
        );

        // Ciphertext hides plaintext.
        let enc: String = sqlx::query_scalar(
            "SELECT credentials_enc FROM oauth_credentials WHERE server_id='srv-1'",
        )
        .fetch_one(repo.pool())
        .await
        .unwrap();
        assert!(!enc.contains("tok-2"));
        assert!(!enc.contains("refresh-secret"));
        assert!(
            enc.starts_with("v2:"),
            "expected AAD-bound v2 token, got {enc}"
        );

        repo.clear("srv-1").await.unwrap();
        assert!(repo.load("srv-1").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn expiry_compared_as_rfc3339() {
        let mut creds = sample();
        creds.expires_at = "2026-01-01T00:00:00Z".into();
        assert!(creds.is_expired("2026-01-01T00:00:00Z"));
        assert!(!creds.is_expired("2025-12-31T23:59:59Z"));
    }

    #[tokio::test]
    async fn legacy_v1_credentials_are_resealed_to_v2_by_migration() {
        // Pre-AAD rows hold v1 payloads (no AAD). Contextual load must reject
        // them before migration and return the exact creds after re-seal.
        let (_d, repo) = open_repo().await;
        insert_parent(&repo, "srv-1").await;
        let creds = sample();
        let crypto = Crypto::from_raw_key([3u8; 32]);
        let legacy = crypto
            .encrypt(&serde_json::to_string(&creds).unwrap())
            .unwrap();
        assert!(
            legacy.starts_with("v1:"),
            "expected legacy token, got {legacy}"
        );
        sqlx::query(
            "INSERT INTO oauth_credentials (server_id, credentials_enc, updated_at) \
             VALUES ('srv-1', ?, 't')",
        )
        .bind(&legacy)
        .execute(repo.pool())
        .await
        .unwrap();

        assert!(repo.load("srv-1").await.is_err());

        assert_eq!(repo.migrate_legacy_secrets().await.unwrap(), 1);
        assert_eq!(repo.load("srv-1").await.unwrap().as_ref(), Some(&creds));

        assert_eq!(repo.migrate_legacy_secrets().await.unwrap(), 0);
        assert_eq!(repo.load("srv-1").await.unwrap().as_ref(), Some(&creds));
    }

    #[tokio::test]
    async fn two_accounts_on_one_server_store_separate_tokens() {
        let (_d, repo) = open_repo().await;
        let (primary_id, second_id) = seed_accounts(&repo, "srv-2").await;
        let first = sample();
        let second = StoredCredentials {
            access_token: "tok-second".into(),
            refresh_token: Some("refresh-second".into()),
            ..sample()
        };
        repo.save(&primary_id, &first).await.unwrap();
        repo.save(&second_id, &second).await.unwrap();
        assert_eq!(
            repo.load(&primary_id).await.unwrap().unwrap().access_token,
            "tok-secret-123"
        );
        assert_eq!(
            repo.load(&second_id).await.unwrap().unwrap().access_token,
            "tok-second"
        );
        let rows: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM oauth_credentials WHERE server_id = 'srv-2'")
                .fetch_one(repo.pool())
                .await
                .unwrap();
        assert_eq!(rows, 2, "one row per account");
        repo.clear(&second_id).await.unwrap();
        assert!(repo.load(&second_id).await.unwrap().is_none());
        assert!(repo.load(&primary_id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn pre_u9_row_is_resealed_to_primary_account_context() {
        let (_d, repo) = open_repo().await;
        let (primary_id, second_id) = seed_accounts(&repo, "srv-3").await;
        let creds = sample();
        let old = crypto()
            .encrypt_ctx(&serde_json::to_string(&creds).unwrap(), "oauth_cred:srv-3")
            .unwrap();
        sqlx::query(
            "INSERT INTO oauth_credentials (account_id, server_id, credentials_enc, updated_at) \
             VALUES (?, 'srv-3', ?, 't')",
        )
        .bind(&primary_id)
        .bind(&old)
        .execute(repo.pool())
        .await
        .unwrap();

        assert_eq!(repo.migrate_legacy_secrets().await.unwrap(), 1);
        assert_eq!(
            repo.load(&primary_id).await.unwrap().unwrap().access_token,
            "tok-secret-123"
        );
        assert!(repo.load(&second_id).await.unwrap().is_none());
        let enc: String = sqlx::query_scalar(
            "SELECT credentials_enc FROM oauth_credentials WHERE account_id = ?",
        )
        .bind(&primary_id)
        .fetch_one(repo.pool())
        .await
        .unwrap();
        assert_ne!(enc, old, "ciphertext must be re-sealed under the account");
        assert!(enc.starts_with("v2:"));
        assert_eq!(repo.migrate_legacy_secrets().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn null_account_link_row_is_linked_to_primary_account() {
        let (_d, repo) = open_repo().await;
        let (primary_id, _second_id) = seed_accounts(&repo, "srv-4").await;
        let creds = sample();
        let old = crypto()
            .encrypt_ctx(&serde_json::to_string(&creds).unwrap(), "oauth_cred:srv-4")
            .unwrap();
        sqlx::query(
            "INSERT INTO oauth_credentials (account_id, server_id, credentials_enc, updated_at) \
             VALUES (NULL, 'srv-4', ?, 't')",
        )
        .bind(&old)
        .execute(repo.pool())
        .await
        .unwrap();

        assert_eq!(repo.migrate_legacy_secrets().await.unwrap(), 1);
        assert_eq!(
            repo.load(&primary_id).await.unwrap().unwrap().access_token,
            "tok-secret-123"
        );
        let linked: Option<String> = sqlx::query_scalar(
            "SELECT account_id FROM oauth_credentials WHERE server_id = 'srv-4'",
        )
        .fetch_one(repo.pool())
        .await
        .unwrap();
        assert_eq!(linked.as_deref(), Some(primary_id.as_str()));
    }

    #[tokio::test]
    async fn transplanted_credentials_across_servers_fails_to_decrypt() {
        // AAD binds the payload to its account: srv-2's ciphertext copied
        // into srv-1's row must fail, not decrypt under the wrong account.
        let (_d, repo) = open_repo().await;
        insert_parent(&repo, "srv-1").await;
        insert_parent(&repo, "srv-2").await;
        repo.save("srv-2", &sample()).await.unwrap();
        let enc2: String = sqlx::query_scalar(
            "SELECT credentials_enc FROM oauth_credentials WHERE server_id = 'srv-2'",
        )
        .fetch_one(repo.pool())
        .await
        .unwrap();
        repo.save(
            "srv-1",
            &StoredCredentials {
                access_token: "other".into(),
                ..sample()
            },
        )
        .await
        .unwrap();
        sqlx::query("UPDATE oauth_credentials SET credentials_enc = ? WHERE server_id = 'srv-1'")
            .bind(&enc2)
            .execute(repo.pool())
            .await
            .unwrap();
        assert!(repo.load("srv-1").await.is_err());
    }
}
