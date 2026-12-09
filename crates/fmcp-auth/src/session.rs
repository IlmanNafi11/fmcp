//! Session lifecycle on top of `Store`.

use std::time::Duration;

use fmcp_core::error::FmcpError;
use fmcp_store::{AdminUser, Session, Store};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Create and persist a session id for `admin_id`.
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
            id: id.clone(),
            admin_id: admin_id.to_owned(),
            expires_at,
        })
        .await?;
    Ok(id)
}

/// Resolve a session id to its live admin; expired sessions are deleted first.
pub async fn admin_for(store: &Store, session_id: &str) -> Result<AdminUser, FmcpError> {
    let invalid = || FmcpError::Auth("invalid_credentials".into());
    let session = store.get_session(session_id).await?.ok_or_else(invalid)?;
    let expires_at = OffsetDateTime::parse(&session.expires_at, &Rfc3339)
        .map_err(|e| FmcpError::Storage(format!("corrupt session expiry: {e}")))?;
    if expires_at <= OffsetDateTime::now_utc() {
        store.delete_session(session_id).await?;
        return Err(invalid());
    }
    store
        .get_admin_by_id(&session.admin_id)
        .await?
        .ok_or_else(invalid)
}
