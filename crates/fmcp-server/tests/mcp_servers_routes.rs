//! Integration tests for the upstream mcp-servers REST surface (T12).
//!
//! The router is driven through `tower::ServiceExt::oneshot` — no socket is
//! bound. Tests always assemble `AppState` through `AppStateBuilder` with a
//! real SQLite store, the real registry repo, and a real in-process echo
//! upstream (via `fmcp_mcp::fixture`) where tool data matters.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header::COOKIE};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::auth::{InMemoryBackend, PendingAuthRegistry};
use fmcp_mcp::fixture::test_support;
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::Store;
use tokio_util::sync::CancellationToken;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";
const API_KEY: &str = "sk-t12-super-secret-1";

/// Real state: temp DB, seeded admin, registry repo implementing
/// `ServerRepo`, upstream manager + oauth flow over them.
async fn test_state() -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();

    let oauth = Arc::new(test_support::oauth_flow(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    let upstreams = Arc::new(test_support::upstream_manager(repo, crypto.clone(), oauth));

    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .upstreams(upstreams)
        .build()
        .unwrap();
    (dir, router(state))
}

async fn login(router: &axum::Router) -> String {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/login")
                .header("content-type", "application/json")
                .header("host", "127.0.0.1")
                .body(Body::from(
                    json!({ "email": EMAIL, "password": PASSWORD }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "login must succeed");
    let set_cookie = resp
        .headers()
        .get("set-cookie")
        .expect("login sets fmcp_session")
        .to_str()
        .unwrap()
        .to_owned();
    set_cookie.split(';').next().unwrap().to_owned()
}

/// State with `FMCP_PUBLIC_BASE_URL` configured, for oauth2_code tests:
/// create/validation of oauth2_code requires the deployment origin.
async fn test_state_with_public_base_url() -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let cfg =
        Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://127.0.0.1:19090")]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let oauth = Arc::new(test_support::oauth_flow(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    let upstreams = Arc::new(test_support::upstream_manager(repo, crypto.clone(), oauth));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .upstreams(upstreams)
        .build()
        .unwrap();
    (dir, router(state))
}

/// Authenticated JSON request helper returning (status, body).
async fn req_json(
    router: &axum::Router,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    builder = builder.header("host", "127.0.0.1");
    builder = builder.header(COOKIE, cookie);
    let request = match body {
        Some(v) => builder
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = router.clone().oneshot(request).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

fn create_body(slug: &str, url: &str) -> Value {
    json!({
        "slug": slug,
        "name": "Echo",
        "transport": "streamable_http",
        "url": url,
        "enabled": true,
        "auth_mode": "api_key",
        "auth": {
            "api_key": { "location": "header", "name": "X-Api-Key", "value": API_KEY }
        }
    })
}

/// Bind an in-process echo upstream; returns its URL. Requests without the
/// registered key get 401 (fixture `require_header`).
async fn spawn_echo() -> String {
    fmcp_mcp::fixture::spawn_echo_http(
        CancellationToken::new(),
        Some(("X-Api-Key".into(), API_KEY.into())),
    )
    .await
}

#[tokio::test]
async fn create_list_update_delete_roundtrip() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let url = spawn_echo().await;

    // Create → 201 summary, no secret anywhere in the response.
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(create_body("srv-echo", &url)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["slug"], "srv-echo");
    assert!(created["auth"]["has_api_key"].as_bool().unwrap());
    let raw = serde_json::to_string(&created).unwrap();
    assert!(!raw.contains(API_KEY), "create response leaked the key");

    // List → contains the server, still secret-free.
    let (status, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    let list = list.as_array().expect("array");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], json!(id));
    let raw = serde_json::to_string(&list).unwrap();
    assert!(!raw.contains(API_KEY), "list response leaked the key");

    // Update name (partial PUT).
    let (status, updated) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "name": "Echo2" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["name"], "Echo2");
    assert_eq!(updated["slug"], "srv-echo", "unspecified fields unchanged");
    assert!(updated["auth"]["has_api_key"].as_bool().unwrap());

    // Delete → 204, then the list is empty and GET 404s.
    let (status, _) = req_json(
        &router,
        &cookie,
        "DELETE",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("array").len(), 0);
}

#[tokio::test]
async fn update_without_secret_keeps_previous_key() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let url = spawn_echo().await;

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(create_body("keep-key", &url)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_owned();

    // PUT without any auth/auth_config field: the stored key must survive.
    let (status, updated) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "name": "Renamed" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert!(updated["auth"]["has_api_key"].as_bool().unwrap());
    let raw = serde_json::to_string(&updated).unwrap();
    assert!(!raw.contains(API_KEY), "update response leaked the key");

    // The stored key still authenticates: status comes back Connected.
    let mut status = None;
    for _ in 0..50 {
        let (st, body) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
        assert_eq!(st, StatusCode::OK);
        let entry = body
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == json!(id))
            .expect("server listed");
        let got = entry["status"]["status"].as_str().unwrap().to_owned();
        if got == "connected" {
            status = Some(entry["status"].clone());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let status = status.expect("server reconnects with the kept key and connects");
    assert!(status["tools"].as_u64().unwrap() >= 1, "tools: {status}");
}

#[tokio::test]
async fn create_stdio_without_command_is_400() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    let body = json!({
        "slug": "no-cmd",
        "name": "NoCmd",
        "transport": "stdio",
        "enabled": false,
        "auth_mode": "none"
    });
    let (status, err) = req_json(&router, &cookie, "POST", "/api/mcp-servers", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "validation_error");
}

#[tokio::test]
async fn test_endpoint_reports_tools_count() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let url = spawn_echo().await;

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(create_body("probe-me", &url)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_owned();

    let (status, report) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {report}");
    assert_eq!(report["status"]["status"], "connected");
    assert_eq!(report["tools"].as_u64(), Some(1));
}

#[tokio::test]
async fn status_reflects_disabled_after_disable() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let url = spawn_echo().await;

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(create_body("on-off", &url)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_owned();

    // Enabled server reaches connected.
    let mut saw_connected = false;
    for _ in 0..50 {
        let (st, body) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
        assert_eq!(st, StatusCode::OK);
        let entry = body.as_array().unwrap()[0].clone();
        if entry["status"]["status"] == "connected" {
            saw_connected = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(saw_connected, "server should connect while enabled");

    // Disable → status flips to disabled.
    let (st, _) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "enabled": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, body) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(st, StatusCode::OK);
    let entry = body.as_array().unwrap()[0].clone();
    assert_eq!(entry["status"]["status"], "disabled", "entry: {entry}");
}

#[tokio::test]
async fn conflict_and_not_found() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    let (status, _) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "dup", "name": "a", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false, "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "dup", "name": "b", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false, "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "conflict");

    let (status, err) = req_json(&router, &cookie, "GET", "/api/mcp-servers/nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(err["error"]["code"], "not_found");
}

#[tokio::test]
async fn oauth2_client_credentials_requires_full_config() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    // Missing client_secret/token_url → 400, field named.
    let body = json!({
        "slug": "oauth-bad", "name": "OBad", "transport": "streamable_http",
        "url": "http://127.0.0.1:9/mcp", "enabled": false,
        "auth_mode": "oauth2_client_credentials",
        "auth": { "oauth2": { "client_id": "cid" } }
    });
    let (status, err) = req_json(&router, &cookie, "POST", "/api/mcp-servers", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "validation_error");
    assert!(
        serde_json::to_string(&err)
            .unwrap()
            .to_lowercase()
            .contains("oauth"),
        "validation names the offending field: {err}"
    );
}

