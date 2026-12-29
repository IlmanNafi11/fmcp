//! U4 proof: `GET /api/catalog` shape and the empty default.
//!
//! The catalog is a static picker: every entry carries `category`,
//! `auth_detail` and `endpoint`, and `configured` comes from the slug
//! registry. A fresh database has zero servers, so nothing is configured
//! until an admin adds it.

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
use fmcp_server::{AppState, AppStateBuilder, router};
use fmcp_store::Store;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";

async fn test_state() -> (tempfile::TempDir, AppState, axum::Router) {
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
    let app = router(state.clone());
    (dir, state, app)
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
    assert_eq!(resp.status(), StatusCode::OK);
    resp.headers()
        .get("set-cookie")
        .expect("session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

async fn req_json(
    router: &axum::Router,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "127.0.0.1")
        .header(COOKIE, cookie);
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

#[tokio::test]
async fn nine_columns_of_shape_on_every_entry() {
    let (_dir, _state, router) = test_state().await;
    let cookie = login(&router).await;
    let (status, body) = req_json(&router, &cookie, "GET", "/api/catalog", None).await;
    assert_eq!(status, StatusCode::OK);
    let entries = body.as_array().expect("catalog array");
    assert_eq!(entries.len(), 8, "eight built-in entries");

    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    for entry in entries {
        let slug = entry["slug"].as_str().expect("slug");
        let category = entry["category"]
            .as_str()
            .unwrap_or_else(|| panic!("{slug}: category"));
        assert!(
            ["code", "docs", "design", "issues", "search"].contains(&category),
            "{slug}: unknown category {category}"
        );
        *counts.entry(category.to_owned()).or_default() += 1;
        let detail = entry["auth_detail"]
            .as_str()
            .unwrap_or_else(|| panic!("{slug}: auth_detail"));
        assert!(!detail.is_empty(), "{slug}: empty auth_detail");
        // auth_detail must describe the implemented mode, never a value.
        let mode = entry["auth_mode"].as_str().expect("auth_mode");
        let expected_prefix = match mode {
            "none" => "None",
            "api_key" => "API key",
            "oauth2_client_credentials" => "OAuth 2.0",
            "oauth2_code" => "OAuth 2.",
            other => panic!("{slug}: unknown auth_mode {other}"),
        };
        assert!(
            detail.starts_with(expected_prefix),
            "{slug}: auth_detail {detail:?} does not match mode {mode}"
        );
        let endpoint = entry["endpoint"].as_str().expect("endpoint");
        assert!(!endpoint.is_empty(), "{slug}: empty endpoint");
        match entry["transport"].as_str().unwrap() {
            "streamable_http" | "sse" => assert!(
                endpoint.starts_with("https://"),
                "{slug}: HTTP endpoint {endpoint}"
            ),
            "stdio" => assert!(entry["url"].is_null(), "{slug}: STDIO entry carries a url"),
            other => panic!("{slug}: unknown transport {other}"),
        }
        assert_eq!(
            entry["configured"],
            json!(false),
            "{slug}: a fresh database configures nothing"
        );
    }
    // The dialog's pills read exactly these counts.
    assert_eq!(counts["code"], 2);
    assert_eq!(counts["docs"], 2);
    assert_eq!(counts["design"], 1);
    assert_eq!(counts["issues"], 2);
    assert_eq!(counts["search"], 1);
}

#[tokio::test]
async fn fresh_boot_leaves_the_server_table_empty() {
    let (_dir, state, router) = test_state().await;
    let cookie = login(&router).await;

    let (status, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        list.as_array().map(Vec::len),
        Some(0),
        "a fresh database has no servers: {list}"
    );
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mcp_servers")
        .fetch_one(state.store.pool())
        .await
        .unwrap();
    assert_eq!(rows, 0, "no catalog row is seeded into mcp_servers");
}

#[tokio::test]
async fn adding_from_the_catalog_is_the_only_way_a_row_appears() {
    let (_dir, _state, router) = test_state().await;
    let cookie = login(&router).await;

    let (status, body) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "context7",
            "name": "Context7",
            "transport": "streamable_http",
            "url": "https://mcp.context7.com/mcp",
            "auth_mode": "api_key",
            "auth": { "api_key": { "location": "header", "name": "CONTEXT7_API_KEY", "value": "c7-key" } },
            "enabled": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "add: {body}");

    // The table now has exactly that one row, and only its slug flips.
    let (status, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().map(Vec::len), Some(1), "one row: {list}");

    let (status, catalog) = req_json(&router, &cookie, "GET", "/api/catalog", None).await;
    assert_eq!(status, StatusCode::OK);
    let configured: Vec<&str> = catalog
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["configured"] == json!(true))
        .map(|e| e["slug"].as_str().unwrap())
        .collect();
    assert_eq!(configured, vec!["context7"], "only the added slug");
}

/// A VMCP owns slugs too: the catalog reports `configured` for the word,
/// because `/mcp/{slug}` would resolve to the virtual MCP.
#[tokio::test]
async fn a_vmcp_slug_also_counts_as_configured() {
    let (_dir, state, router) = test_state().await;
    let cookie = login(&router).await;

    let vrepo = fmcp_store::VirtualRepo::new(state.store.pool().clone());
    vrepo
        .create_vmcp(
            &fmcp_store::r#virtual::NewVmcp {
                slug: "exa".into(),
                name: "Exa (mixed)".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();

    let (status, catalog) = req_json(&router, &cookie, "GET", "/api/catalog", None).await;
    assert_eq!(status, StatusCode::OK);
    let exa = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["slug"] == "exa")
        .unwrap();
    assert_eq!(exa["configured"], json!(true), "vmcp owns the slug");
}
