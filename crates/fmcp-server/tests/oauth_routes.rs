//! OAuth callback initiator-enforcement integration tests (ship-fix batch).
//!
//! Driven through `tower::ServiceExt::oneshot` against a real router with a
//! mock IdP over a loopback socket. Contract under test:
//! - no/invalid session cookie → generic 403 (never reveals server/flow existence)
//! - valid cookie, wrong admin → generic 403
//! - valid cookie, initiating admin → completes the flow (302 to the UI)
//! - `POST .../oauth/authorize` records the calling admin as the initiator

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use fmcp_auth::AuthService;
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::auth::{CredentialBackend as _, InMemoryBackend, PendingAuthRegistry};
use fmcp_mcp::fixture::test_support;
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, OAuth2Auth, Transport};
use fmcp_server::{AppState, AppStateBuilder, router};
use fmcp_store::Store;
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

// --- Mock IdP ---------------------------------------------------------------

#[derive(Clone, Default)]
struct MockState {
    base: Arc<std::sync::OnceLock<String>>,
}

async fn well_known(
    axum::extract::State(st): axum::extract::State<MockState>,
) -> Json<serde_json::Value> {
    let base = st.base.get().expect("base set").clone();
    Json(json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/authorize"),
        "token_endpoint": format!("{base}/token"),
        "registration_endpoint": format!("{base}/register"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic", "none"],
        "scopes_supported": ["read"],
    }))
}

async fn authorize(
    axum::extract::State(st): axum::extract::State<MockState>,
    axum::extract::Query(q): axum::extract::Query<BTreeMap<String, String>>,
) -> axum::response::Redirect {
    let redirect = q
        .get("redirect_uri")
        .cloned()
        .unwrap_or_else(|| format!("{}/cb", st.base.get().unwrap()));
    let state_param = q.get("state").cloned().unwrap_or_default();
    axum::response::Redirect::temporary(&format!("{redirect}?code=mock-code&state={state_param}"))
}

async fn register() -> Json<serde_json::Value> {
    Json(json!({
        "client_id": "fmcp-client",
        "client_secret": "cs-secret",
        "client_name": "FMCP",
        "redirect_uris": [],
    }))
}

#[derive(serde::Deserialize)]
struct TokenForm {
    grant_type: String,
    #[serde(default)]
    client_id: Option<String>,
}

fn basic_client_id(headers: &axum::http::HeaderMap) -> Option<String> {
    use base64::Engine as _;
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let encoded = raw.strip_prefix("Basic ")?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let (client_id, _) = text.split_once(':')?;
    Some(client_id.to_string())
}

async fn token(
    headers: axum::http::HeaderMap,
    axum::extract::Form(form): axum::extract::Form<TokenForm>,
) -> Json<serde_json::Value> {
    let client_id = form.client_id.clone().or_else(|| basic_client_id(&headers));
    let access_token = match client_id.as_deref() {
        Some("client-a") => "tok-client-a",
        Some("client-b") => "tok-client-b",
        _ => "tok-1",
    };
    match form.grant_type.as_str() {
        "authorization_code" => Json(json!({
            "access_token": access_token,
            "token_type": "Bearer",
            "expires_in": 3600u64,
            "refresh_token": "refresh-1",
            "scope": "read",
        })),
        other => Json(json!({"error": format!("unsupported grant {other}")})),
    }
}

async fn token_failing(
    axum::extract::Form(form): axum::extract::Form<TokenForm>,
) -> (StatusCode, Json<serde_json::Value>) {
    match form.grant_type.as_str() {
        "authorization_code" => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": "server_error",
                "error_description": "temporary outage",
            })),
        ),
        other => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("unsupported grant {other}")})),
        ),
    }
}

async fn spawn_mock_oauth_failing_exchange() -> String {
    let st = MockState::default();
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(well_known))
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token_failing))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    base
}

async fn spawn_mock_oauth() -> String {
    let st = MockState::default();
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(well_known))
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    base
}

// --- App fixture ------------------------------------------------------------

const ALICE: &str = "alice@example.com";
const BOB: &str = "bob@example.com";
const PASSWORD: &str = "password1234";
const SERVER_ID: &str = "srv-oauth";

fn record(base: &str) -> McpServerRecord {
    McpServerRecord {
        id: SERVER_ID.into(),
        slug: "oauth-echo".into(),
        name: "OAuth Echo".into(),
        transport: Transport::StreamableHttp,
        url: Some(base.into()),
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        auth_mode: AuthMode::OAuth2Code,
        auth_config: AuthConfig {
            oauth2: Some(OAuth2Auth {
                client_id: "fmcp-client".into(),
                client_secret: Some("cs-secret".into()),
                scopes: vec!["read".into()],
                authorize_url: None,
                token_url: None,
            }),
            ..Default::default()
        },
        enabled: true,
        created_at: "2026-12-11T00:00:00Z".into(),
        updated_at: "2026-12-11T00:00:00Z".into(),
        verified_at: None,
    }
}

/// Blank-client variant: exercises automatic DCR through the
/// production-wired `AppState` (real `McpServersRepo` backend), not
/// just the `has_client_config_backend` bool.
fn dcr_record(base: &str) -> McpServerRecord {
    let mut rec = record(base);
    rec.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: String::new(),
        client_secret: None,
        scopes: vec!["read".into()],
        authorize_url: None,
        token_url: None,
    });
    rec
}

