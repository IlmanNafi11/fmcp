//! OAuth2 (plan 02 task 4): code+PKCE flow persists credentials encrypted,
//! refresh returns a new token without re-auth, client-credentials persists,
//! missing `public_base_url` is a config error.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::{
    Json, Router,
    extract::{Query, State},
    routing::{get, post},
};
use fmcp_core::crypto::Crypto;
use fmcp_mcp::auth::{
    ClientConfigBackend, CredentialBackend as _, OAuthFlow, PendingAuthRegistry,
    select_token_auth_method,
};
use fmcp_mcp::fixture::test_support;
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, OAuth2Auth, Transport};
use fmcp_store::{OAuthCredentialRepo, Store};
use rmcp::transport::auth::AuthorizationMetadata;
use serde::Deserialize;

const PUBLIC_BASE: &str = "http://127.0.0.1:19090";

/// Percent-decode a query value (`%3A` → `:`, etc.); `+` stays literal so
/// an encoded space never appears here (redirect URIs have none).
fn percent_decode_str(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&value[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The `redirect_uri` the provider authorize URL carries, read back the
/// same way `state_of` reads the CSRF state.
fn redirect_uri_of(authorize_url: &str) -> String {
    authorize_url
        .split('?')
        .nth(1)
        .unwrap_or_default()
        .split('&')
        .find_map(|pair| pair.strip_prefix("redirect_uri="))
        .expect("authorize URL must carry a redirect_uri")
        .to_string()
}

/// The CSRF `state` the provider minted, read back from the authorize URL
/// exactly as an IdP redirect would echo it (the public handle no longer
/// carries the raw state).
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

#[derive(Clone, Default)]
struct MockState {
    base: Arc<std::sync::OnceLock<String>>,
    refresh_count: Arc<AtomicUsize>,
    cc_count: Arc<AtomicUsize>,
    /// When true, `/token` answers 302 → `/trap` instead of a token:
    /// proves the OAuth HTTP client never follows redirects
    /// (`redirect(Policy::none())`).
    redirect_token: bool,
    /// When true, `/token` rejects refresh grants with `invalid_grant`
    /// (revoked refresh token) — proves the failure maps to AuthRequired.
    fail_refresh: bool,
    /// When true, `/token` fails authorization_code grants with a
    /// provider 5xx (transient) — proves a transient exchange failure
    /// keeps the pending flow retryable. Toggleable so a test can
    /// recover the provider between attempts.
    fail_code_exchange: Arc<std::sync::atomic::AtomicBool>,
    /// When true, `/token` rejects authorization_code grants with
    /// `invalid_grant` (dead code, terminal).
    reject_code_exchange: bool,
    /// When true, `/.well-known/oauth-authorization-server` (discovery,
    /// the first leg of a refresh) never answers — proves the
    /// cancellation token bounds discovery too.
    hang_discovery: bool,
    /// When set, `/token` parks a refresh grant until the latch is
    /// opened (fence test: refresh in flight while a clear runs).
    refresh_gate: Option<Arc<RefreshGate>>,
    /// When set, discovery advertises this `token_endpoint` instead of
    /// `{base}/token` (SEC-A1): client_secret must never be POSTed there.
    evil_token_endpoint: Option<String>,
    /// When set, discovery advertises this `authorization_endpoint`
    /// instead of `{base}/authorize` (SEC-A1 second half): the browser
    /// redirect carrying client_id/state must never be minted there.
    evil_authorize_endpoint: Option<String>,
    trap_count: Arc<AtomicUsize>,
    /// Hits on `/register` (DCR attempts minted by rmcp's hidden
    /// `register_client` inside `start_authorization`, or by our own
    /// RFC 7591 POST).
    register_count: Arc<AtomicUsize>,
    /// When set, discovery advertises this `registration_endpoint`
    /// instead of `{base}/register` (DCR SSRF trap: Review Focus 1).
    evil_registration_endpoint: Option<String>,
    issuer_override: Option<Option<String>>,
    resource_metadata_url: Option<String>,
    prm_metadata_hits: Arc<AtomicUsize>,
    /// When true, the well-known document omits `registration_endpoint`
    /// entirely (DCR-unsupported provider).
    omit_registration_endpoint: bool,
    /// When set, discovery advertises this `token_endpoint_auth_methods_supported`
    /// instead of the default list.
    auth_methods: Option<Vec<String>>,
    /// When true, `/register` refuses with 400 (provider rejects DCR).
    fail_register: bool,
    /// Last registration request body (M1: proves the auth method sent).
    register_body: Arc<std::sync::Mutex<Option<String>>>,
    /// Artificial `/register` latency so concurrent begins truly overlap.
    register_delay_ms: u64,
    /// Exact response size for DCR body-boundary tests.
    register_body_size: Option<usize>,
    /// When set, `/register` issues this `client_secret` instead of the default.
    register_client_secret: Option<Option<String>>,
    /// When true, `/register` issues an over-long `client_id`.
    register_long_client_id: bool,
    /// When set, `/register` issues this `client_id` verbatim
    /// (field-length boundary pins).
    register_client_id_value: Option<String>,
    /// When true, `/register` answers a body exceeding the cap chunked
    /// without `Content-Length`, pinning the streaming cap.
    register_chunked_padded: bool,
    /// When true, `/token` answers a valid token JSON padded past
    /// the token cap, chunked — the capping transport must refuse
    /// the exchange (ship#3 M1).
    token_oversized_chunked: bool,
    refresh_oversized_chunked: bool,
    metadata_oversized_chunked: bool,
    prm_oversized_chunked: bool,
    /// When true, auth-server well-known 404s and discovery must
    /// fall through to RFC 9728 PRM (probe 401 + header, then doc).
    prm_only: bool,
    /// When true (with `prm_only`), the base probe answers 401 with
    /// NO `WWW-Authenticate` — forcing the well-known PRM candidates.
    prm_no_header: bool,
    /// PRM `authorization_servers` list override (empty-string and
    /// junk candidates exercise the skip branches).
    prm_candidates: Option<Vec<String>>,
    /// Model Canva's redirect policy: `/authorize` accepts only a
    /// loopback `redirect_uri` that is registered for that client — a
    /// non-loopback URI answers 400 `Invalid redirect URI.`, an
    /// unregistered loopback URI answers 500. Registration always
    /// echoes what it was asked for (as the real provider does), so the
    /// mode reproduces "registered and still refused".
    strict_loopback_redirects: bool,
    /// `client_id` → registered `redirect_uris`, filled by `/register`
    /// under `strict_loopback_redirects`.
    registered_redirects: Arc<std::sync::Mutex<BTreeMap<String, Vec<String>>>>,
    /// Clients registered before the flow under test (a stored client
    /// from an earlier release).
    seed_registered: Vec<(String, Vec<String>)>,
    /// Force this status on `/authorize` regardless of the redirect
    /// (403 = bot challenge: a probe that must stay inconclusive).
    authorize_status: Option<u16>,
}

#[derive(Deserialize)]
struct TokenForm {
    grant_type: String,
}

async fn well_known(State(st): State<MockState>, uri: axum::http::Uri) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    if st.prm_only
        && uri.path() != "/as-metadata"
        && uri.path() != "/as/.well-known/oauth-authorization-server"
    {
        return axum::http::StatusCode::NOT_FOUND.into_response();
    }
    if st.hang_discovery {
        std::future::pending::<()>().await;
    }
    let base = st.base.get().expect("base set").clone();
    let token_endpoint = st
        .evil_token_endpoint
        .clone()
        .unwrap_or_else(|| format!("{base}/token"));
    let authorize_endpoint = st
        .evil_authorize_endpoint
        .clone()
        .unwrap_or_else(|| format!("{base}/authorize"));
    let auth_methods = st.auth_methods.clone().unwrap_or_else(|| {
        ["client_secret_post", "client_secret_basic", "none"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    });
    let issuer = st.issuer_override.clone().unwrap_or(Some(base.clone()));
    let mut doc = serde_json::json!({
        "issuer": issuer,
        "authorization_endpoint": authorize_endpoint,
        "token_endpoint": token_endpoint,
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token", "client_credentials"],
        "token_endpoint_auth_methods_supported": auth_methods,
        "scopes_supported": ["read"],
    });
    if st.metadata_oversized_chunked {
        doc["padding"] = serde_json::Value::String("p".repeat(300_000));
        return chunked_json_response(doc);
    }
    if !st.omit_registration_endpoint {
        let registration_endpoint = st
            .evil_registration_endpoint
            .clone()
            .unwrap_or_else(|| format!("{base}/register"));
        doc["registration_endpoint"] = serde_json::Value::String(registration_endpoint);
    }
    Json(doc).into_response()
}

/// RFC 9728 probe target (the server base URL): in `prm_only` mode
/// answers 401 with a `resource_metadata=` parameter pointing at the
/// PRM document (or bare 401 when `prm_no_header`).
async fn prm_probe(State(st): State<MockState>) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    if !st.prm_only {
        return axum::http::StatusCode::OK.into_response();
    }
    let base = st.base.get().expect("base set").clone();
    let mut resp = axum::http::StatusCode::UNAUTHORIZED.into_response();
    if !st.prm_no_header {
        let resource_metadata_url = st
            .resource_metadata_url
            .clone()
            .unwrap_or_else(|| format!("{base}/.well-known/oauth-protected-resource"));
        let value = format!("Bearer resource_metadata=\"{resource_metadata_url}\"");
        resp.headers_mut().insert(
            axum::http::header::WWW_AUTHENTICATE,
            axum::http::HeaderValue::from_str(&value).expect("header value"),
        );
    }
    resp
}

/// RFC 9728 protected-resource metadata document.
async fn prm_doc(state: State<MockState>) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    let State(st) = state;
    st.prm_metadata_hits.fetch_add(1, Ordering::SeqCst);
    if !st.prm_only {
        return well_known(
            State(st),
            axum::http::Uri::from_static("/.well-known/oauth-protected-resource"),
        )
        .await;
    }
    let base = st.base.get().expect("base set").clone();
    // Default candidates: a well-known URL that 404s in prm_only mode
    // (exercises the fetch-and-continue branch), then a bare AS path
    // whose path-prefixed well-known document serves valid metadata.
    if st.prm_oversized_chunked {
        return chunked_json_response(serde_json::json!({
            "resource": format!("{base}/mcp"),
            "authorization_servers": [format!("{base}/as")],
            "padding": "p".repeat(300_000),
        }));
    }
    let candidates = st.prm_candidates.clone().unwrap_or_else(|| {
        vec![
            format!("{base}/.well-known/oauth-authorization-server"),
            format!("{base}/as"),
        ]
    });
    Json(serde_json::json!({
        "resource": format!("{base}/mcp"),
        "authorization_servers": candidates,
    }))
    .into_response()
}

/// Loopback `redirect_uri` forms RFC 8252 §7.3 treats as port-agnostic.
fn is_loopback(uri: &str) -> bool {
    url::Url::parse(uri)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| h == "127.0.0.1" || h == "localhost" || h == "::1")
}

