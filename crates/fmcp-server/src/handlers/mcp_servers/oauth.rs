//! OAuth2 authorization-code handlers for upstream servers.
//!
//! `authorize` requires an authenticated admin and records that admin as
//! the flow initiator (passed to `OAuthFlow::begin_code_flow`).
//! `callback` is the IdP redirect target: it requires the same admin's
//! session cookie (SameSite=Lax carries it on the top-level GET redirect)
//! and rejects any other/no session with the generic 403 body, so the
//! response never reveals whether a flow exists or who started it.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use fmcp_core::error::FmcpError;

use super::repo;
use crate::api_error::ApiError;
use crate::middleware::{AuthedAdmin, resolve_admin_from_cookie};
use crate::state::AppState;

fn validation(field: &str, reason: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "validation_error",
        format!("validation error: {field}: {reason}"),
    )
}

fn forbidden() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "forbidden", "Forbidden.")
}

/// `POST /:id/oauth/authorize` → `{ authorize_url }`.
///
/// The authenticated admin is recorded as the flow initiator so the
/// callback can enforce that only they can complete it. Landed fmcp-mcp
/// signature: `begin_code_flow(rec, admin_id, server_id)`.
pub async fn oauth_authorize(
    State(state): State<AppState>,
    admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let rec = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    if rec.auth_config.oauth2.is_none() {
        return Err(validation("auth_mode", "server is not oauth2"));
    }
    let pending = state
        .oauth_flow()
        .begin_code_flow(&rec, &admin.id, &id)
        .await
        .map_err(FmcpError::from)?;
    Ok(Json(
        serde_json::json!({ "authorize_url": pending.authorize_url }),
    ))
}

/// `GET /:id/oauth/callback?code=&state=` → 302 to the UI.
///
/// Initiator enforcement: the pending flow's initiator (exposed by
/// fmcp-mcp as `PendingAuth.admin_id`, `""` outside a real begin) must
/// match the admin resolved from the session cookie. A missing/invalid
/// cookie, a different admin, or an empty initiator is a generic 403 —
/// never distinguishing "no flow" from "wrong admin".
pub async fn oauth_callback(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    axum::extract::RawQuery(raw_query): axum::extract::RawQuery,
) -> Result<Response, ApiError> {
    let query = raw_query.unwrap_or_default();
    let mut code = None;
    let mut flow_state = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = Some(v.to_owned()),
                "state" => flow_state = Some(v.to_owned()),
                _ => {}
            }
        }
    }
    let code = code.ok_or_else(|| validation("code", "required"))?;
    let flow_state = flow_state.ok_or_else(|| validation("state", "required"))?;
    let rec = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    let pending = state
        .oauth_flow()
        .pending_for(&id)
        .await
        .ok_or_else(|| validation("state", "no pending flow"))?;
    let caller = resolve_admin_from_cookie(&state, &headers).await;
    match (&caller, pending.admin_id.as_str()) {
        (Some(admin), initiator) if !initiator.is_empty() && initiator == admin.id => {}
        _ => return Err(forbidden()),
    }
    state
        .oauth_flow()
        .complete_code_flow(pending, &id, &code, &flow_state)
        .await
        .map_err(FmcpError::from)?;
    let _ = rec;
    // Back to the servers page; the UI refetches and sees the new status.
    Ok((
        StatusCode::FOUND,
        [("Location", "/workspace/servers?reauth=ok")],
    )
        .into_response())
}
