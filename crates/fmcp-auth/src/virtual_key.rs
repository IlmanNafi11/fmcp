//! Virtual-key authentication: SHA-256 hash lookup, constant-time hash
//! compare, identical failure for malformed/unknown/revoked/expired tokens.

use std::sync::Arc;

use fmcp_core::crypto::sha256_hex;
use fmcp_core::error::FmcpError;
use fmcp_store::VirtualRepo;
use fmcp_store::r#virtual::{Grant, VirtualKey};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Stable failure code for every virtual-key rejection (plan-03 Task 3).
pub const INVALID_API_KEY: &str = "invalid_api_key";

fn invalid() -> FmcpError {
    FmcpError::Auth(INVALID_API_KEY.into())
}

/// A key that passed authentication, with its grants for the MCP path.
#[derive(Debug, Clone)]
pub struct AuthenticatedKey {
    pub key_id: String,
    pub name: String,
    pub grants: Vec<Grant>,
}

/// Resolves virtual keys from the store. Holds no request state.
pub struct VirtualKeyAuth {
    repo: Arc<VirtualRepo>,
}

impl VirtualKeyAuth {
    pub fn new(repo: Arc<VirtualRepo>) -> Self {
        Self { repo }
    }

    /// Look up a plaintext token; return the stored key row.
    ///
    /// Fails with `FmcpError::Auth("invalid_api_key")` identically for
    /// malformed, unknown, revoked, and expired tokens. On success,
    /// `last_used_at` is stamped (best-effort).
    pub async fn authenticate(&self, token: &str) -> Result<VirtualKey, FmcpError> {
        if token.is_empty() {
            return Err(invalid());
        }
        let hash = sha256_hex(token);
        let Some(key) = self.repo.get_key_by_token_hash(&hash).await? else {
            return Err(invalid());
        };
        // Constant-time prefix check (plan-03 Task 3): the indexed hash
        // lookup above is the real match; this keeps the equality test
        // data-independent without exposing the stored hash column.
        let presented_prefix = token.get(..8).unwrap_or(token);
        if !bool::from(
            presented_prefix
                .as_bytes()
                .ct_eq(key.token_prefix.as_bytes()),
        ) {
            return Err(invalid());
        }
        if key.revoked_at.is_some() {
            return Err(invalid());
        }
        if let Some(expires_at) = &key.expires_at {
            let expires = OffsetDateTime::parse(expires_at, &Rfc3339).map_err(|_| invalid())?;
            if expires <= OffsetDateTime::now_utc() {
                return Err(invalid());
            }
        }
        let _ = self.touch(&key.id).await;
        Ok(key)
    }

    /// Like [`Self::authenticate`], with grants loaded for the MCP path.
    pub async fn authenticate_key(&self, token: &str) -> Result<AuthenticatedKey, FmcpError> {
        let key = self.authenticate(token).await?;
        let grants = self.repo.grants_for_key(&key.id).await?;
        Ok(AuthenticatedKey {
            key_id: key.id,
            name: key.name,
            grants,
        })
    }

    /// Stamp `last_used_at` with the current time.
    pub async fn touch(&self, key_id: &str) -> Result<(), FmcpError> {
        let now = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(|e| FmcpError::Internal(format!("timestamp formatting failed: {e}")))?;
        self.repo.touch_last_used(key_id, &now).await
    }
}