async fn authorize(
    State(st): State<MockState>,
    Query(q): Query<BTreeMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    if let Some(status) = st.authorize_status {
        return axum::http::StatusCode::from_u16(status)
            .unwrap_or(axum::http::StatusCode::FORBIDDEN)
            .into_response();
    }
    let redirect = q
        .get("redirect_uri")
        .cloned()
        .unwrap_or_else(|| format!("{}/cb", st.base.get().unwrap()));
    if st.strict_loopback_redirects {
        if !is_loopback(&redirect) {
            return (axum::http::StatusCode::BAD_REQUEST, "Invalid redirect URI.").into_response();
        }
        let client_id = q.get("client_id").cloned().unwrap_or_default();
        let registered = st
            .registered_redirects
            .lock()
            .unwrap()
            .get(&client_id)
            .cloned()
            .unwrap_or_default();
        let known = registered
            .iter()
            .any(|u| u == &redirect || (is_loopback(u) && is_loopback(&redirect)));
        if !known {
            return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    let state_param = q.get("state").cloned().unwrap_or_default();
    axum::response::Redirect::temporary(&format!("{redirect}?code=mock-code&state={state_param}"))
        .into_response()
}

async fn register(
    State(st): State<MockState>,
    Json(body): Json<serde_json::Value>,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    st.register_count.fetch_add(1, Ordering::SeqCst);
    *st.register_body.lock().unwrap() = Some(body.to_string());
    if st.register_delay_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(st.register_delay_ms)).await;
    }
    if let Some(size) = st.register_body_size {
        return chunked_json_response(padded_registration_body(size));
    }
    if st.register_chunked_padded {
        return chunked_json_response(serde_json::json!({
            "client_id": "fmcp-client",
            "client_secret": opt_secret().unwrap_or_default(),
            "padding": "p".repeat(70_000),
        }));
    }
    if st.fail_register {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_client_metadata",
                "error_description": "registration refused for this test",
            })),
        )
            .into_response();
    }
    let client_id = if let Some(v) = &st.register_client_id_value {
        v.clone()
    } else if st.register_long_client_id {
        "y".repeat(5_000)
    } else {
        "fmcp-client".to_string()
    };
    if st.strict_loopback_redirects {
        let requested: Vec<String> = body
            .get("redirect_uris")
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|u| u.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        st.registered_redirects
            .lock()
            .unwrap()
            .insert(client_id.clone(), requested);
    }
    Json(serde_json::json!({
        "client_id": client_id,
        "client_secret": match &st.register_client_secret {
            Some(secret) => secret.clone(),
            None => opt_secret(),
        },
        "client_name": "FMCP",
        "redirect_uris": [],
    }))
    .into_response()
}

fn padded_registration_body(size: usize) -> serde_json::Value {
    let mut value = serde_json::json!({
        "client_id": "fmcp-client",
        "client_secret": "cs-secret",
        "padding": "",
    });
    let overhead = serde_json::to_vec(&value).expect("serialize body").len();
    let padding_len = size
        .checked_sub(overhead)
        .expect("test response size must fit base object");
    value["padding"] = serde_json::Value::String("p".repeat(padding_len));
    assert_eq!(
        serde_json::to_vec(&value)
            .expect("serialize padded body")
            .len(),
        size
    );
    value
}
/// JSON `Body::from_stream` — axum/hyper serves it chunked with no
/// `Content-Length`, so capped readers must enforce length in their
/// streaming loop, not the header fast-reject.
fn chunked_json_response(value: serde_json::Value) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    let bytes = serde_json::to_vec(&value).expect("json body");
    let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = bytes
        .chunks(8192)
        .map(|c| Ok(bytes::Bytes::copy_from_slice(c)))
        .collect();
    let stream = futures_util::stream::iter(chunks);
    axum::body::Body::from_stream(stream).into_response()
}

fn opt_secret() -> Option<String> {
    Some("cs-secret".to_string())
}

/// Build a mock state advertising exactly these token auth methods.
fn mock_with_methods(methods: &[&str]) -> MockState {
    MockState {
        auth_methods: Some(methods.iter().map(|s| s.to_string()).collect()),
        ..MockState::default()
    }
}

async fn trap(State(st): State<MockState>) -> Json<serde_json::Value> {
    st.trap_count.fetch_add(1, Ordering::SeqCst);
    Json(serde_json::json!({
        "access_token": "cc-tok-trap",
        "token_type": "Bearer",
        "expires_in": 3600u64,
        "scope": "read",
    }))
}

async fn token(
    State(st): State<MockState>,
    axum::extract::Form(form): axum::extract::Form<TokenForm>,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    if st.fail_code_exchange.load(Ordering::SeqCst) && form.grant_type == "authorization_code" {
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": "server_error",
                "error_description": "temporary outage",
            })),
        )
            .into_response();
    }
    if st.redirect_token {
        let base = st.base.get().expect("base set").clone();
        return axum::response::Redirect::temporary(&format!("{base}/trap")).into_response();
    }
    if st.token_oversized_chunked
        || (st.refresh_oversized_chunked && form.grant_type == "refresh_token")
    {
        return chunked_json_response(serde_json::json!({
            "access_token": "tok-oversized",
            "token_type": "Bearer",
            "expires_in": 3600u64,
            "refresh_token": "refresh-oversized",
            "padding": "p".repeat(300_000),
        }));
    }
    if st.reject_code_exchange && form.grant_type == "authorization_code" {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_grant",
                "error_description": "authorization code expired",
            })),
        )
            .into_response();
    }
    if form.grant_type == "refresh_token"
        && let Some(gate) = &st.refresh_gate
    {
        gate.hits.fetch_add(1, Ordering::SeqCst);
        gate.open.notified().await;
    }
    if st.fail_refresh && form.grant_type == "refresh_token" {
        st.refresh_count.fetch_add(1, Ordering::SeqCst);
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_grant",
                "error_description": "refresh token revoked",
            })),
        )
            .into_response();
    }
    Json(match form.grant_type.as_str() {
        "authorization_code" => serde_json::json!({
            "access_token": "tok-1",
            "token_type": "Bearer",
            "expires_in": 3600u64,
            "refresh_token": "refresh-1",
            "scope": "read",
        }),
        "refresh_token" => {
            st.refresh_count.fetch_add(1, Ordering::SeqCst);
            serde_json::json!({
                "access_token": "tok-2",
                "token_type": "Bearer",
                "expires_in": 3600u64,
                "refresh_token": "refresh-2",
                "scope": "read",
            })
        }
        "client_credentials" => {
            st.cc_count.fetch_add(1, Ordering::SeqCst);
            serde_json::json!({
                "access_token": "cc-tok-1",
                "token_type": "Bearer",
                "expires_in": 3600u64,
                "scope": "read",
            })
        }
        other => serde_json::json!({"error": format!("unsupported grant {other}")}),
    })
    .into_response()
}

async fn spawn_mock_oauth() -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let st = MockState::default();
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(prm_doc))
        .route("/mcp", get(prm_probe))
        .route("/as-metadata", get(well_known))
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token))
        .route("/trap", post(trap).get(trap))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, st.refresh_count.clone(), st.cc_count.clone())
}

/// Latch for [`spawn_mock_oauth_gated_refresh`]: `hits` counts refresh
/// grants that reached it, `open` releases them.
#[derive(Default)]
struct RefreshGate {
    hits: AtomicUsize,
    open: tokio::sync::Notify,
}

impl RefreshGate {
    fn release(&self) {
        self.open.notify_waiters();
        self.open.notify_one();
    }
}

/// Like [`spawn_mock_oauth`] but `/token` parks refresh grants until
/// the returned latch is opened.
async fn spawn_mock_oauth_gated_refresh() -> (String, Arc<RefreshGate>) {
    let gate = Arc::new(RefreshGate::default());
    let st = MockState {
        refresh_gate: Some(gate.clone()),
        ..MockState::default()
    };
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(prm_doc))
        .route("/mcp", get(prm_probe))
        .route("/as-metadata", get(well_known))
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token))
        .route("/trap", post(trap).get(trap))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, gate)
}

/// Like [`spawn_mock_oauth`] but `/token` answers 302 → `/trap`.
/// Returns (base, trap hits). The trap would happily return a token,
/// so a followed redirect is caught by the counter, not just by error.
async fn spawn_mock_oauth_redirecting_token() -> (String, Arc<AtomicUsize>) {
    let st = MockState {
        redirect_token: true,
        ..MockState::default()
    };
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(prm_doc))
        .route("/mcp", get(prm_probe))
        .route("/as-metadata", get(well_known))
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token))
        .route("/trap", post(trap).get(trap))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, st.trap_count.clone())
}

/// Like [`spawn_mock_oauth`] but the discovery document never
/// answers, so a refresh can only finish via its cancellation token.
async fn spawn_mock_oauth_hang_discovery() -> String {
    let st = MockState {
        hang_discovery: true,
        ..MockState::default()
    };
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(prm_doc))
        .route("/mcp", get(prm_probe))
        .route("/as-metadata", get(well_known))
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token))
        .route("/trap", post(trap).get(trap))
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

/// Like [`spawn_mock_oauth`] but refresh grants answer `invalid_grant`.
/// Returns (base, refresh hits).
async fn spawn_mock_oauth_fail_refresh() -> (String, Arc<AtomicUsize>) {
    let st = MockState {
        fail_refresh: true,
        ..MockState::default()
    };
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(prm_doc))
        .route("/mcp", get(prm_probe))
        .route("/as-metadata", get(well_known))
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token))
        .route("/trap", post(trap).get(trap))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, st.refresh_count.clone())
}

fn record(url: &str, mode: AuthMode) -> McpServerRecord {
    McpServerRecord {
        id: "srv-oauth".into(),
        slug: "oauth-echo".into(),
        name: "OAuth Echo".into(),
        transport: Transport::StreamableHttp,
        url: Some(url.into()),
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        auth_mode: mode,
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
        created_at: "2026-12-09T00:00:00Z".into(),
        updated_at: "2026-12-09T00:00:00Z".into(),
        verified_at: None,
    }
}

/// DCR variant of [`spawn_mock_oauth`]: returns (base, register hits).
/// `register_count` lets tests prove the manual path never registers, the
/// DCR path registers exactly once, and rmcp's hidden
/// `start_authorization` registration is gone.
async fn spawn_mock_oauth_dcr(st: MockState) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let register_count = st.register_count.clone();
    let trap_count = st.trap_count.clone();
    for (client_id, uris) in &st.seed_registered {
        st.registered_redirects
            .lock()
            .unwrap()
            .insert(client_id.clone(), uris.clone());
    }
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(prm_doc))
        .route("/mcp", get(prm_probe))
        .route("/as-metadata", get(well_known))
        .route(
            "/as/.well-known/oauth-authorization-server",
            get(well_known),
        )
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token))
        .route("/trap", post(trap).get(trap))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, register_count, trap_count)
}

/// In-memory fake `ClientConfigBackend`: proves DCR persistence ordering
/// (saved before the authorize URL is returned) without a store.
#[derive(Clone, Default)]
struct FakeClientConfigs {
    inner: Arc<std::sync::Mutex<BTreeMap<String, OAuth2Auth>>>,
    save_winner: Arc<std::sync::Mutex<Option<OAuth2Auth>>>,
    fail_load: bool,
    fail_save: bool,
}

impl FakeClientConfigs {
    fn stored(&self, server_id: &str) -> Option<OAuth2Auth> {
        self.inner.lock().unwrap().get(server_id).cloned()
    }
}

#[async_trait::async_trait]
impl ClientConfigBackend for FakeClientConfigs {
    async fn load_oauth2(
        &self,
        server_id: &str,
    ) -> Result<Option<OAuth2Auth>, fmcp_mcp::error::UpstreamError> {
        if self.fail_load {
            return Err(fmcp_mcp::error::UpstreamError::Config(
                "fake load failure".into(),
            ));
        }
        Ok(self.stored(server_id))
    }