/// Task 5 (oauth2_code relaxation): a record with no stored client at
/// all is valid — automatic DCR at authorize time fills it in.
#[tokio::test]
async fn create_oauth2_code_without_auth_block_succeeds() {
    let (_dir, router) = test_state_with_public_base_url().await;
    let cookie = login(&router).await;

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "dcr-no-auth", "name": "DCR", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_code"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert_eq!(created["auth"]["oauth_client_id"], Value::Null);
    assert!(
        !created["auth"]["has_oauth_client_secret"]
            .as_bool()
            .unwrap()
    );
}

#[tokio::test]
async fn create_oauth2_code_with_blank_client_id_succeeds() {
    let (_dir, router) = test_state_with_public_base_url().await;
    let cookie = login(&router).await;

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "dcr-blank", "name": "DCRBlank", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_code",
            "auth": { "oauth2": { "client_id": "" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert_eq!(created["auth"]["oauth_client_id"], json!(""));
}

/// The global callback still needs a deployment origin: without
/// `public_base_url` configured, oauth2_code stays rejected on that
/// field even though client_id is now optional.
#[tokio::test]
async fn create_oauth2_code_without_public_base_url_still_rejected() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "dcr-no-base", "name": "NoBase", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_code",
            "auth": { "oauth2": { "client_id": "cid" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {err}");
    assert_eq!(err["error"]["code"], "validation_error");
    assert!(
        serde_json::to_string(&err)
            .unwrap()
            .contains("public_base_url"),
        "validation names public_base_url: {err}"
    );
}

/// Clearing the client must be an explicit signal: a PUT that omits
/// `auth` (edit form with blank secret) keeps the stored client.
#[tokio::test]
async fn update_without_auth_keeps_stored_oauth_client() {
    let (_dir, router) = test_state_with_public_base_url().await;
    let cookie = login(&router).await;

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "keep-client", "name": "Keep", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_code",
            "auth": { "oauth2": { "client_id": "manual-cid", "client_secret": "manual-secret" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["auth"]["oauth_client_id"], json!("manual-cid"));

    let (status, updated) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "name": "Renamed" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["auth"]["oauth_client_id"], json!("manual-cid"));
    assert!(
        updated["auth"]["has_oauth_client_secret"]
            .as_bool()
            .unwrap()
    );
}

#[tokio::test]
async fn update_clear_oauth2_true_clears_stored_client() {
    let (_dir, router) = test_state_with_public_base_url().await;
    let cookie = login(&router).await;

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "clear-client", "name": "Clear", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_code",
            "auth": { "oauth2": { "client_id": "manual-cid", "client_secret": "manual-secret" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();

    let (status, updated) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "clear_oauth2": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["auth"]["oauth_client_id"], Value::Null);
    assert!(
        !updated["auth"]["has_oauth_client_secret"]
            .as_bool()
            .unwrap()
    );

    // Persisted, not just echoed: a fresh GET shows the same.
    let (status, fetched) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fetched["auth"]["oauth_client_id"], Value::Null);
}

/// /ship test gap L4: an explicit clear wins over an `auth` block sent
/// in the same update, and `clear_oauth2: false` preserves the client.
#[tokio::test]
async fn update_clear_oauth2_semantics() {
    let (_dir, router) = test_state_with_public_base_url().await;
    let cookie = login(&router).await;

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "clear-sem", "name": "ClearSem", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_code",
            "auth": { "oauth2": { "client_id": "manual-cid", "client_secret": "manual-secret" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();

    // clear_oauth2:false preserves the stored client.
    let (status, kept) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "clear_oauth2": false, "name": "Kept" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {kept}");
    assert_eq!(kept["auth"]["oauth_client_id"], json!("manual-cid"));

    // clear_oauth2:true wins over a simultaneously supplied auth block.
    let (status, cleared) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({
            "clear_oauth2": true,
            "auth": { "oauth2": { "client_id": "other-cid", "client_secret": "other-secret" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {cleared}");
    assert_eq!(cleared["auth"]["oauth_client_id"], Value::Null);
    assert!(
        !cleared["auth"]["has_oauth_client_secret"]
            .as_bool()
            .unwrap()
    );
}

#[tokio::test]
async fn create_with_clear_oauth2_true_is_rejected() {
    let (_dir, router) = test_state_with_public_base_url().await;
    let cookie = login(&router).await;

    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "bad-clear", "name": "BadClear", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_code", "clear_oauth2": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {err}");
    assert_eq!(err["error"]["code"], "validation_error");
    assert!(
        serde_json::to_string(&err)
            .unwrap()
            .contains("clear_oauth2"),
        "validation names clear_oauth2: {err}"
    );
}

/// The relaxation is oauth2_code-only: client_credentials still
/// demands client_id + client_secret + token_url.
#[tokio::test]
async fn create_oauth2_client_credentials_still_requires_full_config() {
    let (_dir, router) = test_state_with_public_base_url().await;
    let cookie = login(&router).await;

    // Blank client_id → rejected on client_id.
    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "cc-blank", "name": "CCBlank", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_client_credentials",
            "auth": { "oauth2": {
                "client_id": "", "client_secret": "s",
                "token_url": "https://example.com/token"
            } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {err}");
    assert!(
        serde_json::to_string(&err).unwrap().contains("client_id"),
        "validation names client_id: {err}"
    );

    // No oauth2 block at all → rejected on auth.oauth2.
    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "cc-none", "name": "CCNone", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_client_credentials"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {err}");
    assert!(
        serde_json::to_string(&err).unwrap().contains("oauth2"),
        "validation names oauth2: {err}"
    );
}

#[tokio::test]
async fn create_saves_a_record() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "kept", "name": "K", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false, "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert_eq!(created["slug"], "kept");

    // The write persisted and is applied (one record).
    let (status, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1, "write is kept");
}

/// Acceptance: when the supervisor cannot apply a persisted change, the
/// response is 500 `saved_not_applied` and the row stays in the registry.
/// The supervisor here reads a second, empty store, so `apply_change`
/// cannot find the record the handlers just wrote.
#[tokio::test]
async fn write_succeeds_but_apply_failure_is_500() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let other_crypto = Arc::new(Crypto::resolve(None, other.path()).unwrap());
    let other_store = Store::open(&other.path().join("fmcp.sqlite"))
        .await
        .unwrap();
    let detached_repo = fmcp_store::McpServersRepo::new(other_store.pool().clone(), other_crypto);
    let oauth = Arc::new(test_support::oauth_flow(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let upstreams = Arc::new(test_support::upstream_manager(
        detached_repo,
        crypto.clone(),
        oauth,
    ));

    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .upstreams(upstreams)
        .build()
        .unwrap();
    let router = router(state);

    let cookie = login(&router).await;
    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "applied-not", "name": "A", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": true, "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "body: {err}");
    assert_eq!(err["error"]["code"], "saved_not_applied");

    // The DB write is kept even though the supervisor notification failed.
    let (status, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1, "write survives");
}

/// Fetcher that only counts: a probe must never call it.
#[derive(Default)]
struct CountingFetcher(std::sync::atomic::AtomicUsize);

impl CountingFetcher {
    fn calls(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl fmcp_mcp::connect::runtime::Fetcher for CountingFetcher {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: std::time::Duration,
    ) -> Result<Vec<u8>, fmcp_mcp::connect::runtime::FetchError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Vec::new())
    }
}

/// State whose manager carries a counting-fetcher runtime service rooted
/// in `dir`, so probe tests can prove no download is ever triggered.
async fn test_state_with_runtime(
    runtime: fmcp_mcp::connect::runtime::RuntimeService,
) -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let oauth = Arc::new(test_support::oauth_flow(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    let upstreams = Arc::new(test_support::upstream_manager(repo, crypto.clone(), oauth));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .upstreams(upstreams)
        .runtime(runtime)
        .build()
        .unwrap();
    (dir, router(state))
}

#[tokio::test]
async fn stdio_view_reports_command_status_and_http_view_does_not() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    let (status, stdio) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "s", "name": "S", "transport": "stdio",
            "command": "fmcp-no-such-launcher-xyz", "enabled": false, "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {stdio}");
    let id = stdio["id"].as_str().unwrap().to_owned();
    let (status, body) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["command_status"], "missing");
    assert!(
        body["command_detail"]
            .as_str()
            .unwrap()
            .contains("fmcp-no-such-launcher-xyz"),
        "detail names the command: {body}"
    );

    let (status, http) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "h", "name": "H", "transport": "streamable_http",
            "url": "https://example.com/mcp", "enabled": false, "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {http}");
    let id = http["id"].as_str().unwrap().to_owned();
    let (status, body) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.get("command_status").is_none(),
        "http records carry no command status: {body}"
    );
    assert!(
        body.get("command_detail").is_none(),
        "http records carry no command detail: {body}"
    );
}

#[tokio::test]
async fn create_and_update_responses_carry_command_status_for_stdio() {
    // The write responses must carry the same probe fields as GET:
    // the admin form paints the status line straight off the
    // create/update reply without a refetch.
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "cu", "name": "CU", "transport": "stdio",
            "command": "fmcp-no-such-launcher-xyz", "enabled": false, "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert_eq!(created["command_status"], "missing", "create: {created}");
    assert!(
        created["command_detail"]
            .as_str()
            .unwrap()
            .contains("fmcp-no-such-launcher-xyz"),
        "create detail names the command: {created}"
    );
    let id = created["id"].as_str().unwrap().to_owned();

    let (status, updated) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "command": "fmcp-no-such-launcher-xyz" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["command_status"], "missing", "update: {updated}");
    assert!(
        updated["command_detail"]
            .as_str()
            .unwrap()
            .contains("fmcp-no-such-launcher-xyz"),
        "update detail names the command: {updated}"
    );
}

#[tokio::test]
async fn preview_probe_answers_without_downloading() {
    let counter = Arc::new(CountingFetcher::default());
    let runtime = fmcp_mcp::connect::runtime::RuntimeService::for_test_enabled("/nonexistent-root")
        .with_fetcher(counter.clone());
    let (_dir, router) = test_state_with_runtime(runtime).await;
    let cookie = login(&router).await;
    let (status, body) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers/command-status",
        Some(json!({"transport": "stdio", "command": "fmcp-no-such-launcher-xyz"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["status"], "missing");
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .contains("fmcp-no-such-launcher-xyz"),
        "detail names the command: {body}"
    );
    assert_eq!(counter.calls(), 0, "a probe must never spend bandwidth");
}

#[tokio::test]
async fn preview_probe_requires_admin_auth() {
    let (_dir, router) = test_state().await;
    // No cookie at all: the probe endpoint is admin-gated like every
    // other /api/mcp-servers route.
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/mcp-servers/command-status")
                .header("content-type", "application/json")
                .header("host", "127.0.0.1")
                .body(Body::from(
                    json!({"transport": "stdio", "command": "npx"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    // A garbage cookie is equally refused.
    let (status, _) = req_json(
        &router,
        "fmcp_session=not-a-real-session",
        "POST",
        "/api/mcp-servers/command-status",
        Some(json!({"transport": "stdio", "command": "npx"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn preview_probe_stdio_without_command_is_400() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    for body in [
        json!({"transport": "stdio"}),
        json!({"transport": "stdio", "command": "  "}),
    ] {
        let (status, err) = req_json(
            &router,
            &cookie,
            "POST",
            "/api/mcp-servers/command-status",
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body: {err}");
        assert_eq!(err["error"]["code"], "validation_error");
    }
}

#[tokio::test]
async fn preview_probe_without_command_non_stdio_is_missing_no_command_given() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    for body in [
        json!({}),
        json!({"transport": "streamable_http"}),
        json!({"transport": "streamable_http", "command": "  "}),
    ] {
        let (status, resp) = req_json(
            &router,
            &cookie,
            "POST",
            "/api/mcp-servers/command-status",
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body: {resp}");
        assert_eq!(resp["status"], "missing", "{resp}");
        assert_eq!(resp["detail"], "no command given", "{resp}");
    }
}

#[tokio::test]
async fn list_view_carries_command_status_for_stdio_records() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let (status, _) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "lists", "name": "Lists", "transport": "stdio",
            "command": "fmcp-no-such-launcher-xyz", "enabled": false, "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    let rows = list.as_array().expect("list array");
    assert_eq!(rows.len(), 1, "{list}");
    assert_eq!(rows[0]["command_status"], "missing", "{list}");
    assert!(
        rows[0]["command_detail"]
            .as_str()
            .unwrap()
            .contains("fmcp-no-such-launcher-xyz"),
        "LIST probe detail names the command: {list}"
    );
}

#[tokio::test]
async fn reserved_slug_is_rejected_by_server_create_and_update() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let url = spawn_echo().await;
    let expected = json!({
        "error": {
            "code": "validation_error",
            "message": "validation error: slug: reserved endpoint segment"
        }
    });

    for slug in ["sse", "messages"] {
        let (status, body) = req_json(
            &router,
            &cookie,
            "POST",
            "/api/mcp-servers",
            Some(create_body(slug, &url)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "slug {slug}: {body}");
        assert_eq!(body, expected, "slug {slug}");
    }

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(create_body("reserved-ok", &url)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().expect("id");

    let (status, body) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "slug": "sse" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body, expected);

    let (status, stored) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        stored["slug"], "reserved-ok",
        "failed rename keeps the slug"
    );
}

// --- Disconnect (credential lifecycle) --------------------------------------

/// State whose OAuthFlow shares the store token backend, returned so
/// tests can seed and inspect the `oauth_credentials` row.
async fn disconnect_state() -> (
    tempfile::TempDir,
    axum::Router,
    fmcp_server::AppState,
    std::sync::Arc<fmcp_mcp::auth::OAuthFlow>,
) {
    let dir = tempfile::tempdir().unwrap();
    let cfg =
        Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://127.0.0.1:19090")]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    let oauth = Arc::new(test_support::oauth_flow(
        fmcp_store::OAuthCredentialRepo::new(store.pool().clone(), crypto.clone()),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let upstreams = Arc::new(test_support::upstream_manager(
        repo,
        crypto.clone(),
        oauth.clone(),
    ));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .upstreams(upstreams)
        .oauth_flow(oauth.clone())
        .build()
        .unwrap();
    let router = router(state.clone());
    (dir, router, state, oauth)
}

async fn token_row(
    state: &fmcp_server::AppState,
    id: &str,
) -> Option<fmcp_mcp::types::StoredCredentials> {
    fmcp_store::OAuthCredentialRepo::new(state.store.pool().clone(), state.crypto.clone())
        .load(id)
        .await
        .unwrap()
}

async fn seed_token(state: &fmcp_server::AppState, id: &str) {
    fmcp_store::OAuthCredentialRepo::new(state.store.pool().clone(), state.crypto.clone())
        .save(
            id,
            &fmcp_mcp::types::StoredCredentials {
                client_id: "fmcp-client".into(),
                client_secret: None,
                access_token: "tok-seed".into(),
                refresh_token: Some("refresh-seed".into()),
                expires_at: "2000-01-01T00:00:00Z".into(),
                scope: None,
                token_type: Some("Bearer".into()),
            },
        )
        .await
        .unwrap();
}

async fn disconnect(router: &axum::Router, cookie: Option<&str>, id: &str) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("/api/mcp-servers/{id}/disconnect"))
        .header("host", "127.0.0.1");
    if let Some(cookie) = cookie {
        builder = builder.header(COOKIE, cookie);
    }
    let resp = router
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

/// Wait (bounded) for the supervisor to publish `pred`.
async fn wait_status(
    state: &fmcp_server::AppState,
    id: &str,
    pred: impl Fn(&fmcp_mcp::types::ServerStatus) -> bool,
) -> fmcp_mcp::types::ServerStatus {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(s) = state.upstreams.status(id)
            && pred(&s)
        {
            return s;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "status never matched; last = {:?}",
            state.upstreams.status(id)
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn disconnect_oauth2_code_clears_token_and_needs_reauth() {
    let (_dir, router, state, _oauth) = disconnect_state().await;
    let cookie = login(&router).await;
    // Enabled oauth2_code server whose upstream refuses the connection:
    // after the token is gone the connect fails auth.
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "disc-code", "name": "D", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": true, "auth_mode": "oauth2_code",
            "auth": { "oauth2": { "client_id": "fmcp-client", "scopes": ["read"] } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    seed_token(&state, &id).await;
    assert!(token_row(&state, &id).await.is_some());

    let (status, view) = disconnect(&router, Some(&cookie), &id).await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert!(
        token_row(&state, &id).await.is_none(),
        "token row must be gone"
    );
    let s = wait_status(&state, &id, |s| {
        matches!(s, fmcp_mcp::types::ServerStatus::NeedsReauth)
    })
    .await;
    assert!(matches!(s, fmcp_mcp::types::ServerStatus::NeedsReauth));

    // Idempotent: clearing nothing still 200s.
    let (status, _) = disconnect(&router, Some(&cookie), &id).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn disconnect_client_credentials_keeps_oauth_client() {
    let (_dir, router, state, _oauth) = disconnect_state().await;
    let cookie = login(&router).await;
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "disc-cc", "name": "D", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false,
            "auth_mode": "oauth2_client_credentials",
            "auth": { "oauth2": { "client_id": "cc-client", "client_secret": "cc-secret", "token_url": "http://127.0.0.1:9/token" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    seed_token(&state, &id).await;

    let (status, view) = disconnect(&router, Some(&cookie), &id).await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert!(token_row(&state, &id).await.is_none());
    // The stored OAuth client survives.
    let rec = state.mcp_servers_repo().get(&id).await.unwrap().unwrap();
    let oauth = rec.auth_config.oauth2.expect("oauth client kept");
    assert_eq!(oauth.client_id, "cc-client");
    assert_eq!(oauth.client_secret.as_deref(), Some("cc-secret"));
}

#[tokio::test]
async fn disconnect_api_key_clears_value_keeps_headers() {
    let (_dir, router, state, _oauth) = disconnect_state().await;
    let cookie = login(&router).await;
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "disc-key", "name": "D", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false, "auth_mode": "api_key",
            "auth": {
                "api_key": { "location": "header", "name": "X-Custom-Key", "value": "sk-live" },
                "headers": { "X-Tenant": "t1" }
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();

    let (status, view) = disconnect(&router, Some(&cookie), &id).await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert_eq!(view["auth"]["has_api_key"], json!(false));
    let rec = state.mcp_servers_repo().get(&id).await.unwrap().unwrap();
    assert!(rec.auth_config.api_key.is_none(), "key value must be gone");
    assert_eq!(rec.auth_config.headers.get("X-Tenant").unwrap(), "t1");
}

#[tokio::test]
async fn disconnect_disabled_server_stays_disabled() {
    let (_dir, router, state, _oauth) = disconnect_state().await;
    let cookie = login(&router).await;
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "disc-off", "name": "D", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false, "auth_mode": "oauth2_code",
            "auth": { "oauth2": { "client_id": "fmcp-client" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    seed_token(&state, &id).await;

    let (status, view) = disconnect(&router, Some(&cookie), &id).await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert_eq!(view["status"]["status"], json!("disabled"));
    assert!(token_row(&state, &id).await.is_none());
}

#[tokio::test]
async fn disconnect_rejects_unknown_none_mode_and_missing_cookie() {
    let (_dir, router, state, _oauth) = disconnect_state().await;
    let cookie = login(&router).await;

    let (status, body) = disconnect(&router, Some(&cookie), "no-such-id").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "disc-none", "name": "N", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": false, "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    let (status, body) = disconnect(&router, Some(&cookie), &id).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("auth_mode"),
        "error must name auth_mode: {body}"
    );

    let (status, _) = disconnect(&router, None, &id).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let _ = state;
}
