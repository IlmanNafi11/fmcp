//! Google sign-in: provider discovery, OAuth start (PKCE + encrypted state
//! cookie), and the callback that ends in a normal `fmcp_session`.
//!
//! Transport is held behind [`GoogleClient`] so handler tests inject a mock
//! identity provider instead of reaching the network; the production client
//! calls Google's fixed token and userinfo endpoints.

use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::header::{CACHE_CONTROL, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

use crate::api_error::ApiError;
use crate::handlers::admin::{no_store_headers, session_cookie_headers};
use crate::state::AppState;

/// Cookie carrying the encrypted `{state, verifier, next, exp}` for one flow.
pub const GOOGLE_STATE_COOKIE: &str = "fmcp_google_state";
const STATE_COOKIE_PATH: &str = "/api/auth/google";
const STATE_TTL_SECS: i64 = 600;
const STATE_AAD: &str = "google_oidc";
const APP_BASENAME: &str = "/workspace";
const GOOGLE_AUTHORIZE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_URL: &str = "https://openidconnect.googleapis.com/v1/userinfo";
const OUTBOUND_TIMEOUT: Duration = Duration::from_secs(10);

/// One Google identity read from the userinfo endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleIdentity {
    pub email: String,
    pub email_verified: bool,
}

/// Google's token + userinfo calls, injectable for tests.
#[async_trait::async_trait]
pub trait GoogleClient: Send + Sync {
    /// Exchange an authorization code for an access token.
    async fn exchange_code(
        &self,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
    ) -> Result<String, String>;
    /// Read the userinfo endpoint with the access token.
    async fn userinfo(&self, access_token: &str) -> Result<GoogleIdentity, String>;
}

/// Production client: fixed Google endpoints, 10 s timeout, no redirects.
pub struct HttpGoogleClient {
    client: reqwest::Client,
    client_id: String,
    client_secret: String,
}

impl HttpGoogleClient {
    pub fn new(client_id: String, client_secret: String) -> Option<Self> {
        let client = reqwest::Client::builder()
            .timeout(OUTBOUND_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?;
        Some(Self {
            client,
            client_id,
            client_secret,
        })
    }
}

#[async_trait::async_trait]
impl GoogleClient for HttpGoogleClient {
    async fn exchange_code(
        &self,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
    ) -> Result<String, String> {
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", self.client_id.as_str()),
            ("client_secret", self.client_secret.as_str()),
            ("redirect_uri", redirect_uri),
            ("code_verifier", verifier),
        ];
        let resp = self
            .client
            .post(GOOGLE_TOKEN_URL)
            .form(&form)
            .send()
            .await
            .map_err(|e| format!("google token request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("google token exchange status {}", resp.status()));
        }
        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("google token response parse failed: {e}"))?;
        body.get("access_token")
            .and_then(serde_json::Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| "google token response lacked access_token".to_owned())
    }

    async fn userinfo(&self, access_token: &str) -> Result<GoogleIdentity, String> {
        let resp = self
            .client
            .get(GOOGLE_USERINFO_URL)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("google userinfo request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("google userinfo status {}", resp.status()));
        }
        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("google userinfo parse failed: {e}"))?;
        Ok(GoogleIdentity {
            email: body
                .get("email")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            email_verified: match body.get("email_verified") {
                Some(serde_json::Value::Bool(v)) => *v,
                Some(serde_json::Value::String(v)) => v.eq_ignore_ascii_case("true"),
                _ => false,
            },
        })
    }
}

/// What the start route stores inside the encrypted state cookie.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct StatePayload {
    state: String,
    verifier: String,
    next: String,
    exp: i64,
}

fn now_unix() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