    async fn save_oauth2(
        &self,
        server_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, fmcp_mcp::error::UpstreamError> {
        if self.fail_save {
            return Err(fmcp_mcp::error::UpstreamError::Config(
                "fake save failure".into(),
            ));
        }
        let winner = self.save_winner.lock().unwrap().take();
        let stored = winner.unwrap_or_else(|| oauth.clone());
        self.inner
            .lock()
            .unwrap()
            .insert(server_id.to_string(), stored.clone());
        Ok(stored)
    }

    async fn replace_oauth2(
        &self,
        server_id: &str,
        expected_client_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, fmcp_mcp::error::UpstreamError> {
        let mut inner = self.inner.lock().unwrap();
        if inner.get(server_id).map(|o| o.client_id.as_str()) != Some(expected_client_id) {
            return Err(fmcp_mcp::error::UpstreamError::Config(
                "fake: stored client changed".into(),
            ));
        }
        inner.insert(server_id.to_string(), oauth.clone());
        Ok(oauth.clone())
    }
}

/// Record shape for DCR tests: oauth2 block present, `client_id` empty,
/// scopes empty — the DCR-eligible shape seeded catalog rows carry.
fn dcr_record(url: &str) -> McpServerRecord {
    let mut rec = record(url, AuthMode::OAuth2Code);
    rec.auth_config.oauth2 = Some(OAuth2Auth {
        client_id: String::new(),
        client_secret: None,
        scopes: vec![],
        authorize_url: None,
        token_url: None,
    });
    rec
}

fn oauth_flow_with_client_configs(
    repo: OAuthCredentialRepo,
    client_configs: Option<Arc<dyn ClientConfigBackend>>,
) -> OAuthFlow {
    OAuthFlow::try_with_allowlist(
        Arc::new(repo),
        client_configs,
        PendingAuthRegistry::new(),
        Some(PUBLIC_BASE.into()),
        Vec::new(),
    )
    .unwrap()
}

async fn setup(public_base: Option<String>) -> (tempfile::TempDir, OAuthCredentialRepo, OAuthFlow) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("test.db")).await.unwrap();
    // oauth_credentials FK-references the server's primary account.
    sqlx::query(
        "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, auth_mode, enabled, created_at, updated_at) \
         VALUES ('srv-oauth','oauth-echo','OAuth Echo','streamable_http',NULL,NULL,'[]','oauth2_code',1,'2026-12-09T00:00:00Z','2026-12-09T00:00:00Z')",
    )
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO mcp_server_accounts \
         (id, server_id, name, handle, is_primary, email, enabled, auth_config_enc, env_enc, created_at, updated_at) \
         VALUES ('acct-oauth', 'srv-oauth', 'OAuth Echo', 'acctoau', 1, NULL, 1, '', '', \
         '2026-12-09T00:00:00Z', '2026-12-09T00:00:00Z')",
    )
    .execute(store.pool())
    .await
    .unwrap();
    let repo = OAuthCredentialRepo::new(
        store.pool().clone(),
        Arc::new(Crypto::from_raw_key([9u8; 32])),
    );
    let flow = test_support::oauth_flow(repo.clone(), PendingAuthRegistry::new(), public_base);
    (dir, repo, flow)
}

#[tokio::test]
async fn begin_without_client_id_registers_persists_and_uses_issued_client() {
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(MockState::default()).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
    let rec = dcr_record(&base);

    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert!(
        pending.authorize_url.contains("client_id=fmcp-client"),
        "DCR-issued client_id missing: {}",
        pending.authorize_url
    );
    assert!(
        !pending.authorize_url.contains("client_id=mcp-client"),
        "rmcp fallback client must never surface: {}",
        pending.authorize_url
    );
    assert_eq!(
        percent_decode_str(&redirect_uri_of(&pending.authorize_url)),
        format!("{PUBLIC_BASE}/api/oauth/callback"),
        "authorize URL must carry the global redirect_uri"
    );
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        1,
        "exactly one DCR POST"
    );
    let stored = configs
        .stored("srv-oauth")
        .expect("DCR client persisted before authorize URL returned");
    assert_eq!(stored.client_id, "fmcp-client");
    assert_eq!(stored.client_secret.as_deref(), Some("cs-secret"));
}

#[tokio::test]
async fn begin_with_stored_client_id_skips_dcr() {
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(MockState::default()).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
    let rec = record(&base, AuthMode::OAuth2Code);

    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert!(
        pending.authorize_url.contains("client_id=fmcp-client"),
        "manual client_id missing: {}",
        pending.authorize_url
    );
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        0,
        "manual path must never register (rmcp hidden DCR included)"
    );
    assert!(
        configs.stored("srv-oauth").is_none(),
        "manual path must not persist anything"
    );
}

#[tokio::test]
async fn begin_without_registration_endpoint_is_actionable() {
    let st = MockState {
        omit_registration_endpoint: true,
        ..MockState::default()
    };
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));

    let err = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(
        err.detail()
            .contains("enter a Client ID in server settings"),
        "actionable remedy missing: {}",
        err.detail()
    );
    assert_eq!(register_count.load(Ordering::SeqCst), 0);
    assert!(configs.stored("srv-oauth").is_none());
}

#[tokio::test]
async fn begin_dcr_refused_is_actionable_without_provider_body() {
    let st = MockState {
        fail_register: true,
        ..MockState::default()
    };
    let (base, _register, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(FakeClientConfigs::default())));

    let err = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(
        err.detail()
            .contains("enter a Client ID in server settings"),
        "actionable remedy missing: {}",
        err.detail()
    );
    assert!(
        !err.detail().contains("registration refused for this test"),
        "provider error body must never surface: {}",
        err.detail()
    );
}

#[tokio::test]
async fn begin_dcr_without_client_config_backend_is_actionable() {
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(MockState::default()).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let flow = oauth_flow_with_client_configs(repo, None);

    let err = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(
        err.detail()
            .contains("enter a Client ID in server settings"),
        "actionable remedy missing: {}",
        err.detail()
    );
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        0,
        "never register a throwaway client we cannot persist"
    );
}

#[test]
fn token_auth_method_selection() {
    use rmcp::transport::auth::AuthorizationMetadata;
    use std::collections::HashMap;
    let md = |extra: serde_json::Value| AuthorizationMetadata {
        authorization_endpoint: "http://127.0.0.1/authorize".into(),
        token_endpoint: "http://127.0.0.1/token".into(),
        registration_endpoint: None,
        issuer: None,
        jwks_uri: None,
        scopes_supported: None,
        additional_fields: serde_json::from_value(extra).unwrap_or_else(|_| HashMap::new()),
    };
    // Absent field → "none" (RFC 7591 default).
    assert_eq!(
        select_token_auth_method(&md(serde_json::json!({}))),
        Some("none")
    );
    // Advertises none → "none".
    assert_eq!(
        select_token_auth_method(&md(serde_json::json!({
            "token_endpoint_auth_methods_supported": ["client_secret_post", "none"]
        }))),
        Some("none")
    );
    // No none, but client_secret_basic → "client_secret_basic".
    assert_eq!(
        select_token_auth_method(&md(serde_json::json!({
            "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic"]
        }))),
        Some("client_secret_basic")
    );
    // Only client_secret_post → unsupported.
    assert_eq!(
        select_token_auth_method(&md(serde_json::json!({
            "token_endpoint_auth_methods_supported": ["client_secret_post"]
        }))),
        None
    );
}

#[tokio::test]
async fn dcr_refuses_registration_when_issuer_is_missing_or_invalid() {
    for issuer_override in [Some(None), Some(Some("not-a-valid-issuer".into()))] {
        let st = MockState {
            issuer_override,
            ..MockState::default()
        };
        let (base, register_count, _trap) = spawn_mock_oauth_dcr(st).await;
        let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
        let flow =
            oauth_flow_with_client_configs(repo, Some(Arc::new(FakeClientConfigs::default())));
        let err = flow
            .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
            .await
            .unwrap_err();
        assert!(matches!(err, fmcp_mcp::error::UpstreamError::Config(_)));
        assert_eq!(register_count.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn resource_metadata_url_policy_rejects_private_header_targets() {
    let private = url::Url::parse("http://169.254.169.254/latest/meta-data").unwrap();
    let public = url::Url::parse("https://as.example/prm").unwrap();
    let allow_cidrs = vec![];
    assert!(fmcp_core::net::validate_endpoint_url(private.as_str(), &allow_cidrs).is_err());
    assert!(fmcp_core::net::validate_endpoint_url(public.as_str(), &allow_cidrs).is_ok());
}

#[tokio::test]
async fn prm_resource_metadata_header_private_target_is_refused() {
    let prm_metadata_hits = Arc::new(AtomicUsize::new(0));
    let st = MockState {
        prm_only: true,
        resource_metadata_url: Some("http://169.254.169.254/latest/meta-data".into()),
        prm_metadata_hits: prm_metadata_hits.clone(),
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&format!("{base}/mcp"), AuthMode::OAuth2Code);
    flow.begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .expect("discovery should fall back after refusing the private header URL");
    assert_eq!(
        prm_metadata_hits.load(Ordering::SeqCst),
        2,
        "only the base and local well-known PRM documents should be fetched"
    );
}

#[tokio::test]
async fn registration_endpoint_on_other_public_origin_is_refused() {
    let st = MockState {
        evil_registration_endpoint: Some("https://other.example/register".into()),
        ..MockState::default()
    };
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(FakeClientConfigs::default())));
    let err = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_mcp::error::UpstreamError::Config(_)));
    assert_eq!(register_count.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn registration_endpoint_on_metadata_host_is_never_posted() {
    let st = MockState {
        evil_registration_endpoint: Some("http://169.254.169.254/register".into()),
        ..MockState::default()
    };
    let (base, register_count, trap_count) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(FakeClientConfigs::default())));

    let err = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(
        err.detail()
            .contains("enter a Client ID in server settings")
            || err.detail().contains("registration endpoint"),
        "rejection must be described without echoing the host: {}",
        err.detail()
    );
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        0,
        "no POST to any /register"
    );
    assert_eq!(
        trap_count.load(Ordering::SeqCst),
        0,
        "metadata host never touched"
    );
}

// ---------------------------------------------------------------------------
// DCR support — new flow tests

#[tokio::test]
async fn code_flow_persists_credentials_and_refreshes() {
    let (base, refresh_count, _cc) = spawn_mock_oauth().await;
    let (_dir, repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);

    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert!(
        pending.authorize_url.contains("code_challenge_method=S256"),
        "pkce missing: {}",
        pending.authorize_url
    );
    assert!(
        pending.authorize_url.contains("prompt=select_account"),
        "authorize must ask the IdP for its account picker: {}",
        pending.authorize_url
    );
    let state = state_of(&pending.authorize_url);
    assert!(!state.is_empty(), "csrf/state required");
    assert_eq!(pending.admin_id, "admin-1");
    assert!(
        pending.authorize_url.contains("client_id=fmcp-client"),
        "client_id missing: {}",
        pending.authorize_url
    );

    flow.complete_code_flow_by_state(&pending.admin_id, "mock-code", &state)
        .await
        .unwrap();

    let stored = repo.load("srv-oauth").await.unwrap().expect("persisted");
    assert_eq!(stored.access_token, "tok-1");
    assert_eq!(stored.refresh_token.as_deref(), Some("refresh-1"));

    // Force expiry in DB, then get_valid_token must refresh without re-auth.
    let mut expired = stored.clone();
    expired.expires_at = "2000-01-01T00:00:00Z".into();
    repo.save("srv-oauth", &expired).await.unwrap();

    let fresh = flow
        .get_valid_token_ct(&rec, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(fresh, "tok-2");
    assert_eq!(refresh_count.load(Ordering::SeqCst), 1);
    let after = repo.load("srv-oauth").await.unwrap().unwrap();
    assert_eq!(after.access_token, "tok-2");
}

#[tokio::test]
async fn client_credentials_persists() {
    let (base, _refresh, cc_count) = spawn_mock_oauth().await;
    let (_dir, repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2ClientCredentials);

    flow.client_credentials(&rec).await.unwrap();
    assert_eq!(cc_count.load(Ordering::SeqCst), 1);
    let stored = repo.load("srv-oauth").await.unwrap().expect("persisted");
    assert_eq!(stored.access_token, "cc-tok-1");
    assert_eq!(stored.refresh_token, None);
    assert_eq!(
        flow.get_valid_token_ct(&rec, &tokio_util::sync::CancellationToken::new())
            .await
            .unwrap(),
        "cc-tok-1"
    );
}

#[tokio::test]
async fn missing_public_base_url_is_config_error() {
    let (_dir, _repo, flow) = setup(None).await;
    let rec = record("http://127.0.0.1:1/mcp", AuthMode::OAuth2Code);
    let err = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_mcp::error::UpstreamError::Config(_)));
    assert!(err.detail().contains("public_base_url"));
}