async fn test_router(base: &str) -> (tempfile::TempDir, axum::Router, AppState) {
    let dir = tempfile::tempdir().unwrap();
    // OAuth flows require public_base_url (it becomes the redirect_uri).
    let cfg =
        Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://127.0.0.1:19090")]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    let hash = fmcp_core::crypto::hash_password(PASSWORD).unwrap();
    store.insert_admin(ALICE, &hash).await.unwrap();
    store.insert_admin(BOB, &hash).await.unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    repo.insert(&record(base)).await.unwrap();
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth)
        .build()
        .unwrap();
    let router = router(state.clone());
    (dir, router, state)
}

async fn login_cookie(router: &axum::Router, email: &str) -> String {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/login")
                .method("POST")
                .header("Content-Type", "application/json")
                .header("host", "127.0.0.1")
                .body(Body::from(
                    json!({ "email": email, "password": PASSWORD }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "login as {email} must succeed"
    );
    let set_cookie = resp.headers().get("set-cookie").unwrap().to_str().unwrap();
    format!(
        "fmcp_session={}",
        set_cookie
            .split(';')
            .next()
            .unwrap()
            .split('=')
            .nth(1)
            .unwrap()
    )
}

fn state_of(authorize_url: &str) -> String {
    authorize_url
        .split('?')
        .nth(1)
        .unwrap_or_default()
        .split('&')
        .find_map(|pair| pair.strip_prefix("state="))
        .expect("authorize URL must carry a state")
        .to_string()
}

#[test]
fn state_of_preserves_url_encoding_for_single_decode_at_callback() {
    let raw_state = state_of("https://provider.example/authorize?state=a%2Bb%25c");
    assert_eq!(raw_state, "a%2Bb%25c");
    assert_eq!(fmcp_core::net::percent_decode_form(&raw_state), "a+b%c");
}

/// POST authorize as `cookie`; returns the minted authorize URL.
async fn authorize_via_api(router: &axum::Router, cookie: &str) -> String {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/mcp-servers/{SERVER_ID}/oauth/authorize"))
                .method("POST")
                .header("Cookie", cookie)
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "authorize must succeed");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    body["authorize_url"]
        .as_str()
        .expect("authorize_url")
        .to_string()
}

async fn authorize_account_via_api(
    router: &axum::Router,
    cookie: &str,
    account_id: &str,
) -> (String, String) {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/mcp-servers/{SERVER_ID}/accounts/{account_id}/oauth/authorize"
                ))
                .method("POST")
                .header("Cookie", cookie)
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "account authorize status");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    (
        body["authorize_url"].as_str().unwrap().to_string(),
        body["account_id"].as_str().unwrap().to_string(),
    )
}

/// GET the global callback; returns (status, body text).
async fn callback(
    router: &axum::Router,
    query: &str,
    cookie: Option<&str>,
) -> (StatusCode, String) {
    let mut req = Request::builder()
        .uri(format!("/api/oauth/callback?{query}"))
        .method("GET");
    req = req.header("host", "127.0.0.1");
    if let Some(cookie) = cookie {
        req = req.header("Cookie", cookie);
    }
    let resp = router
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn authorize_records_caller_as_initiator() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;

    let url = authorize_via_api(&router, &alice_cookie).await;
    assert!(
        state.oauth_flow().has_pending(SERVER_ID).await,
        "pending flow after authorize"
    );
    let pending_admin = state
        .oauth_flow()
        .pending_admin_id(SERVER_ID)
        .await
        .expect("pending OAuth flow stores its initiator");
    let me = state
        .auth
        .session_admin(alice_cookie.strip_prefix("fmcp_session=").unwrap())
        .await
        .unwrap();
    assert_eq!(
        pending_admin, me.id,
        "initiator must be the authenticated caller"
    );
    assert!(url.contains("state="), "authorize URL carries state: {url}");
    // Criterion 6: the account picker rides alongside the existing params.
    for needle in [
        "prompt=select_account",
        "code_challenge_method=S256",
        "redirect_uri=",
        "scope=read",
    ] {
        assert!(
            url.contains(needle),
            "authorize URL missing {needle}: {url}"
        );
    }
}

#[tokio::test]
async fn callback_without_cookie_is_generic_403_and_does_not_burn_flow() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    // No cookie at all.
    let (status, body) =
        callback(&router, &format!("code=mock-code&state={flow_state}"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        body.contains("Forbidden"),
        "generic body expected, got {body}"
    );

    // Garbage cookie.
    let (status, _) = callback(
        &router,
        &format!("code=mock-code&state={flow_state}"),
        Some("fmcp_session=not-a-real-session"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // None of the unauthenticated probes consumed or revealed the flow.
    assert!(
        state.oauth_flow().has_pending(SERVER_ID).await,
        "pending must survive unauthenticated probes"
    );
}

#[tokio::test]
async fn callback_by_wrong_admin_is_403_and_initiator_can_complete() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let bob_cookie = login_cookie(&router, BOB).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    // Bob (valid session, not the initiator) → generic 403, flow survives.
    let (status, body) = callback(
        &router,
        &format!("code=mock-code&state={flow_state}"),
        Some(&bob_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        body.contains("Forbidden"),
        "generic body expected, got {body}"
    );
    assert!(state.oauth_flow().has_pending(SERVER_ID).await);

    // Alice (the initiator) completes → 302 to the UI, flow consumed.
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/oauth/callback?code=mock-code&state={flow_state}"
                ))
                .header("Cookie", &alice_cookie)
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(
        response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok()),
        Some("/workspace/servers?reauth=ok")
    );
    assert!(!state.oauth_flow().has_pending(SERVER_ID).await);
}

