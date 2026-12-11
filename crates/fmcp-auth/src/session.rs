//! Session lifecycle on top of `Store`.
//!
//! The plaintext session id is returned to the caller exactly once and is
//! never persisted: the store row keeps only `sha256_hex(plaintext_id)`
//! (see `Session` in `fmcp-store`). Lookup and delete therefore hash the
//! presented id first.

use std::time::Duration;

use fmcp_core::crypto::sha256_hex;
use fmcp_core::error::FmcpError;
use fmcp_store::{AdminUser, Session, Store};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Create and persist a session for `admin_id`; returns the plaintext id.
/// Only its SHA-256 hash is stored.
pub async fn create(store: &Store, admin_id: &str, ttl: Duration) -> Result<String, FmcpError> {
    let id = uuid::Uuid::new_v4().to_string();
    let expires_at = OffsetDateTime::now_utc()
        .checked_add(
            time::Duration::try_from(ttl)
                .map_err(|_| FmcpError::Config("session ttl out of range".into()))?,
        )
        .ok_or_else(|| FmcpError::Config("session ttl out of range".into()))?
        .format(&Rfc3339)
        .map_err(|e| FmcpError::Internal(format!("timestamp formatting failed: {e}")))?;
    store
        .insert_session(&Session {
            id: sha256_hex(&id),
            admin_id: admin_id.to_owned(),
            expires_at,
        })
        .await?;
    Ok(id)
}

/// Resolve a plaintext session id to its live admin; expired sessions are
/// deleted first (by hash). The presented id is hashed for every store call.
pub async fn admin_for(store: &Store, session_id: &str) -> Result<AdminUser, FmcpError> {
    let invalid = || FmcpError::Auth("invalid_credentials".into());
    let hashed = sha256_hex(session_id);
    let session = store.get_session(&hashed).await?.ok_or_else(invalid)?;
    let expires_at = OffsetDateTime::parse(&session.expires_at, &Rfc3339)
        .map_err(|e| FmcpError::Storage(format!("corrupt session expiry: {e}")))?;
    if expires_at <= OffsetDateTime::now_utc() {
        store.delete_session(&hashed).await?;
        return Err(invalid());
    }
    store
        .get_admin_by_id(&session.admin_id)
        .await?
        .ok_or_else(invalid)
}

/// Delete the session named by a plaintext id (hashes before deleting).
/// Used by logout so every plaintext-presenting caller hashes consistently.
pub async fn delete(store: &Store, session_id: &str) -> Result<(), FmcpError> {
    store.delete_session(&sha256_hex(session_id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn setup() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
        store.insert_admin("a@b.c", "hash").await.unwrap();
        (dir, store)
    }

    #[tokio::test]
    async fn session_id_is_hashed_at_rest_and_plaintext_authenticates() {
        let (_dir, store) = setup().await;
        let admin = store.get_admin_by_email("a@b.c").await.unwrap().unwrap();
        let plaintext = create(&store, &admin.id, Duration::from_secs(3600))
            .await
            .unwrap();
        let hashed = sha256_hex(&plaintext);
        assert_ne!(hashed, plaintext);
        // DB row is keyed by hash, never by plaintext.
        assert!(store.get_session(&plaintext).await.unwrap().is_none());
        let row = store
            .get_session(&hashed)
            .await
            .unwrap()
            .expect("row by hash");
        assert_eq!(row.id, hashed);
        // Returned plaintext still authenticates.
        let resolved = admin_for(&store, &plaintext).await.unwrap();
        assert_eq!(resolved.id, admin.id);
        // Delete-by-plaintext removes the hashed row.
        delete(&store, &plaintext).await.unwrap();
        assert!(store.get_session(&hashed).await.unwrap().is_none());
    }
}