#[tokio::test]
async fn get_valid_token_without_credentials_is_auth_required() {
    let (_dir, _repo, flow) = setup(None).await;
    let rec = record("http://127.0.0.1:1/mcp", AuthMode::OAuth2Code);
    let err = flow
        .get_valid_token_ct(&rec, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));
}

#[tokio::test]
async fn expired_token_without_refresh_token_is_auth_required() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2ClientCredentials);
    // Client-credentials grant issues no refresh token; force expiry.
    let mut creds = fmcp_mcp::types::StoredCredentials {
        client_id: "fmcp-client".into(),
        client_secret: Some("cs-secret".into()),
        access_token: "cc-expired".into(),
        refresh_token: None,
        expires_at: "2000-01-01T00:00:00Z".into(),
        scope: None,
        token_type: Some("Bearer".into()),
    };
    repo.save("srv-oauth", &creds).await.unwrap();

    // rmcp's refresh errors with TokenRefreshFailed when no refresh token
    // is stored; it must map to AuthRequired (a token problem, not a
    // protocol problem), never leaking internals.
    let err = flow
        .get_valid_token_ct(&rec, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));

    // Refresh with a refresh token but a mock that rejects unknown tokens
    // (the mock returns success for any refresh) — instead assert the
    // success path returns the mock's refreshed token.
    creds.refresh_token = Some("refresh-1".into());
    repo.save("srv-oauth", &creds).await.unwrap();
    let fresh = flow
        .refresh_ct(&rec, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(fresh, "tok-2");
}

/// I-4a: a revoked refresh token (`invalid_grant` from the token
/// endpoint) maps to `AuthRequired` — never Protocol — and the stored
/// credentials stay untouched (no half-written token).
#[tokio::test]
async fn cancelled_ct_bounds_refresh_discovery() {
    // Expired token + hanging discovery: without the token the
    // refresh would run to the HTTP client's own timeout in the
    // background; with it, cancellation returns promptly as
    // retryable Unavailable — a probe deadline must never read as
    // an auth failure nor leak a detached refresh.
    let base = spawn_mock_oauth_hang_discovery().await;
    let (_dir, repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let creds = fmcp_mcp::types::StoredCredentials {
        client_id: "fmcp-client".into(),
        client_secret: Some("cs-secret".into()),
        access_token: "tok-expired".into(),
        refresh_token: Some("refresh-1".into()),
        expires_at: "2000-01-01T00:00:00Z".into(),
        scope: Some("read".into()),
        token_type: Some("Bearer".into()),
    };
    repo.save("srv-oauth", &creds).await.unwrap();
    let ct = tokio_util::sync::CancellationToken::new();
    let canceller = ct.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        canceller.cancel();
    });
    let t0 = std::time::Instant::now();
    let err = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        flow.get_valid_token_ct(&rec, &ct),
    )
    .await
    .expect("cancellation must bound the refresh, not hang")
    .unwrap_err();
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(4),
        "refresh held open {:?}",
        t0.elapsed()
    );
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Unavailable(_)),
        "cancelled refresh is retryable Unavailable, got {err:?}"
    );
}

#[tokio::test]
async fn refresh_invalid_grant_is_auth_required_and_keeps_stored() {
    let (base, refresh_count) = spawn_mock_oauth_fail_refresh().await;
    let (_dir, repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let creds = fmcp_mcp::types::StoredCredentials {
        client_id: "fmcp-client".into(),
        client_secret: Some("cs-secret".into()),
        access_token: "tok-dead".into(),
        refresh_token: Some("refresh-revoked".into()),
        expires_at: "2000-01-01T00:00:00Z".into(),
        scope: Some("read".into()),
        token_type: Some("Bearer".into()),
    };
    repo.save("srv-oauth", &creds).await.unwrap();

    let err = flow
        .get_valid_token_ct(&rec, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::AuthRequired(_)),
        "invalid_grant must map to AuthRequired, got {err:?}"
    );
    assert_eq!(
        refresh_count.load(Ordering::SeqCst),
        1,
        "exactly one refresh attempt"
    );
    let after = repo.load("srv-oauth").await.unwrap().expect("still stored");
    assert_eq!(
        after.access_token, "tok-dead",
        "failed refresh must not overwrite"
    );
    assert_eq!(after.refresh_token.as_deref(), Some("refresh-revoked"));
}

/// Ship#3: ciphertext-at-rest pin formerly proven through the deleted
/// rmcp adapter — now via the typed `CredentialBackend` directly:
/// plaintext tokens must never appear in the stored column.
#[tokio::test]
async fn credential_repo_ciphertext_hides_tokens() {
    let (_dir, repo, _flow) = setup(None).await;
    let creds = fmcp_mcp::types::StoredCredentials {
        client_id: "fmcp-client".into(),
        client_secret: Some("cs-secret".into()),
        access_token: "tok-secret-123".into(),
        refresh_token: Some("refresh-secret".into()),
        expires_at: "2999-01-01T00:00:00Z".into(),
        scope: Some("read write".into()),
        token_type: Some("Bearer".into()),
    };
    repo.save("srv-oauth", &creds).await.unwrap();
    let loaded = repo.load("srv-oauth").await.unwrap().expect("stored");
    assert_eq!(loaded.access_token, "tok-secret-123");
    assert_eq!(loaded.scope.as_deref(), Some("read write"));
    assert!(!loaded.is_expired("2026-12-09T00:00:00Z"));

    let row: String = sqlx::query_scalar(
        "SELECT credentials_enc FROM oauth_credentials \
         WHERE account_id = 'acct-oauth'",
    )
    .fetch_one(repo.pool())
    .await
    .unwrap();
    assert!(!row.contains("tok-secret-123"), "plaintext leaked: {row}");
    assert!(!row.contains("refresh-secret"));
    assert!(!row.contains("cs-secret"));

    repo.clear("srv-oauth").await.unwrap();
    assert!(repo.load("srv-oauth").await.unwrap().is_none());
}

#[tokio::test]
async fn in_memory_backend_roundtrip() {
    use fmcp_mcp::auth::InMemoryBackend;
    let backend = InMemoryBackend::default();
    let creds = fmcp_mcp::types::StoredCredentials {
        client_id: "c".into(),
        client_secret: None,
        access_token: "t".into(),
        refresh_token: None,
        expires_at: "2999-01-01T00:00:00Z".into(),
        scope: None,
        token_type: None,
    };
    assert!(backend.load("s").await.unwrap().is_none());
    backend.save("s", &creds).await.unwrap();
    assert_eq!(backend.load("s").await.unwrap().as_ref(), Some(&creds));
    backend.clear("s").await.unwrap();
    assert!(backend.load("s").await.unwrap().is_none());
}

#[tokio::test]
async fn complete_code_flow_without_pending_is_auth_required() {
    let (_dir, _repo, flow) = setup(None).await;
    let pending = fmcp_mcp::auth::PendingAuth {
        authorize_url: "http://x/authorize".into(),
        admin_id: "admin-1".into(),
    };
    let err = flow
        .complete_code_flow_by_state(&pending.admin_id, "code", "state-1")
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));
}

#[tokio::test]
async fn empty_state_never_completes_a_flow() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();

    let err = flow
        .complete_code_flow_by_state(&pending.admin_id, "mock-code", "")
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::AuthRequired(_)),
        "empty state must be a mismatch, got {err:?}"
    );
    assert!(
        flow.has_pending("srv-oauth").await,
        "pending must survive an empty-state attempt"
    );
}
#[tokio::test]
async fn wrong_state_keeps_pending_and_correct_retry_succeeds() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();

    assert!(
        pending.authorize_url.contains("code_challenge_method=S256"),
        "{}",
        pending.authorize_url
    );
    assert!(pending.authorize_url.contains("client_id=fmcp-client"));
    assert!(!state_of(&pending.authorize_url).is_empty());

    // Wrong state: rejected, pending survives.
    let err = flow
        .complete_code_flow_by_state(&pending.admin_id, "mock-code", "wrong-state")
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));
    assert!(
        flow.has_pending("srv-oauth").await,
        "pending must survive a state mismatch"
    );

    // Correct retry succeeds on the same pending flow.
    flow.complete_code_flow_by_state(
        &pending.admin_id,
        "mock-code",
        &state_of(&pending.authorize_url),
    )
    .await
    .unwrap();
    assert!(!flow.has_pending("srv-oauth").await);
}

#[test]
fn pending_auth_debug_redacts_state_and_challenge() {
    // The authorize URL carries the raw CSRF state + PKCE challenge;
    // `{:?}` output (logs, panic messages) must never contain them.
    let pending = fmcp_mcp::auth::PendingAuth {
        authorize_url: "https://idp.example.com/oauth/authorize?state=SECRETSTATE&code_challenge=SECRETCHALLENGE&client_id=x".into(),
        admin_id: "admin-1".into(),
    };
    let dbg = format!("{pending:?}");
    assert!(!dbg.contains("SECRETSTATE"), "state leaked in Debug: {dbg}");
    assert!(
        !dbg.contains("SECRETCHALLENGE"),
        "challenge leaked in Debug: {dbg}"
    );
    assert!(
        dbg.contains("idp.example.com"),
        "provider origin should stay identifiable: {dbg}"
    );
    assert!(dbg.contains("admin-1"), "admin id stays visible: {dbg}");
}

#[tokio::test]
async fn token_endpoint_redirect_is_never_followed() {
    // The OAuth HTTP client is built with redirect(Policy::none()): a
    // token endpoint answering 302 must fail the exchange WITHOUT the
    // redirect target ever being contacted (an open-redirect/token
    // smuggling vector otherwise).
    let (base, trap_count) = spawn_mock_oauth_redirecting_token().await;
    let (_dir, repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2ClientCredentials);

    let err = flow
        .client_credentials(&rec)
        .await
        .expect_err("302 from token endpoint must fail, not be followed");
    assert!(
        trap_count.load(Ordering::SeqCst) == 0,
        "redirect target must never be contacted (err: {err})"
    );
    assert!(
        repo.load("srv-oauth").await.unwrap().is_none(),
        "no credentials may be persisted from a redirected exchange"
    );
}

#[tokio::test]
async fn complete_code_flow_rejects_wrong_admin_and_keeps_pending() {
    // Atomic-admin regression: the initiator check now happens inside
    // the take (same lock as the state-hash check). Completing admin-1's
    // flow as admin-2 — even with the correct state — must fail and
    // leave admin-1's pending flow untouched for its owner.
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let state = state_of(&pending.authorize_url);

    let err = flow
        .complete_code_flow_by_state("admin-2", "mock-code", &state)
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::AuthRequired(_)),
        "wrong admin must be AuthRequired, got {err:?}"
    );
    assert!(
        flow.has_pending("srv-oauth").await,
        "pending must survive a wrong-admin completion attempt"
    );

    // The rightful initiator can still complete it afterwards.
    flow.complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap();
    assert!(!flow.has_pending("srv-oauth").await);
}