async fn test_app(base: &str) -> (tempfile::TempDir, axum::Router, AppState) {
    test_router(base).await
}

#[tokio::test]
async fn callback_with_percent_encoded_state_completes_flow() {
    // Regression (/ship test gap): providers may percent-encode query
    // values; the callback must decode before the state-hash compare.
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    // Percent-encode EVERY byte of the state (%XX form).
    let encoded_state: String = flow_state.bytes().map(|b| format!("%{b:02x}")).collect();
    assert_ne!(encoded_state, flow_state, "encoding must actually differ");
    let (status, body) = callback(
        &router,
        &format!("code=mock%2Dcode&state={encoded_state}"),
        Some(&alice_cookie),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FOUND,
        "percent-encoded state must complete the flow, body: {body}"
    );
    assert!(
        !state.oauth_flow().has_pending(SERVER_ID).await,
        "flow consumed after encoded callback"
    );
}

/// POST the paste-URL completion endpoint as `cookie` with `{url}` body;
/// returns (status, body text).
async fn paste_complete(router: &axum::Router, cookie: &str, url: &str) -> (StatusCode, String) {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/oauth/complete")
                .method("POST")
                .header("Cookie", cookie)
                .header("host", "127.0.0.1")
                .header("Content-Type", "application/json")
                .body(Body::from(json!({ "url": url }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn callback_with_malformed_params_is_generic_failure() {
    // Malformed variants (missing/empty/garbage state) must collapse to
    // the generic failure surface and never burn the flow.
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    for query in [
        "code=mock-code".to_string(),                    // missing state
        "state=".to_string(),                            // empty values
        format!("code=mock-code&state=%zz{flow_state}"), // garbage escape
        format!("code=&state={flow_state}"),             // empty code
    ] {
        let (status, _body) = callback(&router, &query, Some(&alice_cookie)).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "malformed callback must be the generic 403: {query}"
        );
        assert!(
            state.oauth_flow().has_pending(SERVER_ID).await,
            "malformed probe must not burn the flow: {query}"
        );
    }
}

// --- Paste-URL completion (Task 4) ------------------------------------------

#[tokio::test]
async fn paste_complete_succeeds_and_flow_consumed() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let pasted = format!("http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
    assert_eq!(status, StatusCode::OK, "paste complete body: {body}");
    assert!(body.contains("complete"), "body: {body}");
    assert!(!state.oauth_flow().has_pending(SERVER_ID).await);
}

#[tokio::test]
async fn paste_complete_wrong_admin_is_safe_4xx_and_flow_survives() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let bob_cookie = login_cookie(&router, BOB).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let pasted = format!("http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &bob_cookie, &pasted).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(
        body.contains("Authorization expired or invalid"),
        "safe message expected, got {body}"
    );
    assert!(
        state.oauth_flow().has_pending(SERVER_ID).await,
        "wrong-admin paste must not burn the initiator's flow"
    );

    // Alice can still complete afterwards.
    let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(!state.oauth_flow().has_pending(SERVER_ID).await);
}

#[tokio::test]
async fn paste_complete_provider_error_surfaces_code_without_consuming() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let denied =
        format!("http://127.0.0.1:9/api/oauth/callback?error=access_denied&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &denied).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(body.contains("access_denied"), "body: {body}");
    assert!(
        state.oauth_flow().has_pending(SERVER_ID).await,
        "provider-error paste must not consume the flow"
    );

    // A correct retry still completes.
    let good = format!("http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &good).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
}

#[tokio::test]
async fn paste_complete_garbage_is_400() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    for garbage in ["not a url at all", "", "  "] {
        let (status, body) = paste_complete(&router, &alice_cookie, garbage).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "garbage {garbage:?} body: {body}"
        );
    }
    // Raw query string without code/state is also a 400.
    let (status, _) = paste_complete(&router, &alice_cookie, "state=only").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        state.oauth_flow().has_pending(SERVER_ID).await,
        "garbage pastes must not burn the flow"
    );
    let _ = flow_state;
}

/// /ship blocker: authorize must reject records whose auth mode is not
/// `oauth2_code` (the old `oauth2.is_none()` guard was removed without
/// replacement). A stored client on a non-code record must never enter
/// a code flow.
#[tokio::test]
async fn authorize_rejects_non_oauth2_code_records() {
    for mode in [
        AuthMode::None,
        AuthMode::ApiKey,
        AuthMode::OAuth2ClientCredentials,
    ] {
        let base = spawn_mock_oauth().await;
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://127.0.0.1:19090")])
            .unwrap();
        let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
        let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
        let hash = fmcp_core::crypto::hash_password(PASSWORD).unwrap();
        store.insert_admin(ALICE, &hash).await.unwrap();
        let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
        let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
        let mut rec = record(&base);
        rec.auth_mode = mode;
        repo.insert(&rec).await.unwrap();
        let state = AppStateBuilder::new()
            .config(Arc::new(cfg))
            .crypto(crypto)
            .store(store)
            .auth(auth)
            .build()
            .unwrap();
        let router = fmcp_server::router(state.clone());
        let alice_cookie = login_cookie(&router, ALICE).await;

        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/mcp-servers/{SERVER_ID}/oauth/authorize"))
                    .method("POST")
                    .header("Cookie", alice_cookie)
                    .header("host", "127.0.0.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "mode {mode:?} must be rejected with validation_error, not enter a code flow"
        );
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body["error"]["code"].as_str(),
            Some("validation_error"),
            "mode {mode:?} rejection body: {body}"
        );
        assert!(
            !state.oauth_flow().has_pending(SERVER_ID).await,
            "no pending flow for mode {mode:?}"
        );
    }
}

