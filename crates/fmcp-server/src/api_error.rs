//! Wire-level API error: `{"error":{"code","message"}}` with category-stable codes.
//!
//! Every handler returns `Result<_, ApiError>`; `FmcpError` converts here. The
//! wire `message` is one generic sentence per category — internal context stays
//! in the `FmcpError` (logged server-side), never on the wire.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use fmcp_core::error::{ErrorCategory, FmcpError};
use serde::Serialize;

/// Wire body: `{"error":{"code","message"}}`.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ApiErrorBody {
    pub error: ApiErrorDetail,
}

/// The `error` object: stable `code` plus one generic sentence.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ApiErrorDetail {
    pub code: &'static str,
    pub message: String,
}

/// HTTP error response with a stable, category-derived error code.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub body: ApiErrorBody,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            body: ApiErrorBody {
                error: ApiErrorDetail {
                    code,
                    message: message.into(),
                },
            },
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {}: {}",
            self.status, self.body.error.code, self.body.error.message
        )
    }
}

impl std::error::Error for ApiError {}

/// Category → (status, code, generic wire message).
fn wire(category: ErrorCategory) -> (StatusCode, &'static str, &'static str) {
    match category {
        ErrorCategory::Config => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "config_error",
            "Configuration error.",
        ),
        ErrorCategory::Storage => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "storage_error",
            "Storage error.",
        ),
        ErrorCategory::Auth => (
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "Invalid credentials.",
        ),
        ErrorCategory::NotFound => (StatusCode::NOT_FOUND, "not_found", "Not found."),
        ErrorCategory::Conflict => (StatusCode::CONFLICT, "conflict", "Conflict."),
        ErrorCategory::Internal => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "Internal server error.",
        ),
    }
}

impl From<FmcpError> for ApiError {
    fn from(err: FmcpError) -> Self {
        let (status, code, message) = wire(err.category());
        // Internal context goes to tracing only; the wire gets the generic sentence.
        tracing::error!(error = %err, code, "api error");
        ApiError::new(status, code, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body)).into_response()
    }
}

/// Router fallback: unknown paths (e.g. `/api/tidak-ada`) get the stable
/// JSON `not_found` instead of axum's empty 404 — the SPA fallback must
/// never swallow API routes (plan 04 review focus 4).
pub async fn api_not_found_fallback() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "Not found.")
}

/// One `validation_error` body for every handler (DR3).
pub(crate) fn validation(field: &str, reason: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "validation_error",
        format!("validation error: {field}: {reason}"),
    )
}

/// One `403 forbidden` body for every handler (DR3).
pub(crate) fn forbidden() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "forbidden", "Forbidden.")
}

/// One `404 not_found` body for a missing named resource (DR3).
pub(crate) fn not_found(what: &str) -> ApiError {
    ApiError::from(FmcpError::NotFound(format!("{what} not found")))
}

/// One slug predicate for servers and virtual MCPs: syntax plus the
/// reserved-segment check (DR6). Both paths used to define their own,
/// and only the VMCP path rejected reserved slugs.
pub(crate) fn validate_slug(slug: &str) -> Result<(), ApiError> {
    if !fmcp_mcp::types::is_valid_slug(slug) {
        return Err(validation(
            "slug",
            "must be [a-z0-9-]{1,40}, no double hyphen",
        ));
    }
    if fmcp_store::is_reserved_slug(slug) {
        return Err(validation("slug", "reserved endpoint segment"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_message_is_generic() {
        let api: ApiError = FmcpError::Auth("email=unknown-user@x".into()).into();
        assert_eq!(api.body.error.code, "invalid_credentials");
        assert_eq!(api.body.error.message, "Invalid credentials.");
    }
}
