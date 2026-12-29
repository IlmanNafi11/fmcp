//! Integration tests for Google sign-in routes (contracts.md §1–3).
//!
//! A mock `GoogleClient` is injected through `AppStateBuilder`; no network is
//! touched. Covers providers discovery, the start redirect + PKCE state
//! cookie, and every callback failure path ending in
//! `/workspace/login?auth_error=google` with no session cookie.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use fmcp_auth::AuthService;
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_server::handlers::auth_google::{
    GOOGLE_STATE_COOKIE, GoogleClient, GoogleIdentity, sanitize_next,
};
use fmcp_server::{AppState, AppStateBuilder, router};
use fmcp_store::Store;
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

const EMAIL: &str = "admin@example.com";
const PASSWORD: &str = "Correct-Horse-42!";

/// Mock identity provider: fixed tokens, scriptable identity.
#[derive(Default)]
struct MockGoogle {
    identity: Mutex<Option<GoogleIdentity>>,
    fail_exchange: Mutex<bool>,
    seen_verifier: Mutex<Option<String>>,
    seen_redirect: Mutex<Option<String>>,
}

impl MockGoogle {
    fn with_identity(email: &str, verified: bool) -> Self {
        let mock = Self::default();
        *mock.identity.lock().unwrap() = Some(GoogleIdentity {
            email: email.into(),
            email_verified: verified,
        });
        mock
    }
}

#[async_trait::async_trait]
impl GoogleClient for MockGoogle {
    async fn exchange_code(
        &self,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
    ) -> Result<String, String> {
        if *self.fail_exchange.lock().unwrap() {
            return Err("token endpoint 500".into());
        }
        if code != "good-code" {
            return Err("unknown code".into());
        }
        *self.seen_verifier.lock().unwrap() = Some(verifier.to_owned());
        *self.seen_redirect.lock().unwrap() = Some(redirect_uri.to_owned());
        Ok("access-token".into())
    }

    async fn userinfo(&self, access_token: &str) -> Result<GoogleIdentity, String> {
        if access_token != "access-token" {
            return Err("bad token".into());
        }
        self.identity
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "no identity".into())
    }
}

async fn test_state_with(google: Option<Arc<MockGoogle>>) -> (tempfile::TempDir, AppState, String) {
    let dir = tempfile::tempdir().unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let env: Vec<(&str, &str)> = if google.is_some() {
        vec![
            ("FMCP_GOOGLE_CLIENT_ID", "cid.apps.googleusercontent.com"),
            ("FMCP_GOOGLE_CLIENT_SECRET", "gsecret"),
            ("FMCP_PUBLIC_BASE_URL", "https://fmcp.example.com"),
        ]
    } else {
        vec![]
    };
    let cfg = Config::from_parts(None, &env).unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let mut builder = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth);
    if let Some(mock) = google {
        builder = builder.google_client(mock as Arc<dyn GoogleClient>);
    }
    let state = builder.build().unwrap();
    let base = state
        .cfg
        .public_base_url
        .clone()
        .unwrap_or_else(|| "https://fmcp.example.com".into());
    (dir, state, base)
}

fn host_of(base: &str) -> &str {
    base.trim_start_matches("https://").trim_end_matches('/')
}

async fn send(
    state: &AppState,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
) -> (
    StatusCode,
    HashMap<String, Vec<String>>,
    serde_json::Value,
    String,
) {
    let host = state
        .cfg
        .public_base_url
        .as_deref()
        .map(host_of)
        .unwrap_or("127.0.0.1");
    let mut req = Request::builder()
        .uri(uri)
        .method(method)
        .header("host", host);
    if let Some(cookie) = cookie {
        req = req.header("Cookie", cookie.to_owned());
    }
    let resp = router(state.clone())
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let mut headers: HashMap<String, Vec<String>> = HashMap::new();
    for (name, value) in resp.headers() {
        headers
            .entry(name.as_str().to_ascii_lowercase())
            .or_default()
            .push(value.to_str().unwrap_or_default().to_owned());
    }
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (status, headers, body, text)
}

fn location(headers: &HashMap<String, Vec<String>>) -> String {
    headers
        .get("location")
        .and_then(|v| v.first())
        .cloned()
        .unwrap_or_default()
}

fn set_cookies(headers: &HashMap<String, Vec<String>>) -> String {
    headers
        .get("set-cookie")
        .map(|v| v.join("\n"))
        .unwrap_or_default()
}