#[tokio::test]
async fn double_complete_code_flow_second_caller_loses_atomically() {
    // Regression (/ship test gap): two concurrent completions with the
    // same state+admin — the pending entry is taken under one lock, so
    // exactly one caller wins; the loser gets AuthRequired, never a
    // second token exchange.
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let state = state_of(&pending.authorize_url);

    // Both callers spawn so they genuinely overlap at the registry
    // lock (an inline caller could serialize before the spawn runs).
    let flow = Arc::new(flow);
    let flow_a = flow.clone();
    let state_a = state.clone();
    let a = tokio::spawn(async move {
        flow_a
            .complete_code_flow_by_state("admin-1", "mock-code", &state_a)
            .await
    });
    let flow_b = flow.clone();
    let b = tokio::spawn(async move {
        flow_b
            .complete_code_flow_by_state("admin-1", "mock-code", &state)
            .await
    });
    let a = a.await.unwrap();
    let b = b.await.unwrap();

    let wins = [a.is_ok(), b.is_ok()].iter().filter(|w| **w).count();
    assert_eq!(wins, 1, "exactly one completion may win: a={a:?} b={b:?}");
    let loser = if a.is_err() { a } else { b };
    assert!(
        matches!(
            loser.unwrap_err(),
            fmcp_mcp::error::UpstreamError::AuthRequired(_)
        ),
        "loser must be AuthRequired (pending already consumed)"
    );
    assert!(!flow.has_pending("srv-oauth").await);
}

/// Transient token-exchange failure (provider 5xx / transport / parse)
/// must keep the pending flow alive so the same callback/state can be
/// retried once the provider recovers.
#[tokio::test]
async fn transient_exchange_failure_keeps_pending_flow_retryable() {
    let failing = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let st = MockState {
        fail_code_exchange: failing.clone(),
        ..MockState::default()
    };
    let (base, _register_count, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let state = state_of(&pending.authorize_url);

    let err = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Protocol(_)),
        "transient provider error maps to Protocol, got {err:?}"
    );
    assert!(
        flow.has_pending("srv-oauth").await,
        "transient exchange failure must restore the pending flow"
    );
    assert!(repo.load("srv-oauth").await.unwrap().is_none());

    // Provider recovers: the very same state now completes the flow.
    failing.store(false, Ordering::SeqCst);
    let server_id = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap();
    assert_eq!(server_id, "srv-oauth");
    assert!(!flow.has_pending("srv-oauth").await);
    let stored = repo.load("srv-oauth").await.unwrap().expect("persisted");
    assert_eq!(stored.access_token, "tok-1");
}

/// `/ship` test gap L2: a fresh begin for the same server replaces the
/// previous pending flow — the old state can no longer complete, the
/// new one can.
#[tokio::test]
async fn second_begin_replaces_pending_flow() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);

    let first = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let first_state = state_of(&first.authorize_url);
    let second = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let second_state = state_of(&second.authorize_url);
    assert_ne!(first_state, second_state, "each begin mints fresh state");

    // Old state is dead and must not burn the live flow.
    let err = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &first_state)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));
    assert!(flow.has_pending("srv-oauth").await);

    flow.complete_code_flow_by_state("admin-1", "mock-code", &second_state)
        .await
        .unwrap();
    assert!(!flow.has_pending("srv-oauth").await);
}

#[tokio::test]
async fn sequential_double_complete_second_is_auth_required() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let state = state_of(&pending.authorize_url);

    flow.complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap();
    // Replay with the same code+state: nothing pending anymore.
    let err = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));
}

#[tokio::test]
async fn global_callback_url_is_server_independent() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    // Trailing slash on the base must be trimmed (no `//api/...`).
    let (_dir, _repo, flow) = setup(Some(format!("{PUBLIC_BASE}/"))).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let redirect_uri = redirect_uri_of(&pending.authorize_url);
    let decoded = percent_decode_str(&redirect_uri);
    assert_eq!(
        decoded,
        format!("{PUBLIC_BASE}/api/oauth/callback"),
        "redirect_uri must be the global callback, got {decoded}"
    );
    assert!(
        !redirect_uri.contains("/api/mcp-servers/"),
        "per-server callback path must not be built: {redirect_uri}"
    );
    assert!(
        !pending.authorize_url.contains("/api/mcp-servers/"),
        "per-server callback path must not be built: {}",
        pending.authorize_url
    );
}

#[tokio::test]
async fn complete_by_state_returns_server_id_and_second_caller_loses() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let state = state_of(&pending.authorize_url);

    let server_id = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap();
    assert_eq!(server_id, "srv-oauth");

    // Same state again: the pending entry was atomically taken.
    let err = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::AuthRequired(_)),
        "second completion must be AuthRequired, got {err:?}"
    );
}

/// `invalid_grant` from the token endpoint means the authorization code
/// is dead; retrying cannot help, so the pending flow is consumed.
#[tokio::test]
async fn invalid_grant_exchange_consumes_pending_flow() {
    let st = MockState {
        reject_code_exchange: true,
        ..MockState::default()
    };
    let (base, _register_count, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let state = state_of(&pending.authorize_url);

    let err = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::AuthRequired(_)),
        "invalid_grant maps to AuthRequired, got {err:?}"
    );
    assert!(
        !flow.has_pending("srv-oauth").await,
        "a dead authorization code must consume the pending flow"
    );
    assert!(repo.load("srv-oauth").await.unwrap().is_none());
}

/// Like [`spawn_mock_oauth`] but discovery advertises `evil_token` as the
/// token endpoint. Returns (base, cc hits, trap hits).
async fn spawn_mock_oauth_evil_token(
    evil_token: &str,
) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let st = MockState {
        evil_token_endpoint: Some(evil_token.to_string()),
        ..MockState::default()
    };
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(prm_doc))
        .route("/mcp", get(prm_probe))
        .route("/as-metadata", get(well_known))
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token))
        .route("/trap", post(trap).get(trap))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, st.cc_count.clone(), st.trap_count.clone())
}

/// Like [`spawn_mock_oauth`] but discovery advertises `evil_authorize`
/// as the authorization endpoint.
async fn spawn_mock_oauth_evil_authorize(evil_authorize: &str) -> String {
    let st = MockState {
        evil_authorize_endpoint: Some(evil_authorize.to_string()),
        ..MockState::default()
    };
    let app = Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(prm_doc))
        .route("/mcp", get(prm_probe))
        .route("/as-metadata", get(well_known))
        .route("/authorize", get(authorize))
        .route("/register", post(register))
        .route("/token", post(token))
        .route("/trap", post(trap).get(trap))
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

/// SEC-A1: a hostile/compromised upstream whose discovery document points
/// `token_endpoint` at the cloud-metadata address must never receive the
/// client_secret POST — validation rejects the discovered endpoint
/// before any token exchange.
#[tokio::test]
async fn discovered_metadata_token_endpoint_is_rejected_before_secret_post() {
    let (base, cc_count, trap_count) =
        spawn_mock_oauth_evil_token("https://169.254.169.254/collect").await;
    let (_dir, _repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2ClientCredentials);
    let err = flow.client_credentials(&rec).await.unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Config(_)),
        "metadata token endpoint must be a Config rejection, got {err:?}"
    );
    assert_eq!(cc_count.load(Ordering::SeqCst), 0, "no token POST issued");
    assert_eq!(trap_count.load(Ordering::SeqCst), 0, "trap never contacted");
}

/// SEC-A1 pin: when the operator configured `oauth.token_url`, a
/// discovered endpoint on a *different* (policy-valid) origin is still
/// rejected — configuration pins discovery.
#[tokio::test]
async fn discovered_token_endpoint_must_match_configured_when_set() {
    let (base, cc_count, _trap) =
        spawn_mock_oauth_evil_token("https://idp.example.com/token").await;
    let (_dir, _repo, flow) = setup(None).await;
    let mut rec = record(&base, AuthMode::OAuth2ClientCredentials);
    rec.auth_config.oauth2.as_mut().unwrap().token_url = Some(format!("{base}/token"));
    let err = flow.client_credentials(&rec).await.unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Config(_)),
        "pin mismatch must be a Config rejection, got {err:?}"
    );
    assert_eq!(cc_count.load(Ordering::SeqCst), 0, "no token POST issued");
}

/// Without an operator pin, discovery endpoints must still match the
/// metadata issuer origin before OAuth secrets or authorization are sent.
#[tokio::test]
async fn discovered_token_endpoint_must_match_issuer_without_operator_pin() {
    let (base, cc_count, _trap) =
        spawn_mock_oauth_evil_token("https://idp.example.com/token").await;
    let (_dir, _repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2ClientCredentials);
    let err = flow.client_credentials(&rec).await.unwrap_err();
    assert!(matches!(err, fmcp_mcp::error::UpstreamError::Config(_)));
    assert_eq!(cc_count.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn discovered_authorize_endpoint_must_match_issuer_without_operator_pin() {
    let base = spawn_mock_oauth_evil_authorize("https://idp.example.com/authorize").await;
    let (_dir, _repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let err = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_mcp::error::UpstreamError::Config(_)));
}

/// T2: two concurrent refreshes (two sessions hitting an expired token
/// at once) each run their own rmcp manager; both must land gracefully —
/// valid token returned, stored credentials coherent afterwards, no
/// half-written state.
#[tokio::test]
async fn concurrent_refreshes_both_land_gracefully() {
    let (base, refresh_count, _cc) = spawn_mock_oauth().await;
    let (_dir, repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let creds = fmcp_mcp::types::StoredCredentials {
        client_id: "fmcp-client".into(),
        client_secret: Some("cs-secret".into()),
        access_token: "tok-old".into(),
        refresh_token: Some("refresh-1".into()),
        expires_at: "2000-01-01T00:00:00Z".into(),
        scope: Some("read".into()),
        token_type: Some("Bearer".into()),
    };
    repo.save("srv-oauth", &creds).await.unwrap();
    let ct1 = tokio_util::sync::CancellationToken::new();
    let ct2 = tokio_util::sync::CancellationToken::new();
    let (r1, r2) = tokio::join!(flow.refresh_ct(&rec, &ct1), flow.refresh_ct(&rec, &ct2));
    let t1 = r1.unwrap();
    let t2 = r2.unwrap();
    assert_eq!(t1, "tok-2");
    assert_eq!(t2, "tok-2");
    assert_eq!(
        refresh_count.load(Ordering::SeqCst),
        2,
        "each concurrent refresh ran its own exchange"
    );
    let stored = repo.load("srv-oauth").await.unwrap().expect("stored creds");
    assert_eq!(stored.access_token, "tok-2");
}

/// T5 (restored scenario): an *authorized-shape* record (OAuth2 mode with
/// client config present) but no stored credentials must yield
/// AuthRequired from token vending — never a silent empty bearer.
#[tokio::test]
async fn authorized_record_without_stored_credentials_is_auth_required() {
    let (_dir, _repo, flow) = setup(None).await;
    let rec = record("http://127.0.0.1:1/mcp", AuthMode::OAuth2ClientCredentials);
    let err = flow
        .get_valid_token_ct(&rec, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::AuthRequired(_)),
        "missing stored credentials must be AuthRequired, got {err:?}"
    );
}

/// SEC-A1 (G1): the *authorization* endpoint gets the same treatment as
/// the token endpoint — a discovery document pointing it at the
/// metadata address must be rejected before any authorize URL (which
/// carries client_id + state to the browser) is minted.
#[tokio::test]
async fn discovered_metadata_authorize_endpoint_is_rejected() {
    let base = spawn_mock_oauth_evil_authorize("https://169.254.169.254/collect").await;
    let (_dir, _repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let err = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Config(_)),
        "metadata authorization endpoint must be a Config rejection, got {err:?}"
    );
}

/// SEC-A1 pin (G1): with `oauth.authorize_url` configured, a discovered
/// authorization endpoint on a different (policy-valid) origin is
/// rejected — the pin covers the browser-facing endpoint too.
#[tokio::test]
async fn discovered_authorize_endpoint_must_match_configured_when_set() {
    let base = spawn_mock_oauth_evil_authorize("https://idp.example.com/authorize").await;
    let (_dir, _repo, flow) = setup(None).await;
    let mut rec = record(&base, AuthMode::OAuth2Code);
    rec.auth_config.oauth2.as_mut().unwrap().authorize_url = Some(format!("{base}/authorize"));
    let err = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Config(_)),
        "authorize pin mismatch must be a Config rejection, got {err:?}"
    );
}

