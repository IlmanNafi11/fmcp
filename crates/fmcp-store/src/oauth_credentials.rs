//! Encrypted OAuth2 credential store (`oauth_credentials`).
//!
//! One row per upstream server; the entire payload is JSON sealed with
//! AES-256-GCM via [`Crypto`] — the DB only sees ciphertext. This module
//! is the only store-side encryption touchpoint.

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

impl OAuthCredentialRepo {
    pub fn new(pool: SqlitePool, crypto: Arc<Crypto>) -> Self {
        Self { pool, crypto }
    }

    /// Pool handle for tests/diagnostics; never exposes secrets.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// One-shot v1→v2 re-seal of every legacy credential row, run at boot
    /// before serving. Legacy `v1:` payloads (no AAD) are decrypted with
    /// the empty context and re-sealed under `oauth_cred:{server_id}`;
    /// already-v2 rows are untouched, so the pass is idempotent. Any
    /// decrypt failure propagates — boot must stop rather than serve
    /// unreadable credentials silently.
    pub async fn migrate_legacy_secrets(&self) -> Result<u64, FmcpError> {
        // One transaction for the whole pass (see `McpServersRepo`): boot
        // either serves fully resealed credentials or fails having written
        // nothing.
        crate::immediate_tx(self.pool(), async |tx| {
            let rows: Vec<(String, String)> = sqlx::query_as(
                "SELECT server_id, credentials_enc FROM oauth_credentials \
                 WHERE credentials_enc LIKE 'v1:%'",
            )
            .fetch_all(&mut **tx)
            .await
            .map_err(FmcpError::Database)?;
            let mut updates = Vec::with_capacity(rows.len());
            for (server_id, enc) in rows {
                let json = self.crypto.decrypt_ctx(&enc, "")?;
                updates.push((
                    server_id.clone(),
                    vec![Some(
                        self.crypto.encrypt_ctx(&json, &Self::context(&server_id))?,
                    )],
                ));
            }
            crate::reseal::reseal_and_update(
                tx,
                "UPDATE oauth_credentials SET credentials_enc = ? WHERE server_id = ?",
                &updates,
            )
            .await
        })
        .await
    }

    pub async fn load(&self, server_id: &str) -> Result<Option<StoredCredentials>, FmcpError> {
        let row: Option<String> =
            sqlx::query_scalar("SELECT credentials_enc FROM oauth_credentials WHERE server_id = ?")
                .bind(server_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
        let Some(enc) = row else { return Ok(None) };
        let json = self.crypto.decrypt_ctx(&enc, &Self::context(server_id))?;
        let creds: StoredCredentials = serde_json::from_str(&json)
            .map_err(|e| FmcpError::Storage(format!("corrupt oauth credentials: {e}")))?;
        Ok(Some(creds))
    }

    /// AAD context binding the whole sealed payload (access + refresh tokens
    /// together) to its server row.
    fn context(server_id: &str) -> String {
        format!("oauth_cred:{server_id}")
    }

    pub async fn save(&self, server_id: &str, creds: &StoredCredentials) -> Result<(), FmcpError> {
        let json = serde_json::to_string(creds)
            .map_err(|e| FmcpError::Storage(format!("serialize oauth credentials: {e}")))?;
        let enc = self.crypto.encrypt_ctx(&json, &Self::context(server_id))?;
        sqlx::query(
            "INSERT INTO oauth_credentials (server_id, credentials_enc, updated_at) \
             VALUES (?, ?, ?) \
             ON CONFLICT (server_id) DO UPDATE SET \
                 credentials_enc = excluded.credentials_enc, \
                 updated_at = excluded.updated_at",
        )
        .bind(server_id)
        .bind(enc)
        .bind(crate::now_rfc3339()?)
        .execute(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        Ok(())
    }

    pub async fn clear(&self, server_id: &str) -> Result<(), FmcpError> {
        sqlx::query("DELETE FROM oauth_credentials WHERE server_id = ?")
            .bind(server_id)
            .execute(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        Ok(())
    }
}

#[async_trait]
impl CredentialBackend for OAuthCredentialRepo {
    async fn load(&self, server_id: &str) -> Result<Option<StoredCredentials>, UpstreamError> {
        self.load(server_id)
            .await
            .map_err(|e| UpstreamError::Protocol(e.to_string()))
    }

    async fn save(&self, server_id: &str, creds: &StoredCredentials) -> Result<(), UpstreamError> {
        self.save(server_id, creds)
            .await
            .map_err(|e| UpstreamError::Protocol(e.to_string()))
    }

    async fn clear(&self, server_id: &str) -> Result<(), UpstreamError> {
        self.clear(server_id)
            .await
            .map_err(|e| UpstreamError::Protocol(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[tokio::test]
    async fn roundtrip_and_clear() {
        // FK: parent server row must exist (cascade target).
        let (_d, repo) = open_repo().await;
        sqlx::query(
            "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, env_enc, auth_mode, auth_config_enc, enabled, created_at, updated_at) \
             VALUES ('srv-1','s','N','streamable_http',NULL,NULL,'[]','', 'oauth2_code','',1,'t','t')",
        )
        .execute(repo.pool())
        .await
        .unwrap();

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
    async fn transplanted_credentials_across_servers_fails_to_decrypt() {
        // AAD binds the payload to its server_id: srv-2's ciphertext copied
        // into srv-1's row must fail, not decrypt under the wrong server.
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
