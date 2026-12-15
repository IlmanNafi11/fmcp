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
use fmcp_core::net::percent_decode_form;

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
    // Authenticate first: every unauthenticated failure (no/invalid cookie,
    // unknown server, no pending flow) collapses to the same generic 403 so
    // the route never reveals whether a server or a flow exists.
    let caller = resolve_admin_from_cookie(&state, &headers)
        .await
        .ok_or_else(forbidden)?;
    let query = raw_query.unwrap_or_default();
    let mut code = None;
    let mut flow_state = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = Some(percent_decode_form(v)),
                "state" => flow_state = Some(percent_decode_form(v)),
                _ => {}
            }
        }
    }
    // Empty-after-decode counts as missing: an empty code must never
    // consume the pending flow in a token exchange (/ship test gap).
    let code = code
        .filter(|c| !c.is_empty())
        .ok_or_else(|| validation("code", "required"))?;
    let flow_state = flow_state
        .filter(|c| !c.is_empty())
        .ok_or_else(|| validation("state", "required"))?;
    if repo(&state).get(&id).await?.is_none() {
        return Err(forbidden());
    }
    // Initiator enforcement is re-checked atomically inside
    // `complete_code_flow_by_state` (take-if-admin-and-state-matches), so a flow
    // replaced by another admin between this peek and completion can
    // never be completed under the caller's authority. The peek here
    // only preserves the generic-403 UX for the common wrong-admin case;
    // failures below collapse to the same 403.
    let pending = state
        .oauth_flow()
        .pending_for(&id)
        .await
        .ok_or_else(forbidden)?;
    match pending.admin_id.as_str() {
        initiator if !initiator.is_empty() && initiator == caller.id => {}
        _ => return Err(forbidden()),
    }
    state
        .oauth_flow()
        .complete_code_flow_by_state(&caller.id, &code, &flow_state)
        .await
        .map_err(|_| forbidden())?;
    // Back to the servers page; the UI refetches and sees the new status.
    Ok((
        StatusCode::FOUND,
        [("Location", "/workspace/servers?reauth=ok")],
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use fmcp_core::net::percent_decode_form as percent_decode;

    #[test]
    fn decodes_percent_escapes_and_plus() {
        assert_eq!(percent_decode("a%2Fb%3Dc%2Bd+e"), "a/b=c+d e");
        assert_eq!(percent_decode("%20spaced%20"), " spaced ");
        assert_eq!(percent_decode("plain"), "plain");
    }

    #[test]
    fn invalid_escapes_pass_through_literally() {
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("%2"), "%2");
    }
}
