//! Session-cookie auth and the client-ip extractor.
//!
//! Any handler that takes `AuthedAdmin` is behind session auth; extraction
//! failures become a 401 with the same wire body for every cause (missing,
//! unknown, or expired session), so responses never reveal which one it was.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::StatusCode;
use axum::http::header;
use axum::http::request::Parts;
use fmcp_core::error::FmcpError;

use crate::api_error::ApiError;
use crate::state::{AppState, SESSION_COOKIE};

/// Admin resolved from a valid `fmcp_session` cookie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthedAdmin {
    pub id: String,
    pub email: String,
}

impl FromRequestParts<AppState> for AuthedAdmin {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let session_id = session_cookie(&parts.headers).ok_or_else(invalid_credentials)?;
        match state.auth.session_admin(&session_id).await {
            Ok(admin) => Ok(AuthedAdmin {
                id: admin.id,
                email: admin.email,
            }),
            Err(FmcpError::Auth(_)) => Err(invalid_credentials()),
            Err(other) => Err(other.into()),
        }
    }
}

/// Client IP for request throttling; never fails.
///
/// `ConnectInfo` exists under a real listener; `Router::oneshot` tests have
/// none and share one stable bucket. Checking the request extension instead of
/// extracting `ConnectInfo` keeps the extractor infallible either way.
pub struct ClientIp(pub String);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(addr)| addr.ip().to_string())
            .unwrap_or_else(|| "unknown".to_owned());
        Ok(ClientIp(ip))
    }
}

/// First non-empty `fmcp_session` value across all `Cookie` headers.
pub fn session_cookie(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == SESSION_COOKIE)
        .map(|(_, value)| value.to_owned())
        .filter(|value| !value.is_empty())
}

/// The single 401 body used for every unauthenticated request.
pub fn invalid_credentials() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
        "Invalid credentials.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(
                header::HeaderName::try_from(*name).unwrap(),
                header::HeaderValue::from_str(value).unwrap(),
            );
        }
        headers
    }

    #[test]
    fn extracts_session_from_multi_cookie_header() {
        let h = headers(&[("cookie", "theme=dark; fmcp_session=abc; x=1")]);
        assert_eq!(session_cookie(&h).as_deref(), Some("abc"));
    }

    #[test]
    fn missing_or_empty_session_is_none() {
        assert!(session_cookie(&headers(&[("cookie", "theme=dark")])).is_none());
        assert!(session_cookie(&headers(&[("cookie", "fmcp_session=")])).is_none());
        assert!(session_cookie(&HeaderMap::new()).is_none());
    }
}
