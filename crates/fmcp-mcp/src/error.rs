//! Upstream error taxonomy. Raw detail is for server logs (`detail` field /
//! tracing) only — it must never reach MCP clients or HTTP responses.

use fmcp_core::error::FmcpError;

/// Failure talking to an upstream MCP server.
#[derive(Debug, thiserror::Error)]
pub enum UpstreamError {
    #[error("upstream unavailable")]
    Unavailable(String),
    #[error("upstream authentication required")]
    AuthRequired(String),
    #[error("upstream protocol error")]
    Protocol(String),
    #[error("upstream configuration error")]
    Config(String),
}

impl UpstreamError {
    /// Stable wire code for clients (plan 02 T6 / plan 03 T18).
    pub fn client_code(&self) -> &'static str {
        match self {
            UpstreamError::Unavailable(_) => "upstream_unavailable",
            UpstreamError::AuthRequired(_) => "upstream_auth_required",
            UpstreamError::Protocol(_) => "upstream_protocol_error",
            UpstreamError::Config(_) => "upstream_config_error",
        }
    }

    /// Raw detail, server-log only.
    pub fn detail(&self) -> &str {
        match self {
            UpstreamError::Unavailable(d)
            | UpstreamError::AuthRequired(d)
            | UpstreamError::Protocol(d)
            | UpstreamError::Config(d) => d,
        }
    }
}

/// Mapping to [`FmcpError`] drops raw detail from the display string: the
/// `FmcpError` carries only the stable `client_code`, so `to_string()` can
/// never leak upstream internals. Detail is logged via `tracing` here.
impl From<UpstreamError> for FmcpError {
    fn from(err: UpstreamError) -> Self {
        let (code, detail) = (err.client_code(), err.detail().to_owned());
        tracing::error!(%code, detail = %detail, "upstream error");
        match err {
            UpstreamError::Unavailable(_) | UpstreamError::Protocol(_) => {
                FmcpError::Internal(code.to_owned())
            }
            UpstreamError::AuthRequired(_) => FmcpError::Auth(code.to_owned()),
            UpstreamError::Config(_) => FmcpError::Config(code.to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_code_mapping() {
        assert_eq!(
            UpstreamError::Unavailable("x".into()).client_code(),
            "upstream_unavailable"
        );
        assert_eq!(
            UpstreamError::AuthRequired("x".into()).client_code(),
            "upstream_auth_required"
        );
        assert_eq!(
            UpstreamError::Protocol("x".into()).client_code(),
            "upstream_protocol_error"
        );
        assert_eq!(
            UpstreamError::Config("x".into()).client_code(),
            "upstream_config_error"
        );
    }

    #[test]
    fn protocol_error_display_omits_secret_detail() {
        let err: FmcpError = UpstreamError::Protocol("secret detail".into()).into();
        assert!(!err.to_string().contains("secret detail"), "leaked: {err}");
        assert!(matches!(err, FmcpError::Internal(_)));
    }

    #[test]
    fn every_variant_display_omits_raw_detail() {
        for (err, code) in [
            (
                UpstreamError::Unavailable("secret detail".into()),
                "upstream_unavailable",
            ),
            (
                UpstreamError::AuthRequired("secret detail".into()),
                "upstream_auth_required",
            ),
            (
                UpstreamError::Protocol("secret detail".into()),
                "upstream_protocol_error",
            ),
            (
                UpstreamError::Config("secret detail".into()),
                "upstream_config_error",
            ),
        ] {
            assert_eq!(err.client_code(), code);
            let mapped: FmcpError = err.into();
            assert!(
                !mapped.to_string().contains("secret detail"),
                "leaked: {mapped}"
            );
            assert!(mapped.to_string().contains(code), "code missing: {mapped}");
        }
    }

    #[test]
    fn auth_and_config_map_to_their_categories() {
        use fmcp_core::error::ErrorCategory;
        let auth: FmcpError = UpstreamError::AuthRequired("401 from upstream".into()).into();
        assert_eq!(auth.category(), ErrorCategory::Auth);
        let cfg: FmcpError = UpstreamError::Config("bad url".into()).into();
        assert_eq!(cfg.category(), ErrorCategory::Config);
    }
}