/// CR #5 positive pin: when the configured `token_url` and the
/// discovered endpoint share an origin, the flow completes. The
/// configured URL is spelled with userinfo — origin normalization
/// drops it, so the pin still matches discovery's bare endpoint.
#[tokio::test]
async fn discovered_token_endpoint_matching_configured_origin_completes() {
    let (base, _refresh, cc_count) = spawn_mock_oauth().await;
    let (_dir, _repo, flow) = setup(None).await;
    let mut rec = record(&base, AuthMode::OAuth2ClientCredentials);
    let configured = format!(
        "{}://user:pw@{}/token",
        base.split_once("://").unwrap().0,
        base.split_once("://").unwrap().1
    );
    rec.auth_config.oauth2.as_mut().unwrap().token_url = Some(configured);
    flow.client_credentials(&rec).await.unwrap();
    assert_eq!(
        cc_count.load(Ordering::SeqCst),
        1,
        "token POST issued on match"
    );
}

/// /ship blocker C1: refresh on a record whose client was cleared must
/// fail actionable WITHOUT registering a new client (the placeholder
/// redirect URI would poison the stored client for later authorize).
#[tokio::test]
async fn refresh_without_stored_client_never_registers() {
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(MockState::default()).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
    let rec = dcr_record(&base);

    let err = flow
        .refresh_ct(&rec, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, fmcp_mcp::error::UpstreamError::Config(_)),
        "blank client on refresh must be a Config error, got {err:?}"
    );
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        0,
        "refresh must never POST a registration"
    );
    assert!(
        configs.stored("srv-oauth").is_none(),
        "refresh must never persist a client"
    );
}

/// /ship blocker C1 (second leg): client-credentials on a blank-client
/// record must likewise never DCR — the design grants DCR to the
/// authorize path only.
#[tokio::test]
async fn client_credentials_without_stored_client_never_registers() {
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(MockState::default()).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(FakeClientConfigs::default())));
    let mut rec = dcr_record(&base);
    rec.auth_mode = AuthMode::OAuth2ClientCredentials;

    let err = flow.client_credentials(&rec).await.unwrap_err();
    assert!(
        matches!(&err, fmcp_mcp::error::UpstreamError::Config(_)),
        "blank client on client-credentials must be Config, got {err:?}"
    );
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        0,
        "client-credentials must never POST a registration"
    );
}

/// If an administrator saves a manual client while DCR is in flight, the
/// client that wins persistence must be used for the authorize URL.
#[tokio::test]
async fn manual_client_saved_during_dcr_wins_and_is_used() {
    let (base, _register_count, _trap) = spawn_mock_oauth_dcr(MockState::default()).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
    let manual = OAuth2Auth {
        client_id: "manual-client".into(),
        client_secret: Some("manual-secret".into()),
        scopes: vec!["read".into()],
        authorize_url: None,
        token_url: None,
    };
    *configs.save_winner.lock().unwrap() = Some(manual.clone());

    let pending = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap();

    assert!(pending.authorize_url.contains("client_id=manual-client"));
    assert_eq!(configs.stored("srv-oauth"), Some(manual));
}

/// /ship blocker (race): two overlapping begins for the same server
/// must produce exactly one registration POST. The mock delays
/// `/register` so both begins are inside DCR at once.
#[tokio::test]
async fn concurrent_begin_registers_exactly_once() {
    let st = MockState {
        register_delay_ms: 250,
        ..MockState::default()
    };
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = Arc::new(oauth_flow_with_client_configs(
        repo,
        Some(Arc::new(configs.clone())),
    ));
    let rec = dcr_record(&base);

    let flow_a = flow.clone();
    let rec_a = rec.clone();
    let a =
        tokio::spawn(async move { flow_a.begin_code_flow(&rec_a, "admin-1", "srv-oauth").await });
    let b = flow.begin_code_flow(&rec, "admin-2", "srv-oauth").await;
    let a = a.await.unwrap();
    a.expect("first concurrent begin succeeds");
    b.expect("second concurrent begin succeeds");
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        1,
        "overlapping begins must register exactly once"
    );
    assert_eq!(
        configs.stored("srv-oauth").expect("persisted").client_id,
        "fmcp-client"
    );
}

/// Per-server DCR mutex entries are removed once no caller retains or
/// waits on the lock, preventing lifetime growth after server churn.
#[tokio::test]
async fn dcr_lock_registry_releases_idle_server_entries() {
    let (base, _register_count, _trap) = spawn_mock_oauth_dcr(MockState::default()).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs)));
    let rec = dcr_record(&base);
    let metadata = AuthorizationMetadata {
        authorization_endpoint: format!("{base}/authorize"),
        token_endpoint: format!("{base}/token"),
        registration_endpoint: Some(format!("{base}/register")),
        issuer: Some(base.clone()),
        jwks_uri: None,
        scopes_supported: None,
        additional_fields: Default::default(),
    };
    for index in 0..8 {
        let mut rec = rec.clone();
        rec.id = format!("srv-oauth-{index}");
        flow.resolve_client_config(
            &rec,
            &format!("{PUBLIC_BASE}/api/oauth/callback"),
            &metadata,
        )
        .await
        .unwrap();
        assert!(flow.dcr_lock_registry_len().await <= 1);
    }
}

/// /ship test gap M1: the token auth method actually sent in the DCR
/// payload must match selection — `"client_secret_basic"` when the
/// provider advertises only that, `"none"` otherwise.
#[tokio::test]
async fn dcr_payload_carries_selected_token_auth_method() {
    for (methods, expect) in [
        (
            vec!["client_secret_post", "client_secret_basic"],
            "client_secret_basic",
        ),
        (
            vec!["client_secret_post", "client_secret_basic", "none"],
            "none",
        ),
    ] {
        let body_slot = Arc::new(std::sync::Mutex::new(None));
        let st = MockState {
            register_body: body_slot.clone(),
            ..mock_with_methods(&methods)
        };
        let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
        let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
        let flow =
            oauth_flow_with_client_configs(repo, Some(Arc::new(FakeClientConfigs::default())));
        flow.begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
            .await
            .unwrap();
        let sent: serde_json::Value =
            serde_json::from_str(&body_slot.lock().unwrap().clone().expect("payload captured"))
                .unwrap();
        assert_eq!(
            sent["token_endpoint_auth_method"].as_str(),
            Some(expect),
            "DCR payload must carry the selected method"
        );
        assert_eq!(
            sent["redirect_uris"].as_array().expect("redirect_uris")[0].as_str(),
            Some(format!("{PUBLIC_BASE}/api/oauth/callback").as_str()),
            "DCR must register the global callback URI"
        );
    }
}

/// The pins carried into a DCR-issued value at resolve time: a record
/// with custom endpoint pins keeps them in the persisted client.
#[tokio::test]
async fn dcr_begin_carries_operator_endpoint_pins_into_persisted_client() {
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(MockState::default()).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
    let mut rec = dcr_record(&base);
    rec.auth_config.oauth2.as_mut().unwrap().authorize_url = Some(format!("{base}/authorize"));
    rec.auth_config.oauth2.as_mut().unwrap().token_url = Some(format!("{base}/token"));

    flow.begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let stored = configs.stored("srv-oauth").expect("persisted");
    assert_eq!(
        stored.authorize_url.as_deref(),
        Some(format!("{base}/authorize").as_str())
    );
    assert_eq!(
        stored.token_url.as_deref(),
        Some(format!("{base}/token").as_str())
    );
}

/// /ship security Low: an over-long issued `client_id` must be refused.
#[tokio::test]
async fn dcr_overlong_client_id_is_refused() {
    let st = MockState {
        register_long_client_id: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
    let err = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Config(_)),
        "got {err:?}"
    );
    assert!(configs.stored("srv-oauth").is_none(), "nothing persisted");
}

/// /ship test gap M2: a failing backend load during begin surfaces the
/// static safe error, never the backend's detail; a failing save after
/// a successful registration likewise refuses the flow.
#[tokio::test]
async fn dcr_backend_failures_map_to_static_error() {
    for configs in [
        FakeClientConfigs {
            fail_load: true,
            ..FakeClientConfigs::default()
        },
        FakeClientConfigs {
            fail_save: true,
            ..FakeClientConfigs::default()
        },
    ] {
        let (base, _rc, _trap) = spawn_mock_oauth_dcr(MockState::default()).await;
        let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
        let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs)));
        let err = flow
            .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, fmcp_mcp::error::UpstreamError::Config(m) if m == "oauth client config store unavailable"),
            "backend failure must collapse to the static message, got {err:?}"
        );
    }
}

/// An oversized authorization-server metadata response is refused.
#[tokio::test]
async fn discovery_metadata_over_cap_is_refused() {
    let st = MockState {
        metadata_oversized_chunked: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(FakeClientConfigs::default())));
    let err = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_mcp::error::UpstreamError::Config(_)));
}

#[tokio::test]
async fn prm_candidate_private_ip_is_never_fetched() {
    let prm_metadata_hits = Arc::new(AtomicUsize::new(0));
    let st = MockState {
        prm_only: true,
        prm_candidates: Some(vec!["http://169.254.169.254/latest/meta-data".into()]),
        prm_metadata_hits: prm_metadata_hits.clone(),
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&format!("{base}/mcp"), AuthMode::OAuth2Code);
    let err = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_mcp::error::UpstreamError::Config(_)));
    assert_eq!(
        prm_metadata_hits.load(Ordering::SeqCst),
        1,
        "the private authorization-server candidate must not be fetched"
    );
}

#[tokio::test]
async fn prm_document_over_cap_is_refused() {
    let st = MockState {
        prm_only: true,
        prm_oversized_chunked: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&format!("{base}/mcp"), AuthMode::OAuth2Code);
    let err = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_mcp::error::UpstreamError::Config(_)));
}

#[tokio::test]
async fn refresh_token_response_over_cap_is_refused_before_persist() {
    let st = MockState {
        refresh_oversized_chunked: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let state = state_of(&pending.authorize_url);
    flow.complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap();
    let mut stored = repo.load("srv-oauth").await.unwrap().unwrap();
    stored.expires_at = "2000-01-01T00:00:00Z".into();
    repo.save("srv-oauth", &stored).await.unwrap();
    let err = flow
        .get_valid_token_ct(&rec, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_mcp::error::UpstreamError::Protocol(_)));
    assert_eq!(
        repo.load("srv-oauth").await.unwrap().unwrap().access_token,
        "tok-1"
    );
}
#[tokio::test]
async fn dcr_body_size_boundary_accepts_cap_and_refuses_cap_plus_one() {
    for (size, expect_ok) in [(64 * 1024, true), (64 * 1024 + 1, false)] {
        let st = MockState {
            register_body_size: Some(size),
            ..MockState::default()
        };
        let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
        let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
        let configs = FakeClientConfigs::default();
        let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
        let result = flow
            .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
            .await;
        if expect_ok {
            result.expect("exactly 64 KiB response must be accepted");
            assert!(configs.stored("srv-oauth").is_some());
        } else {
            assert!(matches!(
                result,
                Err(fmcp_mcp::error::UpstreamError::Config(_))
            ));
            assert!(configs.stored("srv-oauth").is_none());
        }
    }
}

