//! Integration tests for the built-in MCP catalog (T13).
//!
//! The router is driven through `tower::ServiceExt::oneshot` — no socket is
//! bound. The catalog is static: adding a server is the only way a slug
//! becomes `configured`, so these tests create rows instead of relying on a
//! boot seed.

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

#[path = "support/query_log.rs"]
mod query_log;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";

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
    fmcp_server::boot::run_boot(&state).await.unwrap();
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

async fn req_json(
    router: &axum::Router,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = match body {
        Some(v) => Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1")
            .header(COOKIE, cookie)
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1")
            .header(COOKIE, cookie)
            .body(Body::empty())
            .unwrap(),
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

async fn catalog_entry(router: &axum::Router, cookie: &str, slug: &str) -> Value {
    let (status, body) = req_json(router, cookie, "GET", "/api/catalog", None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    body.as_array()
        .unwrap()
        .iter()
        .find(|e| e["slug"] == slug)
        .unwrap_or_else(|| panic!("catalog entry {slug} missing"))
        .clone()
}

/// A fresh database serves the catalog with nothing configured: boot no
/// longer seeds `mcp_servers`.
#[tokio::test]
async fn fresh_database_has_eight_unconfigured_entries() {
    let _serial = query_log::serial().await;
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let (status, body) = req_json(&router, &cookie, "GET", "/api/catalog", None).await;
    assert_eq!(status, StatusCode::OK);
    let entries = body.as_array().expect("catalog is a JSON array");
    assert_eq!(entries.len(), 8, "exactly eight built-in entries: {body}");
    for slug in [
        "canva", "notion", "context7", "exa", "shadcn", "github", "linear", "trello",
    ] {
        let e = entries
            .iter()
            .find(|e| e["slug"] == slug)
            .unwrap_or_else(|| panic!("{slug} missing"));
        assert!(
            e["name"].as_str().is_some_and(|n| !n.is_empty()),
            "{slug} carries a display name"
        );
        assert!(
            !e["configured"].as_bool().unwrap(),
            "{slug} must not be configured on a fresh database"
        );
    }
}

#[tokio::test]
async fn unauthenticated_catalog_is_401() {
    let _serial = query_log::serial().await;
    let (_dir, router) = test_state().await;
    let resp = router
        .oneshot(
            Request::builder()
                .uri("/api/catalog")
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn configured_reflects_the_registry_row() {
    let _serial = query_log::serial().await;
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    // Add the github entry from the catalog (a local echo upstream stands in
    // for the real one, which needs a PAT).
    let url = fmcp_mcp::fixture::spawn_echo_http(CancellationToken::new(), None).await;
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "github",
            "name": "GitHub (local)",
            "transport": "streamable_http",
            "url": url,
            "auth_mode": "api_key",
            "auth": { "api_key": { "location": "header", "name": "Authorization", "value": "pat-t13" } },
            "enabled": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "catalog add: {created}");

    let e = catalog_entry(&router, &cookie, "github").await;
    assert!(
        e["configured"].as_bool().unwrap(),
        "github is now configured"
    );
    // A second add of the same slug is a conflict, never a duplicate row.
    let (st, _) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "github",
            "name": "GitHub again",
            "transport": "streamable_http",
            "url": "http://127.0.0.1:1/mcp",
            "auth_mode": "none",
            "enabled": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "duplicate slug must 409");
    let (st, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(st, StatusCode::OK);
    let githubs: Vec<&Value> = list
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["slug"] == "github")
        .collect();
    assert_eq!(githubs.len(), 1, "PUT by slug updates, never duplicates");
}

#[tokio::test]
async fn configured_reflects_a_disabled_row() {
    let _serial = query_log::serial().await;
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    // Disabled but present → configured stays true (it exists, it is off).
    let (status, body) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "exa",
            "name": "Exa (off)",
            "transport": "streamable_http",
            "url": "http://127.0.0.1:1/mcp",
            "auth_mode": "api_key",
            "auth": { "api_key": { "location": "query", "name": "exaApiKey", "value": "exa-key-t13" } },
            "enabled": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create body: {body}");
    let e = catalog_entry(&router, &cookie, "exa").await;
    assert!(e["configured"].as_bool().unwrap());
}

#[tokio::test]
async fn unknown_slug_put_is_404() {
    let _serial = query_log::serial().await;
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let (status, _) = req_json(
        &router,
        &cookie,
        "PUT",
        "/api/mcp-servers/by-slug/nope",
        Some(json!({ "name": "x" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Ship#2 B4: Trello was never probe-verified (discovery 503), so the
/// API must surface `verified_at: null` for it — never an empty string
/// the UI would render as a bare "Verified ".
#[tokio::test]
async fn trello_verified_at_is_null_not_empty() {
    let _serial = query_log::serial().await;
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let trello = catalog_entry(&router, &cookie, "trello").await;
    assert!(
        trello["verified_at"].is_null(),
        "trello verified_at must be null, got {}",
        trello["verified_at"]
    );
    // Verified entries keep their real stamp.
    let linear = catalog_entry(&router, &cookie, "linear").await;
    assert!(
        linear["verified_at"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "linear verified_at must be a timestamp, got {}",
        linear["verified_at"]
    );
}

/// (N4/N15) The catalog's `configured` flags come from one claimed-slug set,
/// not one `EXISTS` per entry.
#[tokio::test]
async fn catalog_costs_one_statement_however_many_entries() {
    let _serial = query_log::exclusive().await;
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    query_log::log().settled_count("").await;
    query_log::log().clear();
    let (status, body) = req_json(&router, &cookie, "GET", "/api/catalog", None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body.as_array().map(Vec::len), Some(8));
    let queries = query_log::log().settled_count("endpoint_slugs").await;
    assert_eq!(
        queries,
        1,
        "GET /api/catalog must read the claimed slugs once: {:?}",
        query_log::log().sql()
    );
}