#[test]
fn sanitize_next_keeps_only_same_app_paths() {
    assert_eq!(sanitize_next(None), "/");
    assert_eq!(sanitize_next(Some("/servers?tab=1")), "/servers?tab=1");
    assert_eq!(sanitize_next(Some("/workspace/servers")), "/servers");
    assert_eq!(sanitize_next(Some("/workspace")), "/");
    assert_eq!(sanitize_next(Some("/login")), "/");
    assert_eq!(sanitize_next(Some("/login?next=/x")), "/");
    assert_eq!(sanitize_next(Some("//evil.com")), "/");
    assert_eq!(sanitize_next(Some("/\\evil.com")), "/");
    assert_eq!(sanitize_next(Some("https://evil.com")), "/");
    assert_eq!(sanitize_next(Some(" /servers")), "/");
    assert_eq!(sanitize_next(Some("/workspace//evil.com")), "/");
}

#[tokio::test]
async fn providers_reports_google_configured_or_not() {
    let (_d, state, _) = test_state_with(None).await;
    let (status, _, body, _) = send(&state, "GET", "/api/auth/providers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"google": false}));

    let (_d2, state2, _) =
        test_state_with(Some(Arc::new(MockGoogle::with_identity(EMAIL, true)))).await;
    let (status, _, body, _) = send(&state2, "GET", "/api/auth/providers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"google": true}));
}

#[tokio::test]
async fn start_redirects_to_google_with_pkce_and_state_cookie() {
    let (_d, state, _) =
        test_state_with(Some(Arc::new(MockGoogle::with_identity(EMAIL, true)))).await;
    let (status, headers, _, _) = send(
        &state,
        "GET",
        "/api/auth/google/start?next=%2Fworkspace%2Fservers",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FOUND);
    let loc = location(&headers);
    assert!(
        loc.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"),
        "{loc}"
    );
    assert!(loc.contains("client_id=cid.apps.googleusercontent.com"));
    assert!(loc.contains("response_type=code"));
    assert!(loc.contains("scope=openid%20email"));
    assert!(loc.contains("code_challenge_method=S256"));
    assert!(loc.contains("prompt=select_account"));
    assert!(
        loc.contains(
            "redirect_uri=https%3A%2F%2Ffmcp.example.com%2Fapi%2Fauth%2Fgoogle%2Fcallback"
        )
    );
    let cookie = headers.get("set-cookie").unwrap().join("\n");
    assert!(
        cookie.contains(&format!("{GOOGLE_STATE_COOKIE}=")),
        "{cookie}"
    );
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("SameSite=Lax"));
    assert!(cookie.contains("Path=/api/auth/google"));
    assert!(cookie.contains("Max-Age=600"));
    assert!(cookie.contains("Secure"));
    // The sealed cookie must not expose the verifier or state in clear.
    let state_param = loc
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    assert!(!cookie.contains(state_param), "state leaked in cookie");
}

#[tokio::test]
async fn start_is_404_when_google_is_not_configured() {
    let (_d, state, _) = test_state_with(None).await;
    let (status, _, body, _) = send(&state, "GET", "/api/auth/google/start", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "google_not_configured");
}

/// Run start, extract the state param and the sealed cookie value.
async fn begin_flow(state: &AppState) -> (String, String) {
    let (_, headers, _, _) = send(
        state,
        "GET",
        "/api/auth/google/start?next=%2Fworkspace%2Fservers",
        None,
    )
    .await;
    let loc = location(&headers);
    let state_param = loc
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();
    let cookie_line = set_cookies(&headers);
    let sealed = cookie_line
        .split(&format!("{GOOGLE_STATE_COOKIE}="))
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    (state_param, format!("{GOOGLE_STATE_COOKIE}={sealed}"))
}

#[tokio::test]
async fn callback_happy_path_sets_session_and_redirects_to_next() {
    let mock = Arc::new(MockGoogle::with_identity("ADMIN@example.com", true));
    let (_d, state, _) = test_state_with(Some(mock.clone())).await;
    let (state_param, cookie) = begin_flow(&state).await;
    let (status, headers, _, _) = send(
        &state,
        "GET",
        &format!("/api/auth/google/callback?code=good-code&state={state_param}"),
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(location(&headers), "/workspace/servers");
    let cookies = headers.get("set-cookie").unwrap().join("\n");
    assert!(cookies.contains("fmcp_session="), "{cookies}");
    assert!(cookies.contains("HttpOnly"));
    assert!(
        cookies.contains(&format!("{GOOGLE_STATE_COOKIE}=;")),
        "state cleared"
    );
    assert!(
        headers
            .get("cache-control")
            .is_some_and(|v| v.iter().any(|c| c == "no-store"))
    );
    assert!(mock.seen_verifier.lock().unwrap().is_some());
    assert_eq!(
        mock.seen_redirect.lock().unwrap().as_deref(),
        Some("https://fmcp.example.com/api/auth/google/callback")
    );
    // The issued session is a normal FMCP session.
    let session_cookie = cookies
        .split("fmcp_session=")
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let (me_status, _, me_body, _) = send(
        &state,
        "GET",
        "/api/me",
        Some(&format!("fmcp_session={session_cookie}")),
    )
    .await;
    assert_eq!(me_status, StatusCode::OK);
    assert_eq!(me_body["email"], EMAIL);
}

/// Default `next` (home) must redirect to `/workspace` without a trailing
/// slash: `/workspace/` is not served by the router, so the old
/// `${APP_BASENAME}${next}` produced `/workspace/` and a JSON 404.
#[tokio::test]
async fn callback_home_redirect_has_no_trailing_slash() {
    let mock = Arc::new(MockGoogle::with_identity(EMAIL, true));
    let (_d, state, _) = test_state_with(Some(mock)).await;
    let (_, headers, _, _) = send(&state, "GET", "/api/auth/google/start?next=%2F", None).await;
    let loc = location(&headers);
    let state_param = loc
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();
    let cookie_line = set_cookies(&headers);
    let sealed = cookie_line
        .split(&format!("{GOOGLE_STATE_COOKIE}="))
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let cookie = format!("{GOOGLE_STATE_COOKIE}={sealed}");
    let (status, headers, _, _) = send(
        &state,
        "GET",
        &format!("/api/auth/google/callback?code=good-code&state={state_param}"),
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(location(&headers), "/workspace");
}

async fn assert_generic_failure(state: &AppState, uri: &str, cookie: Option<&str>) {
    let (status, headers, _, _) = send(state, "GET", uri, cookie).await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(location(&headers), "/workspace/login?auth_error=google");
    let cookies = set_cookies(&headers);
    assert!(
        !cookies.contains("fmcp_session="),
        "no session on failure: {cookies}"
    );
    assert!(
        cookies.contains(&format!("{GOOGLE_STATE_COOKIE}=;")),
        "state cleared: {cookies}"
    );
}

#[tokio::test]
async fn callback_failures_all_take_the_generic_path() {
    // Unknown admin.
    let mock = Arc::new(MockGoogle::with_identity("stranger@example.com", true));
    let (_d, state, _) = test_state_with(Some(mock)).await;
    let (state_param, cookie) = begin_flow(&state).await;
    assert_generic_failure(
        &state,
        &format!("/api/auth/google/callback?code=good-code&state={state_param}"),
        Some(&cookie),
    )
    .await;
    assert_eq!(
        state.store.count_admins().await.unwrap(),
        1,
        "Google never creates an admin"
    );

    // Unverified email.
    let mock = Arc::new(MockGoogle::with_identity(EMAIL, false));
    let (_d, state, _) = test_state_with(Some(mock)).await;
    let (state_param, cookie) = begin_flow(&state).await;
    assert_generic_failure(
        &state,
        &format!("/api/auth/google/callback?code=good-code&state={state_param}"),
        Some(&cookie),
    )
    .await;

    // State mismatch.
    let mock = Arc::new(MockGoogle::with_identity(EMAIL, true));
    let (_d, state, _) = test_state_with(Some(mock)).await;
    let (_state_param, cookie) = begin_flow(&state).await;
    assert_generic_failure(
        &state,
        "/api/auth/google/callback?code=good-code&state=wrong-state",
        Some(&cookie),
    )
    .await;

    // Missing cookie.
    let (_d, state, _) =
        test_state_with(Some(Arc::new(MockGoogle::with_identity(EMAIL, true)))).await;
    assert_generic_failure(
        &state,
        "/api/auth/google/callback?code=good-code&state=whatever",
        None,
    )
    .await;

    // Google denial.
    let (_d, state, _) =
        test_state_with(Some(Arc::new(MockGoogle::with_identity(EMAIL, true)))).await;
    assert_generic_failure(
        &state,
        "/api/auth/google/callback?error=access_denied",
        None,
    )
    .await;

    // Token exchange failure.
    let mock = Arc::new(MockGoogle::with_identity(EMAIL, true));
    *mock.fail_exchange.lock().unwrap() = true;
    let (_d, state, _) = test_state_with(Some(mock)).await;
    let (state_param, cookie) = begin_flow(&state).await;
    assert_generic_failure(
        &state,
        &format!("/api/auth/google/callback?code=good-code&state={state_param}"),
        Some(&cookie),
    )
    .await;
}

#[tokio::test]
async fn callback_rejects_expired_state_cookie() {
    let mock = Arc::new(MockGoogle::with_identity(EMAIL, true));
    let (_d, state, _) = test_state_with(Some(mock)).await;
    let (state_param, _cookie) = begin_flow(&state).await;
    // Forge an already-expired state payload sealed with the same service key.
    let expired = serde_json::json!({
        "state": state_param,
        "verifier": "v",
        "next": "/",
        "exp": 1,
    })
    .to_string();
    let sealed = state.crypto.encrypt_ctx(&expired, "google_oidc").unwrap();
    assert_generic_failure(
        &state,
        &format!("/api/auth/google/callback?code=good-code&state={state_param}"),
        Some(&format!("{GOOGLE_STATE_COOKIE}={sealed}")),
    )
    .await;
}
