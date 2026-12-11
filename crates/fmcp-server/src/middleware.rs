//! Session-cookie auth, the client-ip extractor, and the admin-API
//! Host/Origin guard.
//!
//! Any handler that takes `AuthedAdmin` is behind session auth; extraction
//! failures become a 401 with the same wire body for every cause (missing,
//! unknown, or expired session), so responses never reveal which one it was.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::StatusCode;
use axum::http::header::{self, HOST, ORIGIN};
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::Response;
use fmcp_core::error::FmcpError;
pub(crate) use fmcp_core::net::{bare_host, host_of_url};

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

/// The single 401 body for every virtual-key authentication failure.
pub fn invalid_api_key() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "invalid_api_key",
        "Invalid API key.",
    )
}

/// The single 403 body for Host/Origin guard rejections.
pub fn forbidden_host() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "forbidden", "Forbidden.")
}

/// True when `ip` is a globally routable unicast address (not loopback,
/// private, link-local, multicast, broadcast, documentation, CGNAT, or
/// unspecified). Std `is_global` (unstable) is avoided; the checks mirror
/// the IANA special-purpose registries (SEC-01 SSRF guard).
pub(crate) fn is_global_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(o[0] == 0
                || o[0] == 10
                || o[0] == 127
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 169 && o[1] == 254)
                || (o[0] == 172 && (16..=31).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 192 && o[1] == 88 && o[2] == 99)
                || (o[0] == 192 && o[1] == 168)
                || (o[0] == 198 && (18..=19).contains(&o[1]))
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
                || o[0] >= 224)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_global_ip(IpAddr::V4(v4));
            }
            let s = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xff0e) == 0xff00
                || s[0] == 0x2001 && s[1] == 0x0db8)
        }
    }
}

/// True when `ip` falls inside any `(network, prefix-len)` CIDR allowlist
/// entry of the same address family (SEC-01).
pub(crate) fn ip_in_cidrs(ip: IpAddr, cidrs: &[(IpAddr, u8)]) -> bool {
    cidrs.iter().any(|(net, prefix)| match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(n)) => {
            let bits = (*prefix).min(32) as u32;
            if bits == 0 {
                return true;
            }
            let shift = 32 - bits;
            (a.to_bits() >> shift) == (n.to_bits() >> shift)
        }
        (IpAddr::V6(a), IpAddr::V6(n)) => {
            let bits = (*prefix).min(128) as u32;
            if bits == 0 {
                return true;
            }
            let shift = 128 - bits;
            (a.to_bits() >> shift) == (n.to_bits() >> shift)
        }
        _ => false,
    })
}

/// Shared Host allowlist (DNS-rebinding guard, RUSTSEC-2026-0189 style):
/// loopback names/IPs and the configured listen IP are accepted (any
/// port). When the listener is unspecified (`0.0.0.0`/`::`, e.g. Docker)
/// any IP-literal host is accepted (container-IP access) while DNS names
/// stay rejected; front such deployments with a validating proxy.
pub(crate) fn host_str_allowed(listen_ip: IpAddr, host: &str) -> bool {
    let bare = bare_host(host);
    if bare.is_empty() {
        return false;
    }
    if bare == "localhost" || bare == "127.0.0.1" || bare == "[::1]" || bare == "::1" {
        return true;
    }
    if listen_ip.is_unspecified() {
        return bare.parse::<IpAddr>().is_ok() || bare.starts_with('[');
    }
    bare == listen_ip.to_string() || bare == format!("[{listen_ip}]")
}

/// Host authority (`host[:port]`) from an `Origin` header value.
fn origin_host(origin: &str) -> Option<String> {
    let authority = origin
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(origin);
    let end = authority.find(['/', '?', '#']).unwrap_or(authority.len());
    let authority = &authority[..end];
    (!authority.is_empty()).then(|| authority.to_owned())
}