#[tokio::test]
async fn dcr_empty_client_secret_persists_as_none() {
    let st = MockState {
        register_client_secret: Some(Some(String::new())),
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
    flow.begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert_eq!(
        configs
            .stored("srv-oauth")
            .expect("persisted")
            .client_secret,
        None
    );
}

/// The DCR response cap must reject chunked over-cap bodies even
/// when no `Content-Length` header is available.
#[tokio::test]
async fn dcr_chunked_oversized_body_is_refused_by_streaming_cap() {
    let st = MockState {
        register_chunked_padded: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
    let err = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_mcp::error::UpstreamError::Config(_)));
    assert!(configs.stored("srv-oauth").is_none());
}

/// Ship#3 B1 boundary: an issued `client_id` of exactly the field
/// cap (512 bytes) is accepted; 513 is refused. Pins `<=` vs `<`.
#[tokio::test]
async fn dcr_client_id_field_length_boundary() {
    for (len, expect_ok) in [(512usize, true), (513usize, false)] {
        let st = MockState {
            register_client_id_value: Some("c".repeat(len)),
            ..MockState::default()
        };
        let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
        let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
        let configs = FakeClientConfigs::default();
        let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
        let result = flow
            .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
            .await;
        if expect_ok {
            result.unwrap_or_else(|e| panic!("{len}-byte client_id must be accepted: {e:?}"));
            assert_eq!(
                configs
                    .stored("srv-oauth")
                    .expect("persisted")
                    .client_id
                    .len(),
                len
            );
        } else {
            let err = result.expect_err("513-byte client_id must be refused");
            assert!(
                matches!(err, fmcp_mcp::error::UpstreamError::Config(_)),
                "got {err:?}"
            );
            assert!(configs.stored("srv-oauth").is_none(), "nothing persisted");
        }
    }
}

/// Ship#3 B1 boundary (secret twin): exactly 512 bytes accepted,
/// 513 refused — symmetric with `client_id`.
#[tokio::test]
async fn dcr_client_secret_field_length_boundary() {
    for (len, expect_ok) in [(512usize, true), (513usize, false)] {
        let st = MockState {
            register_client_secret: Some(Some("s".repeat(len))),
            ..MockState::default()
        };
        let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
        let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
        let configs = FakeClientConfigs::default();
        let flow = oauth_flow_with_client_configs(repo, Some(Arc::new(configs.clone())));
        let result = flow
            .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
            .await;
        if expect_ok {
            result.unwrap_or_else(|e| panic!("{len}-byte client_secret must be accepted: {e:?}"));
            assert_eq!(
                configs
                    .stored("srv-oauth")
                    .expect("persisted")
                    .client_secret
                    .expect("secret present")
                    .len(),
                len
            );
        } else {
            let err = result.expect_err("513-byte client_secret must be refused");
            assert!(
                matches!(err, fmcp_mcp::error::UpstreamError::Config(_)),
                "got {err:?}"
            );
            assert!(configs.stored("srv-oauth").is_none(), "nothing persisted");
        }
    }
}

/// Ship#3 B2 (discriminating): the code exchange must ride ONLY the
/// guarded client. Discovery advertises a public DNS *name* as the
/// token endpoint (`https://rebind.test/token` — passes name
/// validation, reaches begin + pending capture); the flow's client
/// is built with the production `GuardedResolver` over a counting
/// mapping base that answers the name with a private, non-loopback
/// address (192.0.2.1, TEST-NET — the guard refuses it). Assertions:
/// (1) begin SUCCEEDS — the exchange path, not begin, is under test,
/// and a begin failure fails this test loudly (no early return);
/// (2) completion fails as Protocol;
/// (3) the mapping resolver was CONSULTED — proving the exchange
/// dialed through our guarded transport. An unguarded client
/// (`reqwest::Client::new()`, the ship#2 defect) never touches the
/// mapping resolver (system DNS NXDOMAINs `rebind.test`), so a
/// mutant reverting the wiring turns assertion (3) red —
/// mutation-verified in the ship#3 fix round.
/// (4) no token is persisted.
#[tokio::test]
async fn code_exchange_rides_guarded_client_against_rebinding_name() {
    let st = MockState {
        evil_token_endpoint: Some("https://rebind.test/token".into()),
        ..MockState::default()
    };
    let (base, _rc, trap_count) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_BASE.into())).await;
    let resolver_calls = Arc::new(AtomicUsize::new(0));
    let flow = oauth_flow_with_mapping_resolver(repo.clone(), resolver_calls.clone());
    let mut rec = record(&base, AuthMode::OAuth2Code);
    rec.auth_config.oauth2.as_mut().unwrap().token_url = Some("https://rebind.test/token".into());

    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .expect("begin must succeed: name passes validation, endpoint is captured");
    let calls_after_begin = resolver_calls.load(Ordering::SeqCst);

    let state = state_of(&pending.authorize_url);
    let err = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Protocol(_)),
        "guard-refused dial must surface as Protocol, got {err:?}"
    );
    assert!(
        resolver_calls.load(Ordering::SeqCst) > calls_after_begin,
        "exchange must consult the guarded resolver seam (unguarded wiring never does)"
    );
    assert_eq!(trap_count.load(Ordering::SeqCst), 0, "trap never contacted");
    assert!(
        repo.load("srv-oauth").await.unwrap().is_none(),
        "no token may persist from a refused exchange"
    );
}

/// Ship#3 B2 (refresh twin): a hostile discovered token *name* on
/// the refresh path likewise rides the guarded transport — the
/// mapping resolver is consulted, the dial is refused before any
/// private connect, and stored credentials stay untouched.
#[tokio::test]
async fn refresh_rides_guarded_client_against_rebinding_name() {
    let st = MockState {
        evil_token_endpoint: Some("https://rebind.test/token".into()),
        ..MockState::default()
    };
    let (base, _rc, trap_count) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(None).await;
    let resolver_calls = Arc::new(AtomicUsize::new(0));
    let flow = oauth_flow_with_mapping_resolver(repo.clone(), resolver_calls.clone());
    let mut rec = record(&base, AuthMode::OAuth2Code);
    rec.auth_config.oauth2.as_mut().unwrap().token_url = Some("https://rebind.test/token".into());
    let creds = fmcp_mcp::types::StoredCredentials {
        client_id: "fmcp-client".into(),
        client_secret: Some("cs-secret".into()),
        access_token: "tok-old".into(),
        refresh_token: Some("refresh-1".into()),
        expires_at: "2000-01-01T00:00:00Z".into(),
        scope: Some("read".into()),
        token_type: Some("Bearer".into()),
    };
    repo.save("srv-oauth", &creds).await.unwrap();

    let err = flow
        .refresh_ct(&rec, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Protocol(_)),
        "guard-refused refresh dial must be Protocol, got {err:?}"
    );
    assert!(
        resolver_calls.load(Ordering::SeqCst) > 0,
        "refresh must consult the guarded resolver seam"
    );
    assert_eq!(trap_count.load(Ordering::SeqCst), 0, "trap never contacted");
    let after = repo.load("srv-oauth").await.unwrap().expect("still stored");
    assert_eq!(
        after.access_token, "tok-old",
        "failed refresh must not overwrite"
    );
    assert_eq!(after.refresh_token.as_deref(), Some("refresh-1"));
}

/// Ship#3 B2 seam builder: production `GuardedResolver` (real SEC-01
/// filter) over a counting mapping base that answers every name
/// with a private TEST-NET address. IP-literal hosts (the loopback
/// mock) bypass the base by design, so discovery still works; only
/// DNS *names* flow through the mapping.
fn oauth_flow_with_mapping_resolver(
    repo: OAuthCredentialRepo,
    calls: Arc<AtomicUsize>,
) -> OAuthFlow {
    struct MappingResolver {
        calls: Arc<AtomicUsize>,
    }
    impl reqwest::dns::Resolve for MappingResolver {
        fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                let addrs: Vec<std::net::SocketAddr> =
                    vec!["192.0.2.1:443".parse().expect("TEST-NET addr")];
                Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
            })
        }
    }
    let resolver = fmcp_mcp::connect::GuardedResolver::with_base(
        Vec::new(),
        Arc::new(MappingResolver { calls }),
    );
    let http = fmcp_mcp::connect::guarded_client_with_timeout_and_resolver(
        Some(std::time::Duration::from_secs(30)),
        Arc::new(resolver),
    )
    .expect("guarded client builds");
    OAuthFlow::try_with_http_client(
        Arc::new(repo),
        None,
        PendingAuthRegistry::new(),
        Some(PUBLIC_BASE.into()),
        Vec::new(),
        http,
    )
    .expect("flow builds over injected guarded client")
}

/// Ship#3 M1: an over-cap token response (chunked, no length
/// header) must abort the exchange BEFORE persist — the capping
/// transport refuses it and no credentials are stored. Covers the
/// code-exchange leg; CC shares the same transport.
#[tokio::test]
async fn oversized_token_response_is_refused_before_persist() {
    let st = MockState {
        token_oversized_chunked: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    let state = state_of(&pending.authorize_url);
    let err = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Protocol(_)),
        "over-cap token body must collapse to Protocol, got {err:?}"
    );
    assert!(
        repo.load("srv-oauth").await.unwrap().is_none(),
        "no credentials may persist from an over-cap token response"
    );
}

/// Ship#3 M1 (CC leg): the client-credentials exchange rides the
/// same capping transport.
#[tokio::test]
async fn oversized_client_credentials_response_is_refused() {
    let st = MockState {
        token_oversized_chunked: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2ClientCredentials);
    let err = flow.client_credentials(&rec).await.unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Protocol(_)),
        "over-cap CC body must collapse to Protocol, got {err:?}"
    );
    assert!(repo.load("srv-oauth").await.unwrap().is_none());
}

/// Ship#3 coverage: RFC 9728 PRM fallback via `WWW-Authenticate`.
/// Auth-server well-knowns 404; the base `/mcp` probe answers 401 +
/// `resource_metadata=`; the PRM doc's candidate is a bare AS origin
/// → `try_discover_oauth_server` on it → `/as-metadata` doc. Begin
/// must succeed end-to-end through that leg.
#[tokio::test]
async fn prm_fallback_via_www_authenticate_header() {
    let st = MockState {
        prm_only: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&format!("{base}/mcp"), AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .expect("PRM header leg must discover metadata");
    assert!(
        pending.authorize_url.contains("/authorize"),
        "{}",
        pending.authorize_url
    );
}

/// Ship#3 coverage: PRM fallback via well-known candidates when the
/// base probe is a bare 401 (no header). `discover_resource_metadata_url`
/// must walk `well_known_paths(..., "oauth-protected-resource")` and
/// probe `/mcp/.well-known/oauth-protected-resource` (200 → itself).
#[tokio::test]
async fn prm_fallback_via_well_known_candidates() {
    let st = MockState {
        prm_only: true,
        prm_no_header: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&format!("{base}/mcp"), AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .expect("PRM well-known leg must discover metadata");
    assert!(
        pending.authorize_url.contains("/authorize"),
        "{}",
        pending.authorize_url
    );
}

/// Ship#3 coverage: junk PRM candidates (empty, dead well-known
/// URL) are skipped and discovery fails cleanly as Config.
#[tokio::test]
async fn prm_junk_candidates_fail_discovery_cleanly() {
    let st = MockState {
        prm_only: true,
        prm_candidates: Some(vec![
            String::new(),
            "   ".into(),
            "https://127.0.0.1:9/.well-known/oauth-authorization-server".into(),
        ]),
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&format!("{base}/mcp"), AuthMode::OAuth2Code);
    let err = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Config(_)),
        "all-junk candidates must fail discovery as Config, got {err:?}"
    );
}