/// /ship test gap L6: disabled completion persists credentials without reconnecting.
#[tokio::test]
async fn paste_complete_disabled_server_consumes_without_reconnect() {
    let base = spawn_mock_oauth().await;
    let dir = tempfile::tempdir().unwrap();
    let cfg =
        Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://127.0.0.1:19090")]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    let hash = fmcp_core::crypto::hash_password(PASSWORD).unwrap();
    store.insert_admin(ALICE, &hash).await.unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    let mut rec = record(&base);
    rec.enabled = false;
    repo.insert(&rec).await.unwrap();
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth)
        .build()
        .unwrap();
    let router = fmcp_server::router(state.clone());
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let pasted = format!("http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
    assert_eq!(status, StatusCode::OK, "disabled completion body: {body}");
    let primary = state
        .accounts_repo()
        .primary_for_server(SERVER_ID)
        .await
        .unwrap()
        .expect("primary account");
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        parsed,
        serde_json::json!({"status": "complete", "account_id": primary.id}),
        "disabled completion body"
    );
    assert!(!state.oauth_flow().has_pending(SERVER_ID).await);
}

/// /ship test gap M2: begin → DCR → persist → complete through the
/// default `AppState` wiring (the store repo as client-config
/// backend). After completion the issued client must be readable
/// back from the record, encrypted at rest.
#[tokio::test]
async fn production_dcr_begin_complete_persists_issued_client() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;

    // Swap the seeded manual-client record for a blank-client one.
    let repo = state.mcp_servers_repo();
    repo.delete(SERVER_ID).await.unwrap();
    repo.insert(&dcr_record(&base)).await.unwrap();

    let url = authorize_via_api(&router, &alice_cookie).await;
    assert!(
        url.contains("client_id=fmcp-client"),
        "DCR-issued client must appear in authorize URL: {url}"
    );
    let flow_state = state_of(&url);
    let pasted = format!("code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "production DCR complete body: {body}"
    );

    let stored = repo.get(SERVER_ID).await.unwrap().expect("record");
    let oauth = stored.auth_config.oauth2.expect("persisted oauth2 block");
    assert_eq!(oauth.client_id, "fmcp-client");
    assert_eq!(oauth.client_secret.as_deref(), Some("cs-secret"));
}