/// Host/Origin guard for the admin API (`/api/*`).
///
/// - `Host` absent or not on the allowlist → 403. HTTP/1.1 always
///   carries `Host`; a request without one cannot be distinguished from
///   a rebinding attempt, so it is rejected outright. (In-process
///   `oneshot` tests must set a loopback `Host` explicitly.)
/// - Mutating methods (`POST`/`PUT`/`PATCH`/`DELETE`) with an `Origin`
///   header: the origin host must equal the request `Host` host or pass
///   the same allowlist, else 403. No `Origin` → allow (curl/native).
/// - Skips `/health` and the `/mcp` nest (which has its own guard).
pub async fn admin_host_origin_guard(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let path = req.uri().path();
    if path == "/health" || path == "/mcp" || path.starts_with("/mcp/") {
        return Ok(next.run(req).await);
    }
    let listen_ip = state.cfg.http_listen.ip();
    let request_host = req
        .headers()
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty());
    let Some(host) = request_host else {
        return Err(forbidden_host());
    };
    if !host_str_allowed(listen_ip, host) {
        return Err(forbidden_host());
    }
    let mutating = matches!(
        *req.method(),
        axum::http::Method::POST
            | axum::http::Method::PUT
            | axum::http::Method::PATCH
            | axum::http::Method::DELETE
    );
    if mutating && let Some(origin) = req.headers().get(ORIGIN).and_then(|v| v.to_str().ok()) {
        let oh = origin_host(origin.trim());
        let ok = match (&oh, request_host) {
            (Some(o), Some(rh)) if bare_host(o) == bare_host(rh) => true,
            (Some(o), _) => host_str_allowed(listen_ip, o),
            (None, _) => false,
        };
        if !ok {
            return Err(forbidden_host());
        }
    }
    Ok(next.run(req).await)
}

/// Resolve the admin from the session cookie, if any. Used by the OAuth
/// callback to compare the caller against the flow initiator without
/// turning a missing/invalid cookie into a bare 401 (the callback body
/// stays the generic 403 either way).
pub async fn resolve_admin_from_cookie(
    state: &AppState,
    headers: &axum::http::HeaderMap,
) -> Option<AuthedAdmin> {
    let session_id = session_cookie(headers)?;
    match state.auth.session_admin(&session_id).await {
        Ok(admin) => Some(AuthedAdmin {
            id: admin.id,
            email: admin.email,
        }),
        Err(_) => None,
    }
}

/// Virtual key resolved from `Authorization: Bearer <token>` or
/// `x-api-key: <token>`. Both headers present with different values is a
/// 401; every failure cause shares the identical `invalid_api_key` body.
#[derive(Debug, Clone)]
pub struct AuthedVirtualKey(pub fmcp_auth::virtual_key::AuthenticatedKey);

impl FromRequestParts<AppState> for AuthedVirtualKey {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let bearer = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let api_key = parts
            .headers
            .get("x-api-key")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let token = match (bearer, api_key) {
            (Some(b), Some(k)) if b != k => return Err(invalid_api_key()),
            (Some(b), _) => Some(b.to_owned()),
            (None, Some(k)) => Some(k.to_owned()),
            (None, None) => None,
        }
        .ok_or_else(invalid_api_key)?;
        match state.virtual_keys.authenticate_key(&token).await {
            Ok(key) => Ok(AuthedVirtualKey(key)),
            Err(FmcpError::Auth(_)) => Err(invalid_api_key()),
            Err(other) => Err(other.into()),
        }
    }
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

    fn listen(ip: &str) -> IpAddr {
        ip.parse().unwrap()
    }

    #[test]
    fn host_str_allowed_loopback_and_listen_ip() {
        let loopback = listen("127.0.0.1");
        assert!(host_str_allowed(loopback, "localhost"));
        assert!(host_str_allowed(loopback, "localhost:4321"));
        assert!(host_str_allowed(loopback, "127.0.0.1:8080"));
        assert!(host_str_allowed(loopback, "[::1]:8080"));
        assert!(!host_str_allowed(loopback, "evil.example.com"));
        assert!(!host_str_allowed(loopback, "evil.example.com:8080"));
        assert!(!host_str_allowed(loopback, ""));
        // Configured listen IP is allowed on any port.
        let custom = listen("192.168.1.50");
        assert!(host_str_allowed(custom, "192.168.1.50:9999"));
        assert!(!host_str_allowed(custom, "192.168.1.51"));
    }

    #[test]
    fn host_str_allowed_unspecified_listen_accepts_ip_literals_only() {
        let unspecified = listen("0.0.0.0");
        assert!(host_str_allowed(unspecified, "172.18.0.5:8080"));
        assert!(host_str_allowed(unspecified, "[fd00::1]:8080"));
        assert!(!host_str_allowed(unspecified, "evil.example.com"));
    }

    #[test]
    fn bare_host_strips_port_and_lowercases() {
        assert_eq!(bare_host("LOCALHOST:3000"), "localhost");
        assert_eq!(bare_host("127.0.0.1:8080"), "127.0.0.1");
        assert_eq!(bare_host("[::1]:8080"), "[::1]");
        assert_eq!(bare_host("example.com"), "example.com");
    }

    #[test]
    fn origin_host_extracts_authority() {
        assert_eq!(
            origin_host("https://evil.example.com:8443/path").as_deref(),
            Some("evil.example.com:8443")
        );
        assert_eq!(
            origin_host("http://localhost:4321").as_deref(),
            Some("localhost:4321")
        );
        assert!(origin_host("").is_none());
        assert!(origin_host("https://").is_none());
    }
}
