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
use fmcp_core::error::FmcpError;
use fmcp_mcp::auth::{CredentialBackend as _, DbCredentialStore, OAuthFlow, PendingAuthRegistry};
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, OAuth2Auth, Transport};
use fmcp_store::{OAuthCredentialRepo, Store, StoredCredentials};
use oauth2::TokenResponse as _;
use rmcp::transport::auth::CredentialStore as _;
use serde::Deserialize;

const PUBLIC_BASE: &str = "http://127.0.0.1:19090";

#[derive(Clone, Default)]
struct MockState {
    base: Arc<std::sync::OnceLock<String>>,
    refresh_count: Arc<AtomicUsize>,
    cc_count: Arc<AtomicUsize>,
}

#[derive(Deserialize)]
struct TokenForm {
    grant_type: String,
}

async fn well_known(State(st): State<MockState>) -> Json<serde_json::Value> {
    let base = st.base.get().expect("base set").clone();
    Json(serde_json::json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/authorize"),
        "token_endpoint": format!("{base}/token"),
        "registration_endpoint": format!("{base}/register"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token", "client_credentials"],
        "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic", "none"],
        "scopes_supported": ["read"],
    }))
}

async fn authorize(
    State(st): State<MockState>,
    Query(q): Query<BTreeMap<String, String>>,
) -> axum::response::Redirect {
    let redirect = q
        .get("redirect_uri")
        .cloned()
        .unwrap_or_else(|| format!("{}/cb", st.base.get().unwrap()));
    let state_param = q.get("state").cloned().unwrap_or_default();
    axum::response::Redirect::temporary(&format!("{redirect}?code=mock-code&state={state_param}"))
}

async fn register() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "client_id": "fmcp-client",
        "client_secret": opt_secret(),
        "client_name": "FMCP",
        "redirect_uris": [],
    }))
}

fn opt_secret() -> Option<String> {
    Some("cs-secret".to_string())
}

async fn token(
    State(st): State<MockState>,
    axum::extract::Form(form): axum::extract::Form<TokenForm>,
) -> Json<serde_json::Value> {
    let _ = &st;
    match form.grant_type.as_str() {
        "authorization_code" => Json(serde_json::json!({
            "access_token": "tok-1",
            "token_type": "Bearer",
            "expires_in": 3600u64,
            "refresh_token": "refresh-1",
            "scope": "read",
        })),
        "refresh_token" => {
            st.refresh_count.fetch_add(1, Ordering::SeqCst);
            Json(serde_json::json!({
                "access_token": "tok-2",
                "token_type": "Bearer",
                "expires_in": 3600u64,
                "refresh_token": "refresh-2",
                "scope": "read",
            }))
        }
        "client_credentials" => {
            st.cc_count.fetch_add(1, Ordering::SeqCst);
            Json(serde_json::json!({
                "access_token": "cc-tok-1",
                "token_type": "Bearer",
                "expires_in": 3600u64,
                "scope": "read",
            }))
        }
        other => Json(serde_json::json!({"error": format!("unsupported grant {other}")})),
    }
}

async fn spawn_mock_oauth() -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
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
    (base, st.refresh_count.clone(), st.cc_count.clone())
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

async fn setup(public_base: Option<String>) -> (tempfile::TempDir, OAuthCredentialRepo, OAuthFlow) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("test.db")).await.unwrap();
    // oauth_credentials FK-references mcp_servers; seed the parent row.
    sqlx::query(
        "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, env_enc, auth_mode, auth_config_enc, enabled, created_at, updated_at) \
         VALUES ('srv-oauth','oauth-echo','OAuth Echo','streamable_http',NULL,NULL,'[]','','oauth2_code','',1,'2026-12-09T00:00:00Z','2026-12-09T00:00:00Z')",
    )
    .execute(store.pool())
    .await
    .unwrap();
    let repo = OAuthCredentialRepo::new(
        store.pool().clone(),
        Arc::new(Crypto::from_raw_key([9u8; 32])),
    );
    let flow = OAuthFlow::new(repo.clone(), PendingAuthRegistry::new(), public_base);
    (dir, repo, flow)
}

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
    assert!(!pending.csrf.is_empty(), "csrf/state required");
    assert_eq!(pending.admin_id, "admin-1");
    assert!(
        pending.authorize_url.contains("client_id=fmcp-client"),
        "client_id missing: {}",
        pending.authorize_url
    );
    assert!(
        pending.authorize_url.contains(&pending.csrf),
        "state missing: {}",
        pending.authorize_url
    );
    assert!(!pending.csrf.is_empty(), "csrf/state required");

    flow.complete_code_flow(pending.clone(), "srv-oauth", "mock-code", &pending.csrf)
        .await
        .unwrap();

    let stored = repo.load("srv-oauth").await.unwrap().expect("persisted");
    assert_eq!(stored.access_token, "tok-1");
    assert_eq!(stored.refresh_token.as_deref(), Some("refresh-1"));

    // Force expiry in DB, then get_valid_token must refresh without re-auth.
    let mut expired = stored.clone();
    expired.expires_at = "2000-01-01T00:00:00Z".into();
    repo.save("srv-oauth", &expired).await.unwrap();

    let fresh = flow.get_valid_token(&rec).await.unwrap();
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
    assert_eq!(flow.get_valid_token(&rec).await.unwrap(), "cc-tok-1");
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
async fn db_credential_store_roundtrips_and_ciphertext_hides_token() {
    let (_dir, repo, _flow) = setup(None).await;
    let store = DbCredentialStore::new(repo.clone(), "srv-oauth".to_string());
    store
        .save(rmcp::transport::auth::StoredCredentials {
            client_id: "fmcp-client".into(),
            token_response: Some(
                serde_json::from_value(serde_json::json!({
                    "access_token": "tok-secret-123",
                    "refresh_token": "refresh-secret",
                    "expires_in": 3600u64,
                    "token_type": "Bearer"
                }))
                .unwrap(),
            ),
        })
        .await
        .unwrap();
    let loaded = store.load().await.unwrap().expect("stored");
    assert_eq!(loaded.client_id, "fmcp-client");
    let token = loaded
        .token_response
        .unwrap()
        .access_token()
        .secret()
        .clone();
    assert_eq!(token, "tok-secret-123");

    // DB ciphertext must not contain the plaintext token.
    let row: String =
        sqlx::query_scalar("SELECT credentials_enc FROM oauth_credentials WHERE server_id = ?")
            .bind("srv-oauth")
            .fetch_one(repo.pool())
            .await
            .unwrap();
    assert!(!row.contains("tok-secret-123"), "plaintext leaked: {row}");
    assert!(!row.contains("refresh-secret"));

    // Our own typed view roundtrips too.
    let typed: StoredCredentials = repo.load("srv-oauth").await.unwrap().unwrap();
    assert_eq!(typed.access_token, "tok-secret-123");
    assert_eq!(typed.refresh_token.as_deref(), Some("refresh-secret"));

    store.clear().await.unwrap();
    assert!(store.load().await.unwrap().is_none());

    let mapped: FmcpError = fmcp_mcp::error::UpstreamError::Config("x".into()).into();
    assert!(mapped.to_string().contains("upstream_config_error"));
}

