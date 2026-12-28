//! Integration tests for the verify-harness debug seam (plan K3).
//!
//! The route exists only with `--features test-fixtures`; the default
//! build's 404 behavior and the unauthenticated 401 are pinned in
//! `guard_routes.rs`. These tests exercise the authenticated response
//! shape: client cache size, per-server session count, and the managed
//! stdio home flag.

#![cfg(feature = "test-fixtures")]

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header::COOKIE};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use fmcp_auth::AuthService;
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::Store;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";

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

async fn get_debug(router: &axum::Router, cookie: Option<&str>) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method("GET")
        .uri("/api/debug/upstreams")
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

fn record(id: &str, slug: &str) -> McpServerRecord {
    McpServerRecord {
        id: id.into(),
        slug: slug.into(),
        name: slug.into(),
        transport: Transport::Stdio,
        url: None,
        command: Some("fmcp-test-echo-mcp".into()),
        args: vec![],
        env: Default::default(),
        auth_mode: AuthMode::None,
        auth_config: AuthConfig::default(),
        enabled: true,
        created_at: "2026-12-09T00:00:00Z".into(),
        updated_at: "2026-12-09T00:00:00Z".into(),
        verified_at: None,
    }
}

#[tokio::test]
async fn debug_upstreams_reports_clients_sessions_and_stdio_home() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_str().unwrap().to_owned();
    let cfg = Config::from_parts(None, &[("FMCP_DATA_DIR", &data_dir)]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth)
        .build()
        .unwrap();

    let repo = state.mcp_servers_repo();
    repo.insert(&record("srv-home", "home-echo")).await.unwrap();
    repo.insert(&record("srv-plain", "plain-echo"))
        .await
        .unwrap();
    // The runtime root is `<data>/runtimes`, so a server's managed home
    // is `<data>/stdio-homes/<id>`; create it for one server only.
    std::fs::create_dir_all(dir.path().join("stdio-homes").join("srv-home")).unwrap();

    let router = router(state);

    let (status, _body) = get_debug(&router, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let cookie = login(&router).await;
    let (status, body) = get_debug(&router, Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(
        body["clients"].as_u64().is_some(),
        "clients must be a numeric cache size: {body}"
    );
    let servers = body["servers"].as_array().expect("servers is an array");
    let home = servers
        .iter()
        .find(|s| s["id"] == "srv-home")
        .expect("srv-home present");
    assert_eq!(home["slug"], "home-echo");
    assert_eq!(home["sessions"], 0);
    assert_eq!(home["stdio_home"], true);
    let plain = servers
        .iter()
        .find(|s| s["id"] == "srv-plain")
        .expect("srv-plain present");
    assert_eq!(plain["sessions"], 0);
    assert_eq!(plain["stdio_home"], false);
}