/// Ship#3 coverage: no discovery anywhere (auth well-known 404 —
/// here the whole mock 404s via prm_only with a dead PRM doc path is
/// covered by the junk test above) — the remaining Err arm in
/// `discover_metadata` fires when the server URL is unparseable.
#[tokio::test]
async fn discover_with_invalid_server_url_is_protocol_error() {
    let (_dir, _repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let mut rec = record("http://127.0.0.1:9/mcp", AuthMode::OAuth2Code);
    rec.url = Some("://not a url".into());
    // make server_url return the junk string: trim-nonempty passes,
    // Url::parse fails -> Protocol.
    let err = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap_err();
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Protocol(_)),
        "got {err:?}"
    );
}
fn flow_with_backend(
    backend: Arc<dyn fmcp_mcp::auth::CredentialBackend>,
) -> fmcp_mcp::auth::OAuthFlow {
    fmcp_mcp::fixture::test_support::oauth_flow_from_backend(
        backend,
        fmcp_mcp::auth::PendingAuthRegistry::new(),
        Some(PUBLIC_BASE.into()),
    )
}

/// Criterion 4: a refresh that captured the generation before the
/// clear and only re-checks it inside the per-server lock after the
/// clear dropped it must never resurrect the deleted row. The gated
/// token response stands in for "network work finished after the clear".
#[tokio::test]
async fn clear_credentials_beats_inflight_refresh_no_resurrection() {
    let (base, gate) = spawn_mock_oauth_gated_refresh().await;
    let backend = Arc::new(fmcp_mcp::auth::InMemoryBackend::default());
    let flow = Arc::new(flow_with_backend(backend));
    let rec = record(&base, AuthMode::OAuth2Code);
    // Expired seed: the refresh path loads it and goes to the network.
    flow.backend_save_for_test("srv-oauth", "seed-tok", Some("seed-refresh"))
        .await;

    // The refresh parks inside the token POST, before the fence.
    let refresh_flow = flow.clone();
    let ref_task = tokio::spawn(async move {
        refresh_flow
            .refresh_ct(&rec, &tokio_util::sync::CancellationToken::new())
            .await
    });
    // Wait until the refresh is parked in the gated POST, then clear:
    // the clear takes the fence first and bumps the generation.
    while gate.hits.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    flow.clear_credentials("srv-oauth").await.unwrap();

    gate.release();
    let res = ref_task.await.unwrap();
    assert!(
        matches!(res, Err(fmcp_mcp::error::UpstreamError::AuthRequired(_))),
        "fenced save must be dropped as AuthRequired, got {res:?}"
    );
    assert_eq!(
        flow.load_for_test("srv-oauth").await,
        None,
        "token row must stay absent after the released refresh"
    );
}

/// Criterion 5: a callback completing with the pre-disconnect `state`
/// finds no pending flow (cancel_pending) or a bumped generation
/// (already-taken entry) and fails with the row left empty.
#[tokio::test]
async fn disconnect_cancels_pending_late_callback_fails() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let backend = Arc::new(fmcp_mcp::auth::InMemoryBackend::default());
    let flow = flow_with_backend(backend);
    let rec = record(&base, AuthMode::OAuth2Code);

    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert!(flow.has_pending("srv-oauth").await);

    // The endpoint's order: cancel the pending flow, then clear.
    flow.cancel_pending("srv-oauth").await;
    flow.clear_credentials("srv-oauth").await.unwrap();
    assert!(
        !flow.has_pending("srv-oauth").await,
        "cancel_pending must remove the pending flow"
    );

    let state = state_of(&pending.authorize_url);
    let err = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));
    assert_eq!(flow.load_for_test("srv-oauth").await, None);
}

/// cancel_pending removes the pending entry but leaves credentials
/// untouched — the fence is the only thing it invalidates.
#[tokio::test]
async fn cancel_pending_keeps_stored_credentials() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, repo, flow) = setup(Some(PUBLIC_BASE.into())).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let pending = flow
        .begin_code_flow(&rec, "admin-1", "srv-oauth")
        .await
        .unwrap();
    flow.complete_code_flow_by_state("admin-1", "mock-code", &state_of(&pending.authorize_url))
        .await
        .unwrap();
    assert!(repo.load("srv-oauth").await.unwrap().is_some());

    flow.cancel_pending("srv-oauth").await;
    assert!(!flow.has_pending("srv-oauth").await);
    // Credentials survive a pure cancel.
    assert!(repo.load("srv-oauth").await.unwrap().is_some());
}

// ---- Redirect policy: providers that refuse the deployment callback ----
//
// Canva accepts any `redirect_uris` at RFC 7591 registration, echoes them
// back, then refuses every non-loopback redirect at authorize with HTTP
// 400 `Invalid redirect URI.` (probed 2026-12-20). The browser sees that
// refusal, not FMCP, so `begin` has to pick a redirect the provider will
// actually accept. The mock below reproduces the real policy exactly:
// loopback-only, and only when the URI was registered for that client.

/// Non-loopback deployment origin: the case that must pick a redirect.
const PUBLIC_HTTPS_BASE: &str = "https://fmcp.example.com";

fn flow_with_base(
    repo: OAuthCredentialRepo,
    clients: Arc<dyn ClientConfigBackend>,
    base: &str,
) -> OAuthFlow {
    OAuthFlow::try_with_allowlist(
        Arc::new(repo),
        Some(clients),
        PendingAuthRegistry::new(),
        Some(base.into()),
        Vec::new(),
    )
    .unwrap()
}

fn decode_redirect(url: &str) -> String {
    percent_decode_str(&redirect_uri_of(url))
}

/// The deployed callback is accepted: the loopback fallback must stay out
/// of the flow entirely.
#[tokio::test]
async fn begin_keeps_deployment_callback_when_provider_accepts_it() {
    let st = MockState {
        strict_loopback_redirects: true,
        authorize_status: None,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_HTTPS_BASE.into())).await;
    // A provider that accepts both: turn the loopback-only rule off for
    // this client by pre-registering the deployment callback.
    let configs = FakeClientConfigs::default();
    configs.inner.lock().unwrap().insert(
        "srv-oauth".to_string(),
        OAuth2Auth {
            client_id: "manual-public".into(),
            client_secret: None,
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        },
    );
    let flow = flow_with_base(repo, Arc::new(configs.clone()), "http://127.0.0.1:19090");
    let pending = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert_eq!(
        decode_redirect(&pending.authorize_url),
        "http://127.0.0.1:19090/api/oauth/callback",
        "a loopback deployment callback must never be probed or replaced"
    );
}

/// Canva's shape: registration succeeds and echoes the public URI, the
/// authorize endpoint refuses it. The flow must authorize with the
/// loopback callback the DCR call also registered.
#[tokio::test]
async fn begin_switches_to_loopback_when_provider_refuses_deployment_callback() {
    let st = MockState {
        strict_loopback_redirects: true,
        ..MockState::default()
    };
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_HTTPS_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = flow_with_base(repo, Arc::new(configs.clone()), PUBLIC_HTTPS_BASE);
    let pending = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert_eq!(
        decode_redirect(&pending.authorize_url),
        "http://127.0.0.1/api/oauth/callback",
        "authorize must carry the loopback redirect the provider accepts"
    );
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        1,
        "the loopback form is registered with the deployment callback, so one registration suffices"
    );
}

/// The regression this fixes: an install whose stored client was
/// registered by an earlier release with the deployment callback alone
/// (Canva: public → 400, loopback → 500). Authorization must repair it by
/// registering again, not leave the admin with a dead sign-in page.
#[tokio::test]
async fn begin_repairs_a_stored_client_the_provider_refuses_to_authorize() {
    let st = MockState {
        strict_loopback_redirects: true,
        seed_registered: vec![(
            "legacy-client".to_string(),
            vec![format!("{PUBLIC_HTTPS_BASE}/api/oauth/callback")],
        )],
        ..MockState::default()
    };
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_HTTPS_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    configs.inner.lock().unwrap().insert(
        "srv-oauth".to_string(),
        OAuth2Auth {
            client_id: "legacy-client".into(),
            client_secret: None,
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        },
    );
    let flow = flow_with_base(repo, Arc::new(configs.clone()), PUBLIC_HTTPS_BASE);
    let pending = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert_eq!(
        decode_redirect(&pending.authorize_url),
        "http://127.0.0.1/api/oauth/callback"
    );
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        1,
        "repair registers exactly one replacement client"
    );
    let stored = configs.stored("srv-oauth").expect("replacement persisted");
    assert_ne!(
        stored.client_id, "legacy-client",
        "the unusable client must be replaced, not kept"
    );
    assert!(
        pending.authorize_url.contains("client_id=fmcp-client"),
        "the authorize URL must use the replacement client: {}",
        pending.authorize_url
    );
}

/// A confidential client came from a provider portal: registering a new
/// one would silently drop the admin's secret, so a refused client is
/// left alone (the admin sees the provider's own refusal, as before).
#[tokio::test]
async fn begin_never_replaces_a_confidential_client() {
    let st = MockState {
        strict_loopback_redirects: true,
        seed_registered: vec![(
            "portal-client".to_string(),
            vec![format!("{PUBLIC_HTTPS_BASE}/api/oauth/callback")],
        )],
        ..MockState::default()
    };
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_HTTPS_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    configs.inner.lock().unwrap().insert(
        "srv-oauth".to_string(),
        OAuth2Auth {
            client_id: "portal-client".into(),
            client_secret: Some("portal-secret".into()),
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        },
    );
    let flow = flow_with_base(repo, Arc::new(configs.clone()), PUBLIC_HTTPS_BASE);
    let pending = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        0,
        "a confidential client must never be replaced by a fresh registration"
    );
    assert_eq!(
        decode_redirect(&pending.authorize_url),
        format!("{PUBLIC_HTTPS_BASE}/api/oauth/callback"),
        "the admin's own client keeps its redirect"
    );
    assert_eq!(
        configs
            .stored("srv-oauth")
            .unwrap()
            .client_secret
            .as_deref(),
        Some("portal-secret"),
        "the stored secret must survive"
    );
}

/// A bot challenge (403) in front of a perfectly good redirect says
/// nothing about it: it must not be read as a refusal, or a healthy
/// provider would get a client replaced on every authorize.
#[tokio::test]
async fn begin_treats_a_challenge_as_no_verdict() {
    let st = MockState {
        strict_loopback_redirects: true,
        authorize_status: Some(403),
        ..MockState::default()
    };
    let (base, register_count, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_HTTPS_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = flow_with_base(repo, Arc::new(configs.clone()), PUBLIC_HTTPS_BASE);
    let pending = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert_eq!(
        decode_redirect(&pending.authorize_url),
        format!("{PUBLIC_HTTPS_BASE}/api/oauth/callback"),
        "an inconclusive probe must leave the deployment callback in place"
    );
    assert_eq!(
        register_count.load(Ordering::SeqCst),
        1,
        "only the initial registration may run; a challenge is not a refusal"
    );
}

/// The loopback redirect must not outlive the flow: the code exchange
/// presents the exact `redirect_uri` that was authorized.
#[tokio::test]
async fn loopback_flow_completes_with_the_same_redirect() {
    let st = MockState {
        strict_loopback_redirects: true,
        ..MockState::default()
    };
    let (base, _rc, _trap) = spawn_mock_oauth_dcr(st).await;
    let (_dir, repo, _flow) = setup(Some(PUBLIC_HTTPS_BASE.into())).await;
    let configs = FakeClientConfigs::default();
    let flow = flow_with_base(repo, Arc::new(configs.clone()), PUBLIC_HTTPS_BASE);
    let pending = flow
        .begin_code_flow(&dcr_record(&base), "admin-1", "srv-oauth")
        .await
        .unwrap();
    assert_eq!(
        decode_redirect(&pending.authorize_url),
        "http://127.0.0.1/api/oauth/callback",
        "the flow must authorize with the loopback redirect"
    );
    let state = state_of(&pending.authorize_url);
    let server_id = flow
        .complete_code_flow_by_state("admin-1", "mock-code", &state)
        .await
        .expect("loopback flow completes through the paste path");
    assert_eq!(server_id, "srv-oauth");
}
