//! Admin REST handlers: login, logout, me.
//!
//! Handlers return `Result<_, ApiError>`; `FmcpError` converts inside `ApiError`.
//! The login throttler lives in `AppState` and is keyed by `(client ip, email)`,
//! so different admins sharing one IP never lock each other out.

use axum::Json;
use axum::extract::State;
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use fmcp_auth::ThrottleKey;
use fmcp_core::error::FmcpError;

use crate::api_error::ApiError;
use crate::middleware::{AuthedAdmin, ClientIp, invalid_credentials};
use crate::state::{AppState, SESSION_COOKIE};

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MeResponse {
    pub email: String,
}

/// `Set-Cookie` for `fmcp_session=<id>`: HttpOnly, SameSite=Lax, path-scoped.
///
/// Built by hand (spec: no cookie crate); `Max-Age` uses the state's TTL so the
/// cookie never outlives the stored session row.
fn session_cookie_headers(state: &AppState, session_id: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        SET_COOKIE,
        format!(
            "{SESSION_COOKIE}={session_id}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}",
            state.session_ttl.as_secs()
        )
        .parse()
        .expect("static cookie header value"),
    );
    headers
}

/// Cleared cookie with `Max-Age=0` so browsers drop it immediately.
fn clear_session_cookie_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        SET_COOKIE,
        format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0")
            .parse()
            .expect("static cookie header value"),
    );
    headers
}

fn too_many_attempts() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_attempts",
        "Too many login attempts; retry in a few minutes.",
    )
}

pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(payload): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    let key = ThrottleKey {
        ip,
        email: payload.email.to_lowercase(),
    };
    if let Err(err) = state.throttle.check(&key) {
        if matches!(err, FmcpError::Auth(_)) {
            return Err(too_many_attempts());
        }
        return Err(err.into());
    }
    let session_id = match state.auth.login(&payload.email, &payload.password).await {
        Ok(id) => id,
        Err(FmcpError::Auth(_)) => {
            state.throttle.record_failure(&key);
            return Err(invalid_credentials());
        }
        Err(other) => return Err(other.into()),
    };
    state.throttle.clear(&key);
    Ok((
        session_cookie_headers(&state, &session_id),
        Json(MeResponse {
            email: payload.email.to_lowercase(),
        }),
    )
        .into_response())
}

pub async fn logout(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let session_id = crate::middleware::session_cookie(&headers).ok_or_else(invalid_credentials)?;
    state.auth.logout(&session_id).await?;
    // Cleared cookie client-side; the row is already gone server-side.
    Ok((clear_session_cookie_headers(), StatusCode::NO_CONTENT).into_response())
}

pub async fn me(admin: AuthedAdmin) -> Json<MeResponse> {
    Json(MeResponse { email: admin.email })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    #[tokio::test]
    async fn cookie_header_carries_ttl_and_flags() {
        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(fmcp_core::crypto::Crypto::resolve(None, dir.path()).unwrap());
        let state = crate::state::AppStateBuilder::new()
            .store(
                fmcp_store::Store::open(&dir.path().join("fmcp.sqlite"))
                    .await
                    .unwrap(),
            )
            .crypto(crypto)
            .config(Arc::new(
                fmcp_core::config::Config::from_parts(None, &[]).unwrap(),
            ))
            .session_ttl(Duration::from_secs(60))
            .build()
            .unwrap();
        let headers = session_cookie_headers(&state, "sid-123");
        let value = headers.get(SET_COOKIE).unwrap().to_str().unwrap();
        assert_eq!(
            value,
            "fmcp_session=sid-123; HttpOnly; SameSite=Lax; Path=/; Max-Age=60"
        );
    }
}