/// Server-side equivalent of `safeNextTarget` (ui/src/lib/share.ts): only a
/// same-app absolute path is honored, the router basename is stripped, login
/// targets are normalized to "/", anything else falls back to "/".
pub fn sanitize_next(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return "/".into();
    };
    if raw.is_empty()
        || raw.starts_with(char::is_whitespace)
        || raw.chars().any(|c| (c as u32) < 0x20 || (c as u32) == 0x7f)
    {
        return "/".into();
    }
    if !raw.starts_with('/') || raw.starts_with("//") || raw.starts_with("/\\") {
        return "/".into();
    }
    let stripped: &str = if raw == APP_BASENAME {
        "/"
    } else if let Some(with_slash) = raw.strip_prefix(APP_BASENAME)
        && with_slash.starts_with('/')
    {
        // Keep the leading slash that the basename strip removed.
        with_slash
    } else {
        raw
    };
    if stripped.starts_with("//") || stripped.starts_with("/\\") {
        return "/".into();
    }
    if stripped == "/login"
        || stripped.starts_with("/login?")
        || stripped.starts_with("/login#")
        || stripped.starts_with("/login/")
    {
        return "/".into();
    }
    stripped.to_owned()
}

fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn random_token() -> String {
    let bytes: [u8; 32] = rand::random();
    base64url(&bytes)
}

fn sha256_raw(input: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(input).into()
}

fn urlencode(value: &str) -> String {
    // form encoding turns spaces into '+', OAuth query strings expect %20.
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn state_cookie_header(state: &AppState, value: &str, max_age: i64) -> String {
    let secure = if state.cfg.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{GOOGLE_STATE_COOKIE}={value}; HttpOnly{secure}; SameSite=Lax; Path={STATE_COOKIE_PATH}; Max-Age={max_age}"
    )
}

fn clear_state_cookie_header(state: &AppState) -> String {
    state_cookie_header(state, "", 0)
}

fn redirect_with_cookies(location: &str, cookies: Vec<String>) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        LOCATION,
        HeaderValue::from_str(location).unwrap_or_else(|_| HeaderValue::from_static("/")),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    for cookie in cookies {
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            headers.append(SET_COOKIE, value);
        }
    }
    (StatusCode::FOUND, headers).into_response()
}

/// Browser path for a sanitized `next`. Home is `/workspace` (no trailing
/// slash) so the redirect never lands on a path the router does not serve.
fn post_login_location(next: &str) -> String {
    if next == "/" {
        APP_BASENAME.to_owned()
    } else {
        format!("{APP_BASENAME}{next}")
    }
}

fn google_redirect_uri(state: &AppState) -> Option<String> {
    let base = state
        .cfg
        .public_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .trim_end_matches('/');
    Some(format!("{base}/api/auth/google/callback"))
}

fn google_not_configured() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "google_not_configured",
        "Google sign-in is not configured.",
    )
}

fn state_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == GOOGLE_STATE_COOKIE)
        .map(|(_, value)| value.to_owned())
        .filter(|v| !v.is_empty())
}

/// Failure path shared by every callback error: clear the state cookie, set
/// no session cookie, and send the browser to the login page with the generic
/// error flag. The reason is logged at warning level with no tokens or email.
fn google_failure(state: &AppState, reason: &'static str) -> Response {
    tracing::warn!(reason, "google sign-in failed");
    let location = format!("{APP_BASENAME}/login?auth_error=google");
    redirect_with_cookies(&location, vec![clear_state_cookie_header(state)])
}

/// `GET /api/auth/providers` — whether the Google button should show.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ProvidersResponse {
    pub google: bool,
}

pub async fn providers(State(state): State<AppState>) -> Json<ProvidersResponse> {
    Json(ProvidersResponse {
        google: state.cfg.google_signin_enabled() && state.google_client.is_some(),
    })
}

#[derive(Debug, Deserialize)]
pub struct StartQuery {
    pub next: Option<String>,
}

