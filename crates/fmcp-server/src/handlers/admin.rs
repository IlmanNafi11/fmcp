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
    /// Deployment origin for connect guides (D6), e.g.
    /// `https://hello-world.example.com`. `None` when unset/blank;
    /// the UI then falls back to `window.location.origin`.
    pub public_base_url: Option<String>,
}

/// Normalized deployment origin (D6): trailing slashes trimmed, and a
/// blank value reads as unset so the guide never builds `"/mcp"` URLs.
fn normalized_public_base_url(state: &AppState) -> Option<String> {
    state
        .cfg
        .public_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty())
}

/// `Set-Cookie` for `fmcp_session=<id>`: HttpOnly, SameSite=Lax, path-scoped.
///
/// Built by hand (spec: no cookie crate); `Max-Age` uses the state's TTL so the
/// cookie never outlives the stored session row. `Secure` is added iff
/// `cfg.cookie_secure` (SEC-05: secure by default; only a plain-http
/// loopback `public_base_url` defaults to insecure).
/// `Cache-Control: no-store` for responses carrying credentials
/// (login session, one-time virtual-key token): shared proxies and
/// log layers must never retain them.
pub(crate) fn no_store_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        "no-store".parse().expect("static cache-control value"),
    );
    headers
}

pub(crate) fn session_cookie_headers(state: &AppState, session_id: &str) -> HeaderMap {
    let secure = if state.cfg.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        SET_COOKIE,
        format!(
            "{SESSION_COOKIE}={session_id}; HttpOnly{secure}; SameSite=Lax; Path=/; Max-Age={}",
            state.session_ttl.as_secs()
        )
        .parse()
        .expect("static cookie header value"),
    );
    headers
}

/// Cleared cookie with `Max-Age=0` so browsers drop it immediately.
/// Carries the same conditional `Secure` as the login cookie so the
/// browser matches and clears it.
pub(crate) fn clear_session_cookie_headers(state: &AppState) -> HeaderMap {
    let secure = if state.cfg.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        SET_COOKIE,
        format!("{SESSION_COOKIE}=; HttpOnly{secure}; SameSite=Lax; Path=/; Max-Age=0")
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
    // Per-email exponential backoff (distributed failures across IPs):
    // slows password guessing without ever hard-locking the account —
    // a hard per-email lockout would let an IP-rotating attacker deny
    // the legitimate admin access to their own account.
    let backoff = state.throttle.backoff(&key);
    if !backoff.is_zero() {
        tokio::time::sleep(backoff).await;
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
    let mut headers = session_cookie_headers(&state, &session_id);
    headers.extend(no_store_headers());
    Ok((
        headers,
        Json(MeResponse {
            email: payload.email.to_lowercase(),
            public_base_url: normalized_public_base_url(&state),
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
    Ok((clear_session_cookie_headers(&state), StatusCode::NO_CONTENT).into_response())
}

pub async fn me(State(state): State<AppState>, admin: AuthedAdmin) -> Json<MeResponse> {
    Json(MeResponse {
        email: admin.email,
        public_base_url: normalized_public_base_url(&state),
    })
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
            "fmcp_session=sid-123; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=60"
        );
    }

    #[tokio::test]
    async fn secure_config_adds_secure_attribute() {
        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(fmcp_core::crypto::Crypto::resolve(None, dir.path()).unwrap());
        // https public_base_url defaults cookie_secure=true (core config).
        let cfg = fmcp_core::config::Config::from_parts(
            None,
            &[("FMCP_PUBLIC_BASE_URL", "https://mcp.example.com")],
        )
        .unwrap();
        assert!(cfg.cookie_secure);
        let state = crate::state::AppStateBuilder::new()
            .store(
                fmcp_store::Store::open(&dir.path().join("fmcp.sqlite"))
                    .await
                    .unwrap(),
            )
            .crypto(crypto)
            .config(Arc::new(cfg))
            .session_ttl(Duration::from_secs(60))
            .build()
            .unwrap();
        let value = session_cookie_headers(&state, "sid-123")
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(
            value.contains("; Secure"),
            "secure config must add Secure attribute: {value}"
        );
        let clear = clear_session_cookie_headers(&state)
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(
            clear.contains("; Secure") && clear.contains("Max-Age=0"),
            "clear cookie must carry Secure too: {clear}"
        );
    }
}