/// Ship#7 recommended fix: integrated DCR-vs-manual race through the
/// production route. An admin saves a manual client (the settings PUT
/// path) while the authorize-time client resolution runs; the client
/// that wins persistence must also be the one in the minted authorize
/// URL (manual always wins, DCR never overwrites it).
#[tokio::test]
async fn manual_settings_save_wins_over_dcr_issued_client() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;

    // Blank-client record: authorize runs DCR against the mock IdP.
    let repo = state.mcp_servers_repo();
    repo.delete(SERVER_ID).await.unwrap();
    repo.insert(&dcr_record(&base)).await.unwrap();

    // Save a manual client through the production settings PUT path.
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/mcp-servers/{SERVER_ID}"))
                .method("PUT")
                .header("Cookie", &alice_cookie)
                .header("host", "127.0.0.1")
                .header("Content-Type", "application/json")
                .body(Body::from(
                    json!({
                        "auth_mode": "oauth2_code",
                        "auth": { "oauth2": {
                            "client_id": "manual-settings-client",
                            "client_secret": "manual-settings-secret",
                            "scopes": ["read"]
                        }}
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "manual save must succeed");

    // Authorize resolves the stored manual client; DCR must not
    // re-register (the mock would re-issue client_id=fmcp-client).
    let url = authorize_via_api(&router, &alice_cookie).await;
    assert!(
        url.contains("client_id=manual-settings-client"),
        "manual client must win and be used in the authorize URL: {url}"
    );
    assert!(
        !url.contains("client_id=fmcp-client"),
        "DCR must not overwrite the manually saved client: {url}"
    );

    let stored = repo.get(SERVER_ID).await.unwrap().expect("record");
    let oauth = stored.auth_config.oauth2.expect("oauth2 block");
    assert_eq!(oauth.client_id, "manual-settings-client");
    assert_eq!(
        oauth.client_secret.as_deref(),
        Some("manual-settings-secret")
    );
}

/// OAuth completion persists its token before reporting a safe apply failure.
#[tokio::test]
async fn paste_complete_apply_failure_keeps_saved_token_and_returns_safe_500() {
    let base = spawn_mock_oauth().await;
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let cfg =
        Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://127.0.0.1:19090")]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(ALICE, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    repo.insert(&record(&base)).await.unwrap();

    let other_crypto = Arc::new(Crypto::resolve(None, other.path()).unwrap());
    let other_store = Store::open(&other.path().join("fmcp.sqlite"))
        .await
        .unwrap();
    let detached_repo = fmcp_store::McpServersRepo::new(other_store.pool().clone(), other_crypto);
    let token_backend = Arc::new(InMemoryBackend::default());
    let oauth = Arc::new(test_support::oauth_flow_from_backend(
        token_backend.clone(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let upstreams = Arc::new(test_support::upstream_manager(
        detached_repo,
        crypto.clone(),
        oauth.clone(),
    ));

    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth)
        .oauth_flow(oauth)
        .upstreams(upstreams)
        .build()
        .unwrap();
    let router = router(state.clone());
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);
    let pasted = format!("code=mock-code&state={flow_state}");

    let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
    let primary = state
        .accounts_repo()
        .primary_for_server(SERVER_ID)
        .await
        .unwrap()
        .expect("primary account");
    let credentials = token_backend.load(&primary.id).await.unwrap();
    assert!(
        credentials.is_some(),
        "OAuth exchange did not persist token: status={status}, body={body}"
    );
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "apply failure body: {body}"
    );
    assert!(
        body.contains("saved_not_applied"),
        "safe apply failure: {body}"
    );
    assert!(
        !body.contains("tok-1") && !body.contains("refresh-1"),
        "token must not leak: {body}"
    );
    let credentials = credentials.expect("saved token");
    assert_eq!(credentials.access_token, "tok-1");
    assert_eq!(credentials.refresh_token.as_deref(), Some("refresh-1"));
}

/// /ship test gap L3: a bare query string pasted whole (no URL) must
/// complete through the route, not just the unit parser.
#[tokio::test]
async fn paste_complete_raw_query_string_succeeds() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let raw = format!("code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &raw).await;
    assert_eq!(status, StatusCode::OK, "raw query paste body: {body}");
    assert!(!state.oauth_flow().has_pending(SERVER_ID).await);
}

/// /ship test gap L1: a GET callback carrying only `?error=` collapses
/// to the generic 403 and never burns the flow.
#[tokio::test]
async fn callback_with_provider_error_is_generic_403() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let (status, body) = callback(
        &router,
        &format!("error=access_denied&state={flow_state}"),
        Some(&alice_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        body.contains("Forbidden"),
        "generic body expected, got {body}"
    );
    assert!(
        state.oauth_flow().has_pending(SERVER_ID).await,
        "provider-error callback must not burn the flow"
    );
}

/// /ship test gap L3: paste without any session cookie is rejected by
/// the extractor (401), never reaching the completion path.
#[tokio::test]
async fn paste_complete_without_cookie_is_rejected() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);
    let pasted = format!("http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={flow_state}");

    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/oauth/complete")
                .method("POST")
                .header("host", "127.0.0.1")
                .header("Content-Type", "application/json")
                .body(Body::from(json!({ "url": pasted }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(
        state.oauth_flow().has_pending(SERVER_ID).await,
        "unauthenticated paste must not burn the flow"
    );
}

#[tokio::test]
async fn old_per_server_callback_route_is_gone() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, _state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;

    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/mcp-servers/{SERVER_ID}/oauth/callback?code=mock-code&state=x"
                ))
                .method("GET")
                .header("Cookie", alice_cookie)
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// Ship#2 B3: the default AppState token backend is the encrypted
/// store repo — after a paste completion through the default wiring
/// the token must be readable back from `oauth_credentials`, so a
/// restart (new state over the same DB) keeps the server authorized.
#[tokio::test]
async fn default_wiring_persists_token_in_store() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let pasted = format!("code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
    assert_eq!(status, StatusCode::OK, "complete body: {body}");

    let creds =
        fmcp_store::OAuthCredentialRepo::new(state.store.pool().clone(), state.crypto.clone())
            .load(SERVER_ID)
            .await
            .unwrap()
            .expect("token persisted in store backend");
    assert_eq!(creds.access_token, "tok-1");
    assert_eq!(creds.refresh_token.as_deref(), Some("refresh-1"));
}

/// Ship#2 test gap: a junk provider `error` pasted through the route
/// must collapse to the generic reason (never echo attacker text)
/// and must not consume the flow.
#[tokio::test]
async fn paste_junk_provider_error_collapses_without_consuming() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    for evil in [
        "evil%0ASet-Cookie%3A%20pwned%3D1",
        "access_denied%20EXTRA",
        "x".repeat(500).as_str(),
    ] {
        let pasted =
            format!("http://127.0.0.1:9/api/oauth/callback?error={evil}&state={flow_state}");
        let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "evil={evil} body: {body}");
        assert!(
            body.contains("authorization failed"),
            "junk error must collapse, got {body}"
        );
        assert!(
            !body.contains("pwned") && !body.contains("EXTRA") && !body.contains(&"x".repeat(40)),
            "attacker text must never echo, got {body}"
        );
        assert!(
            state.oauth_flow().has_pending(SERVER_ID).await,
            "junk provider-error paste must not consume the flow"
        );
    }
}

// --- Ship#3 L3: per-admin completion throttle -----------------------------

