//! Error taxonomy: category mapping, panic-free messages, and wire mapping.

use axum::http::StatusCode;
use fmcp_core::error::{ErrorCategory, FmcpError};
use fmcp_server::api_error::ApiError;

fn category_of(err: &FmcpError) -> ErrorCategory {
    err.category()
}

#[test]
fn categories_map_to_expected_variants() {
    assert!(matches!(
        category_of(&FmcpError::Config("x".into())),
        ErrorCategory::Config
    ));
    assert!(matches!(
        category_of(&FmcpError::Storage("x".into())),
        ErrorCategory::Storage
    ));
    assert!(matches!(
        category_of(&FmcpError::Auth("x".into())),
        ErrorCategory::Auth
    ));
    assert!(matches!(
        category_of(&FmcpError::NotFound("x".into())),
        ErrorCategory::NotFound
    ));
    assert!(matches!(
        category_of(&FmcpError::Conflict("x".into())),
        ErrorCategory::Conflict
    ));
    assert!(matches!(
        category_of(&FmcpError::Internal("x".into())),
        ErrorCategory::Internal
    ));
}

#[test]
fn database_error_maps_to_storage_category() {
    let err = FmcpError::from(sqlx::Error::RowNotFound);
    assert!(matches!(category_of(&err), ErrorCategory::Storage));
}

#[test]
fn display_carries_context_without_panicking() {
    let err = FmcpError::NotFound("admin a@b.c".into());
    let msg = err.to_string();
    assert!(msg.contains("admin a@b.c"));
}

#[test]
fn auth_error_maps_to_401_invalid_credentials() {
    let api: ApiError = FmcpError::Auth("bad login".into()).into();
    assert_eq!(api.status, StatusCode::UNAUTHORIZED);
    assert_eq!(api.body.error.code, "invalid_credentials");
    assert!(!api.body.error.message.is_empty());
}

#[test]
fn storage_error_maps_to_500_storage_error() {
    let api: ApiError = FmcpError::Storage("db sad".into()).into();
    assert_eq!(api.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(api.body.error.code, "storage_error");
}

#[test]
fn not_found_and_conflict_map_to_404_and_409() {
    let nf: ApiError = FmcpError::NotFound("missing".into()).into();
    assert_eq!(nf.status, StatusCode::NOT_FOUND);
    assert_eq!(nf.body.error.code, "not_found");

    let cf: ApiError = FmcpError::Conflict("dup".into()).into();
    assert_eq!(cf.status, StatusCode::CONFLICT);
    assert_eq!(cf.body.error.code, "conflict");
}

#[test]
fn config_and_internal_map_to_500() {
    let cfg: ApiError = FmcpError::Config("bad".into()).into();
    assert_eq!(cfg.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(cfg.body.error.code, "config_error");

    let internal: ApiError = FmcpError::Internal("boom".into()).into();
    assert_eq!(internal.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(internal.body.error.code, "internal_error");
}

#[test]
fn wire_message_is_generic_not_internal_detail() {
    let api: ApiError = FmcpError::Auth("dsn=postgres://secret detail".into()).into();
    assert!(
        !api.body.error.message.contains("secret"),
        "wire message must not carry internal detail"
    );
}

#[test]
fn api_error_is_valid_into_response() {
    use axum::response::IntoResponse;
    let api: ApiError = FmcpError::NotFound("gone".into()).into();
    let resp = api.into_response();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}
