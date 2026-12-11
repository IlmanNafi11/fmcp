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
use fmcp_mcp::auth::{InMemoryBackend, OAuthFlow, PendingAuthRegistry};
use fmcp_mcp::manager::UpstreamManager;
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

    let oauth = Arc::new(OAuthFlow::new(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    let upstreams = Arc::new(UpstreamManager::new(repo, crypto.clone(), oauth));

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
    let oauth = Arc::new(OAuthFlow::new(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let upstreams = Arc::new(UpstreamManager::new(detached_repo, crypto.clone(), oauth));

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