/// Invalid callback states are rejected before reserving an expensive
/// token-exchange attempt, so cross-site requests cannot exhaust the
/// initiator's budget for a legitimate callback.
#[tokio::test]
async fn callback_invalid_states_do_not_exhaust_valid_flow_budget() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    for _ in 0..10 {
        let (status, _) = callback(
            &router,
            "code=mock-code&state=attacker-state",
            Some(&alice_cookie),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    assert!(state.oauth_flow().has_pending(SERVER_ID).await);
    let (status, body) = callback(
        &router,
        &format!("code=mock-code&state={flow_state}"),
        Some(&alice_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND, "valid callback body: {body}");
    assert!(!state.oauth_flow().has_pending(SERVER_ID).await);
}

/// The paste endpoint shares the budget: once throttled, a valid
/// paste gets the safe `expired_or_invalid` surface (never success)
/// and the flow survives for the window expiry.
#[tokio::test]
async fn paste_throttle_blocks_after_budget_exhausted() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    for _ in 0..10 {
        let pasted = "http://127.0.0.1:9/api/oauth/callback?code=x&state=wrong";
        let (status, _) = paste_complete(&router, &alice_cookie, pasted).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    let pasted = format!("http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "throttled paste body: {body}"
    );
    assert!(
        body.contains("Authorization expired or invalid"),
        "safe surface expected, got {body}"
    );
    assert!(
        state.oauth_flow().has_pending(SERVER_ID).await,
        "throttled paste must not burn the flow"
    );
}

/// Provider `error=access_denied` for a live flow is a real failure and
/// consumes one attempt; a crafted provider error with no/random state
/// must not drain the initiator's budget.
#[tokio::test]
async fn provider_error_without_live_flow_does_not_consume_budget() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    for _ in 0..20 {
        let denied = "http://127.0.0.1:9/api/oauth/callback?error=access_denied&state=random-state";
        let (status, body) = paste_complete(&router, &alice_cookie, denied).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    }
    let denied = "http://127.0.0.1:9/api/oauth/callback?error=access_denied";
    let (status, _) = paste_complete(&router, &alice_cookie, denied).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Budget untouched: the live flow completes normally.
    let good = format!("http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &good).await;
    assert_eq!(status, StatusCode::OK, "valid paste body: {body}");
    assert!(!state.oauth_flow().has_pending(SERVER_ID).await);
}

/// A provider denial tied to the live flow is charged: repeated denials
/// exhaust the budget, and a much later valid paste is refused until
/// the 60s window expires (here the admin stays throttled).
#[tokio::test]
async fn provider_error_for_live_flow_consumes_budget() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    for _ in 0..10 {
        let denied =
            format!("http://127.0.0.1:9/api/oauth/callback?error=access_denied&state={flow_state}");
        let (status, body) = paste_complete(&router, &alice_cookie, &denied).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    }
    let good = format!("http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &good).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body.contains("Authorization expired or invalid"),
        "body: {body}"
    );
    assert!(state.oauth_flow().has_pending(SERVER_ID).await);
}

/// Transient token exchange failure keeps the paste flow retryable.
#[tokio::test]
async fn paste_transient_exchange_failure_keeps_flow_retryable() {
    let base = spawn_mock_oauth_failing_exchange().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let pasted = format!("http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(
        state.oauth_flow().has_pending(SERVER_ID).await,
        "transient failure must keep the pending flow for retry"
    );

    // A second attempt with the same pasted URL is also a safe 400 and
    // still leaves the flow pending (still transiently failing).
    let (status, _) = paste_complete(&router, &alice_cookie, &pasted).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(state.oauth_flow().has_pending(SERVER_ID).await);
}

/// Concurrent duplicate callbacks with the same live state: exactly one
/// wins the completion; the other gets the generic surface without
/// burning or exposing the flow.
#[tokio::test]
async fn duplicate_concurrent_callbacks_only_one_completes() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let query = format!("code=mock-code&state={flow_state}");
    let (a, b) = tokio::join!(
        callback(&router, &query, Some(&alice_cookie)),
        callback(&router, &query, Some(&alice_cookie))
    );
    let found = [a.0, b.0]
        .iter()
        .filter(|s| **s == StatusCode::FOUND)
        .count();
    assert_eq!(
        found, 1,
        "exactly one callback may complete: a={a:?} b={b:?}"
    );
    let loser = if a.0 == StatusCode::FOUND { b } else { a };
    assert_eq!(loser.0, StatusCode::FORBIDDEN);
    assert!(
        loser.1.contains("Forbidden"),
        "generic loser body: {}",
        loser.1
    );
    assert!(!state.oauth_flow().has_pending(SERVER_ID).await);
}

/// A `saved_not_applied` apply failure after a saved token surfaces to
/// the UI as `?reauth=saved_not_applied` (302), not the generic 403.
#[tokio::test]
async fn callback_saved_not_applied_redirects_with_reauth_signal() {
    let base = spawn_mock_oauth().await;
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let cfg =
        Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://127.0.0.1:19090")]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(ALICE, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    repo.insert(&record(&base)).await.unwrap();

    let other_crypto = Arc::new(Crypto::resolve(None, other.path()).unwrap());
    let other_store = Store::open(&other.path().join("fmcp.sqlite"))
        .await
        .unwrap();
    let detached_repo = fmcp_store::McpServersRepo::new(other_store.pool().clone(), other_crypto);
    let token_backend = Arc::new(InMemoryBackend::default());
    let oauth = Arc::new(test_support::oauth_flow_from_backend(
        token_backend.clone(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let upstreams = Arc::new(test_support::upstream_manager(
        detached_repo,
        crypto.clone(),
        oauth.clone(),
    ));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth)
        .oauth_flow(oauth)
        .upstreams(upstreams)
        .build()
        .unwrap();
    let router = router(state.clone());
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/oauth/callback?code=mock-code&state={flow_state}"
                ))
                .header("Cookie", &alice_cookie)
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(
        response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok()),
        Some("/workspace/servers?reauth=saved_not_applied")
    );
    let primary = state
        .accounts_repo()
        .primary_for_server(SERVER_ID)
        .await
        .unwrap()
        .expect("primary account");
    assert!(
        token_backend.load(&primary.id).await.unwrap().is_some(),
        "token must still be persisted"
    );
}

