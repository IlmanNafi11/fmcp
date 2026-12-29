//! One typed error enum for the whole workspace.
//!
//! Internal code returns `FmcpError`; the HTTP layer maps it to `ApiError`
//! (see `fmcp-server::api_error`). Variants carry context for `tracing` logs —
//! never forward that context to MCP clients or key holders.

/// Coarse error class; drives HTTP status and wire error code mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCategory {
    Config,
    Storage,
    Auth,
    NotFound,
    Conflict,
    Internal,
}

#[derive(Debug, thiserror::Error)]
pub enum FmcpError {
    /// Configuration problem (bad `fmcp.toml`, invalid `FMCP_*` env, bad secret key format).
    #[error("configuration error: {0}")]
    Config(String),
    /// Database or storage failure. Wraps `sqlx::Error` so no stringly-typed detour.
    #[error("storage error: {0}")]
    Database(#[from] sqlx::Error),
    /// Crypto failure (encrypt/decrypt/secret key handling).
    #[error("crypto error: {0}")]
    Crypto(String),
    /// Generic storage-level failure not representable as `sqlx::Error`.
    #[error("storage error: {0}")]
    Storage(String),
    /// Authentication/authorization failure; message is the wire-stable code context.
    #[error("authentication error: {0}")]
    Auth(String),
    /// Requested entity does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// Entity already exists or state transition conflicts.
    #[error("conflict: {0}")]
    Conflict(String),
    /// The virtual key is revoked or expired: its expiry and grants cannot
    /// be edited and it cannot be rotated.
    #[error("key not active")]
    KeyNotActive,
    /// Anything else unexpected.
    #[error("internal error: {0}")]
    Internal(String),
}

impl FmcpError {
    /// Class of this error; `Database` maps to `Storage`.
    pub fn category(&self) -> ErrorCategory {
        match self {
            FmcpError::Config(_) => ErrorCategory::Config,
            FmcpError::Database(_) | FmcpError::Crypto(_) | FmcpError::Storage(_) => {
                ErrorCategory::Storage
            }
            FmcpError::Auth(_) => ErrorCategory::Auth,
            FmcpError::NotFound(_) => ErrorCategory::NotFound,
            FmcpError::Conflict(_) | FmcpError::KeyNotActive => ErrorCategory::Conflict,
            FmcpError::Internal(_) => ErrorCategory::Internal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_maps_to_storage() {
        let err: FmcpError = sqlx::Error::RowNotFound.into();
        assert!(matches!(err.category(), ErrorCategory::Storage));
    }

    #[test]
    fn crypto_maps_to_storage() {
        assert!(matches!(
            FmcpError::Crypto("bad nonce".into()).category(),
            ErrorCategory::Storage
        ));
    }

    #[test]
    fn messages_are_lowercased_prefixed() {
        assert_eq!(
            FmcpError::NotFound("admin x".into()).to_string(),
            "not found: admin x"
        );
    }
}