/// `GET /api/auth/google/start` — 302 to Google with PKCE + state cookie.
pub async fn start(
    State(state): State<AppState>,
    Query(query): Query<StartQuery>,
) -> Result<Response, ApiError> {
    let Some(redirect_uri) = google_redirect_uri(&state) else {
        return Err(google_not_configured());
    };
    let Some(client_id) = state.cfg.google_client_id.as_deref() else {
        return Err(google_not_configured());
    };
    if state.cfg.google_client_secret.is_none() || state.google_client.is_none() {
        return Err(google_not_configured());
    }
    let state_token = random_token();
    let verifier = random_token();
    let challenge = base64url(&sha256_raw(verifier.as_bytes()));
    let payload = StatePayload {
        state: state_token.clone(),
        verifier,
        next: sanitize_next(query.next.as_deref()),
        exp: now_unix() + STATE_TTL_SECS,
    };
    let json = serde_json::to_string(&payload)
        .map_err(|e| fmcp_core::error::FmcpError::Internal(format!("state encode failed: {e}")))?;
    let sealed = state.crypto.encrypt_ctx(&json, STATE_AAD)?;
    let cookie = state_cookie_header(&state, &sealed, STATE_TTL_SECS);
    let location = format!(
        "{GOOGLE_AUTHORIZE_URL}?client_id={}&redirect_uri={}&response_type=code&scope={}&state={}&code_challenge={}&code_challenge_method=S256&prompt=select_account",
        urlencode(client_id),
        urlencode(&redirect_uri),
        urlencode("openid email"),
        urlencode(&state_token),
        urlencode(&challenge),
    );
    Ok(redirect_with_cookies(&location, vec![cookie]))
}

#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

/// Constant-time equality for two state strings.
fn state_matches(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

/// `GET /api/auth/google/callback` — finish Google sign-in and issue the
/// normal `fmcp_session`.
pub async fn callback(
    State(state): State<AppState>,
    Query(query): Query<CallbackQuery>,
    headers: HeaderMap,
) -> Response {
    if query.error.is_some() {
        return google_failure(&state, "google_denied");
    }
    let Some(raw_cookie) = state_cookie(&headers) else {
        return google_failure(&state, "missing_state_cookie");
    };
    let Ok(plaintext) = state.crypto.decrypt_ctx(&raw_cookie, STATE_AAD) else {
        return google_failure(&state, "state_cookie_undecryptable");
    };
    let Ok(payload) = serde_json::from_str::<StatePayload>(&plaintext) else {
        return google_failure(&state, "state_cookie_malformed");
    };
    if payload.exp <= now_unix() {
        return google_failure(&state, "state_expired");
    }
    let Some(query_state) = query.state.as_deref() else {
        return google_failure(&state, "missing_query_state");
    };
    if !state_matches(&payload.state, query_state) {
        return google_failure(&state, "state_mismatch");
    }
    let Some(code) = query.code.as_deref().filter(|c| !c.is_empty()) else {
        return google_failure(&state, "missing_code");
    };
    let Some(redirect_uri) = google_redirect_uri(&state) else {
        return google_failure(&state, "not_configured");
    };
    let Some(client) = state.google_client.as_ref() else {
        return google_failure(&state, "client_missing");
    };
    let access_token = match client
        .exchange_code(code, &payload.verifier, &redirect_uri)
        .await
    {
        Ok(token) => token,
        Err(_) => return google_failure(&state, "token_exchange_failed"),
    };
    let identity = match client.userinfo(&access_token).await {
        Ok(identity) => identity,
        Err(_) => return google_failure(&state, "userinfo_failed"),
    };
    let session_id = match state
        .auth
        .complete_google_login(identity.email_verified, &identity.email)
        .await
    {
        Ok(Some(session_id)) => session_id,
        Ok(None) => return google_failure(&state, "identity_not_allowed"),
        Err(_) => return google_failure(&state, "session_create_failed"),
    };
    let session_cookie_value = session_cookie_headers(&state, &session_id)
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut cookies = vec![clear_state_cookie_header(&state)];
    if let Some(cookie) = session_cookie_value {
        cookies.push(cookie);
    }
    let location = post_login_location(&payload.next);
    let mut response = redirect_with_cookies(&location, cookies);
    for (name, value) in no_store_headers() {
        if let Some(name) = name {
            response.headers_mut().insert(name, value);
        }
    }
    response
}