/// Callback and paste failures share the same per-admin attempt budget.
#[tokio::test]
async fn callback_and_paste_share_throttle_budget() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);

    for _ in 0..10 {
        let (status, _) = paste_complete(&router, &alice_cookie, "code=x&state=wrong").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert!(state.oauth_flow().has_pending(SERVER_ID).await);
    let (status, body) = callback(
        &router,
        &format!("code=mock-code&state={flow_state}"),
        Some(&alice_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "shared budget body: {body}");
    assert!(state.oauth_flow().has_pending(SERVER_ID).await);
}

// --- Disconnect vs pending flow -------------------------------------------

/// Criterion 5: begin an authorize flow, disconnect, then complete with the
/// old state → 4xx, token row stays empty, no pending flow remains.
#[tokio::test]
async fn disconnect_cancels_pending_flow_and_old_state_cannot_complete() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let url = authorize_via_api(&router, &alice_cookie).await;
    let flow_state = state_of(&url);
    assert!(state.oauth_flow().has_pending(SERVER_ID).await);

    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/mcp-servers/{SERVER_ID}/disconnect"))
                .method("POST")
                .header("Cookie", &alice_cookie)
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        !state.oauth_flow().has_pending(SERVER_ID).await,
        "disconnect must cancel the pending flow"
    );

    let pasted = format!("code=mock-code&state={flow_state}");
    let (status, body) = paste_complete(&router, &alice_cookie, &pasted).await;
    assert!(
        status == StatusCode::BAD_REQUEST || status == StatusCode::FORBIDDEN,
        "late callback must be refused, got {status}: {body}"
    );
    let creds =
        fmcp_store::OAuthCredentialRepo::new(state.store.pool().clone(), state.crypto.clone())
            .load(SERVER_ID)
            .await
            .unwrap();
    assert!(creds.is_none(), "token row must stay empty, got {creds:?}");
}

fn oauth2_client(client_id: &str) -> AuthConfig {
    AuthConfig {
        oauth2: Some(OAuth2Auth {
            client_id: client_id.into(),
            client_secret: Some("cs-secret".into()),
            scopes: vec!["read".into()],
            authorize_url: None,
            token_url: None,
        }),
        ..Default::default()
    }
}