#[tokio::test]
async fn get_valid_token_without_credentials_is_auth_required() {
    let (_dir, _repo, flow) = setup(None).await;
    let rec = record("http://127.0.0.1:1/mcp", AuthMode::OAuth2Code);
    let err = flow.get_valid_token(&rec).await.unwrap_err();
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
    let err = flow.get_valid_token(&rec).await.unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));

    // Refresh with a refresh token but a mock that rejects unknown tokens
    // (the mock returns success for any refresh) — instead assert the
    // success path returns the mock's refreshed token.
    creds.refresh_token = Some("refresh-1".into());
    repo.save("srv-oauth", &creds).await.unwrap();
    let fresh = flow.refresh(&rec).await.unwrap();
    assert_eq!(fresh, "tok-2");
}

#[tokio::test]
async fn rmcp_store_roundtrip_preserves_expiry_and_scope() {
    let (_dir, repo, _flow) = setup(None).await;
    let store = DbCredentialStore::new(repo.clone(), "srv-oauth".to_string());
    store
        .save(rmcp::transport::auth::StoredCredentials {
            client_id: "fmcp-client".into(),
            token_response: Some(
                serde_json::from_value(serde_json::json!({
                    "access_token": "tok-x",
                    "expires_in": 3600u64,
                    "token_type": "Bearer",
                    "scope": "read write"
                }))
                .unwrap(),
            ),
        })
        .await
        .unwrap();
    let creds = repo.load("srv-oauth").await.unwrap().unwrap();
    assert_eq!(creds.access_token, "tok-x");
    assert_eq!(creds.scope.as_deref(), Some("read write"));
    assert!(!creds.is_expired("2026-12-09T00:00:00Z"));
    // Reload via the rmcp adapter: remaining ttl > 0.
    let rmcp_creds = store.load().await.unwrap().unwrap();
    let ttl = rmcp_creds
        .token_response
        .unwrap()
        .expires_in()
        .expect("ttl present");
    assert!(ttl > std::time::Duration::from_secs(3590));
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
        csrf: "state-1".into(),
        admin_id: "admin-1".into(),
    };
    let err = flow
        .complete_code_flow(pending, "srv-oauth", "code", "state-1")
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));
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

    let peeked = flow.pending_for("srv-oauth").await.expect("pending kept");
    assert_eq!(peeked.authorize_url, pending.authorize_url);
    assert!(
        peeked.authorize_url.contains("code_challenge_method=S256"),
        "{}",
        peeked.authorize_url
    );
    assert!(peeked.authorize_url.contains("client_id=fmcp-client"));
    assert!(peeked.authorize_url.contains(&peeked.csrf));

    // Wrong state: rejected, pending survives.
    let err = flow
        .complete_code_flow(pending.clone(), "srv-oauth", "mock-code", "wrong-state")
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));
    assert!(
        flow.pending_for("srv-oauth").await.is_some(),
        "pending must survive a state mismatch"
    );

    // Correct retry succeeds on the same pending flow.
    flow.complete_code_flow(pending.clone(), "srv-oauth", "mock-code", &pending.csrf)
        .await
        .unwrap();
    assert!(flow.pending_for("srv-oauth").await.is_none());
}

#[tokio::test]
async fn authorized_client_requires_stored_credentials() {
    let (base, _refresh, _cc) = spawn_mock_oauth().await;
    let (_dir, _repo, flow) = setup(None).await;
    let rec = record(&base, AuthMode::OAuth2Code);
    let err = flow.authorized_client(&rec).await.unwrap_err();
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::AuthRequired(_)
    ));
}