/// U9: two accounts of one server authorize concurrently; each flow state
/// names its account and writes only that account's credential row, and
/// reauthorizing an account updates the same account id/handle in place.
#[tokio::test]
async fn per_account_oauth_writes_only_named_account_and_reauthorizes_in_place() {
    let base = spawn_mock_oauth().await;
    let (dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let accounts = state.accounts_repo();
    let primary = accounts
        .primary_for_server(SERVER_ID)
        .await
        .unwrap()
        .expect("primary account");
    let second = accounts
        .insert(&fmcp_store::NewAccount {
            server_id: SERVER_ID.into(),
            name: "Second account".into(),
            email: Some("second@example.com".into()),
            enabled: true,
            auth_config: oauth2_client("client-b"),
            env: BTreeMap::new(),
        })
        .await
        .unwrap();

    // Start flows for both accounts of the same server before completing
    // either: per-account pending entries must coexist.
    let (url_primary, account_primary) =
        authorize_account_via_api(&router, &alice_cookie, &primary.id).await;
    assert_eq!(account_primary, primary.id);
    assert!(
        url_primary.contains("client_id=fmcp-client"),
        "{url_primary}"
    );
    let (url_second, account_second) =
        authorize_account_via_api(&router, &alice_cookie, &second.id).await;
    assert_eq!(account_second, second.id);
    assert!(url_second.contains("client_id=client-b"), "{url_second}");
    let state_primary = state_of(&url_primary);
    let state_second = state_of(&url_second);

    // Complete the second account first.
    let (status, body) = paste_complete(
        &router,
        &alice_cookie,
        &format!("code=mock-code&state={state_second}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "second complete body: {body}");
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["status"], "complete");
    assert_eq!(parsed["account_id"], second.id);

    let creds = fmcp_store::OAuthCredentialRepo::new(
        accounts.pool().clone(),
        Arc::new(Crypto::resolve(None, dir.path()).unwrap()),
    );
    let stored_second = creds.load(&second.id).await.unwrap().expect("second row");
    assert_eq!(stored_second.access_token, "tok-client-b");
    assert!(
        creds.load(&primary.id).await.unwrap().is_none(),
        "completing the second account must not write the primary account"
    );

    // The primary flow is still pending and writes only the primary account.
    let (status, body) = paste_complete(
        &router,
        &alice_cookie,
        &format!("code=mock-code&state={state_primary}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "primary complete body: {body}");
    let stored_primary = creds.load(&primary.id).await.unwrap().expect("primary row");
    assert_eq!(stored_primary.access_token, "tok-1");
    assert_eq!(
        creds.load(&second.id).await.unwrap().unwrap().access_token,
        "tok-client-b",
        "primary completion must not overwrite the second account"
    );

    // Reauthorize the second account in place: same id and handle, only
    // its row changes, no account is created.
    let (url_reauth, account_reauth) =
        authorize_account_via_api(&router, &alice_cookie, &second.id).await;
    assert_eq!(account_reauth, second.id);
    let (status, body) = paste_complete(
        &router,
        &alice_cookie,
        &format!("code=mock-code&state={}", state_of(&url_reauth)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "reauthorize body: {body}");
    let refreshed = accounts
        .get_for_server(SERVER_ID, &second.id)
        .await
        .unwrap()
        .expect("same account id");
    assert_eq!(refreshed.handle, second.handle, "handle stays immutable");
    assert_eq!(refreshed.name, second.name);
    assert_eq!(accounts.list_for_server(SERVER_ID).await.unwrap().len(), 2);
}

/// U9: starting a new flow for one account makes that account's stale state
/// unusable without touching the sibling account's live flow.
#[tokio::test]
async fn per_account_stale_state_fails_without_consuming_other_account_flow() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let accounts = state.accounts_repo();
    let primary = accounts
        .primary_for_server(SERVER_ID)
        .await
        .unwrap()
        .expect("primary account");
    let second = accounts
        .insert(&fmcp_store::NewAccount {
            server_id: SERVER_ID.into(),
            name: "Second account".into(),
            email: None,
            enabled: true,
            auth_config: oauth2_client("client-b"),
            env: BTreeMap::new(),
        })
        .await
        .unwrap();

    let (url_first, _) = authorize_account_via_api(&router, &alice_cookie, &primary.id).await;
    let stale_state = state_of(&url_first);
    let (url_second, _) = authorize_account_via_api(&router, &alice_cookie, &primary.id).await;
    let fresh_state = state_of(&url_second);
    let (url_other, _) = authorize_account_via_api(&router, &alice_cookie, &second.id).await;
    let other_state = state_of(&url_other);

    let (status, _) = paste_complete(
        &router,
        &alice_cookie,
        &format!("code=mock-code&state={stale_state}"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "stale state must fail");
    let (status, body) = paste_complete(
        &router,
        &alice_cookie,
        &format!("code=mock-code&state={fresh_state}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "fresh state completes: {body}");
    let (status, body) = paste_complete(
        &router,
        &alice_cookie,
        &format!("code=mock-code&state={other_state}"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "sibling account flow survives: {body}"
    );
}

/// U9: the server-level authorize route stays compatible by resolving the
/// primary account and returning its account_id.
#[tokio::test]
async fn server_level_authorize_resolves_primary_account() {
    let base = spawn_mock_oauth().await;
    let (_dir, router, state) = test_app(&base).await;
    let alice_cookie = login_cookie(&router, ALICE).await;
    let primary = state
        .accounts_repo()
        .primary_for_server(SERVER_ID)
        .await
        .unwrap()
        .expect("primary account");
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/mcp-servers/{SERVER_ID}/oauth/authorize"))
                .method("POST")
                .header("Cookie", &alice_cookie)
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["account_id"], primary.id);
    assert!(
        body["authorize_url"]
            .as_str()
            .unwrap_or_default()
            .contains("client_id=fmcp-client")
    );
}

/// U16: completing one account's OAuth flow notifies the manager about that
/// account; when that account is missing from the manager's view the saved
/// token still persists and the route returns the safe `saved_not_applied`.
#[tokio::test]
async fn per_account_completion_saved_not_applied_keeps_saved_token() {
    let base = spawn_mock_oauth().await;
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let cfg =
        Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://127.0.0.1:19090")]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(ALICE, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    repo.insert(&record(&base)).await.unwrap();
    let second = fmcp_store::AccountsRepo::new(store.pool().clone(), crypto.clone())
        .insert(&fmcp_store::NewAccount {
            server_id: SERVER_ID.into(),
            name: "Second account".into(),
            email: None,
            enabled: true,
            auth_config: oauth2_client("client-b"),
            env: BTreeMap::new(),
        })
        .await
        .unwrap();

    let other_store = Store::open(&other.path().join("fmcp.sqlite"))
        .await
        .unwrap();
    let detached_repo = fmcp_store::McpServersRepo::new(other_store.pool().clone(), crypto.clone());
    detached_repo.insert(&record(&base)).await.unwrap();
    let token_backend = Arc::new(InMemoryBackend::default());
    let oauth = Arc::new(test_support::oauth_flow_from_backend(
        token_backend.clone(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let upstreams = Arc::new(test_support::upstream_manager(
        detached_repo,
        crypto.clone(),
        oauth.clone(),
    ));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth)
        .oauth_flow(oauth)
        .upstreams(upstreams)
        .build()
        .unwrap();
    let router = router(state);
    let alice_cookie = login_cookie(&router, ALICE).await;
    let (url, account_id) = authorize_account_via_api(&router, &alice_cookie, &second.id).await;
    assert_eq!(account_id, second.id);
    let (status, body) = paste_complete(
        &router,
        &alice_cookie,
        &format!("code=mock-code&state={}", state_of(&url)),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "body: {body}");
    assert!(
        body.contains("saved_not_applied"),
        "safe apply failure: {body}"
    );
    assert!(
        !body.contains("tok-client-b") && !body.contains("refresh-1"),
        "token must not leak: {body}"
    );
    let saved = token_backend
        .load(&second.id)
        .await
        .unwrap()
        .expect("second account token saved");
    assert_eq!(saved.access_token, "tok-client-b");
}
