//! Host/Origin guard integration tests (ship-fix batch).
//!
//! The router is driven through `tower::ServiceExt::oneshot` — no socket.
//! Guard contract: evil or absent `Host` → 403 on `/api/*`; loopback
//! `Host` passes (401 unauthenticated); mutating requests with an evil
//! `Origin` → 403; matching `Origin` passes; `/health` and `/mcp` are
//! exempted.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use fmcp_auth::AuthService;
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::Store;
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";

async fn test_router() -> (tempfile::TempDir, axum::Router) {
    test_router_with_config(Config::from_parts(None, &[]).unwrap()).await
}

async fn test_router_with_config(cfg: Config) -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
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
    (dir, router(state))
}

async fn send(
    router: axum::Router,
    method: &str,
    uri: &str,
    host: Option<&str>,
    origin: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(host) = host {
        req = req.header("Host", host);
    }
    if let Some(origin) = origin {
        req = req.header("Origin", origin);
    }
    let req = if method == "POST" {
        req.header("Content-Type", "application/json")
            .body(Body::from(
                json!({ "email": EMAIL, "password": PASSWORD }).to_string(),
            ))
            .unwrap()
    } else {
        req.body(Body::empty()).unwrap()
    };
    let resp = router.oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

/// Raw variant: returns status, headers, and body bytes for header and
/// oversized-body assertions that `send` (JSON) cannot express.
async fn send_raw(
    router: axum::Router,
    method: &str,
    uri: &str,
    host: Option<&str>,
    body: Vec<u8>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(host) = host {
        req = req.header("Host", host);
    }
    let req = req
        .header("Content-Type", "application/json")
        .body(Body::from(body))
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, headers, bytes.to_vec())
}

/// K3: the leak-proof seam is a feature build, never the default one.
/// Compiled without `test-fixtures`, the route must not exist at all
/// (404, not 401 — nothing is mounted behind the guard); compiled with
/// it, it is an admin-authenticated `/api` route. The default
/// `cargo test --workspace` exercises the first half; the feature run
/// (`cargo test -p fmcp-server --features test-fixtures --test guard_routes`)
/// exercises the second.
#[tokio::test]
async fn debug_upstreams_route_only_exists_under_test_fixtures() {
    let (_dir, router) = test_router().await;
    let (status, body) = send(
        router,
        "GET",
        "/api/debug/upstreams",
        Some("localhost:4321"),
        None,
    )
    .await;
    #[cfg(not(feature = "test-fixtures"))]
    {
        assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
        assert_eq!(body["error"]["code"], "not_found");
    }
    #[cfg(feature = "test-fixtures")]
    {
        assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");
        assert_eq!(body["error"]["code"], "invalid_credentials");
    }
}

#[tokio::test]
async fn evil_host_on_api_me_is_403() {
    let (_dir, router) = test_router().await;
    let (status, body) = send(router, "GET", "/api/me", Some("evil.example.com"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");
    assert_eq!(body["error"]["code"], "forbidden");
}

#[tokio::test]
async fn loopback_host_passes_guard_to_401() {
    let (_dir, router) = test_router().await;
    let (status, body) = send(router, "GET", "/api/me", Some("localhost:4321"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");
    assert_eq!(body["error"]["code"], "invalid_credentials");
}

#[tokio::test]
async fn absent_host_is_403() {
    // A request without `Host` cannot be told apart from a rebinding
    // probe; HTTP/1.1 clients always send one, so reject outright.
    let (_dir, router) = test_router().await;
    let (status, body) = send(router, "GET", "/api/me", None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");
    assert_eq!(body["error"]["code"], "forbidden");
}

#[tokio::test]
async fn evil_origin_on_login_is_403() {
    let (_dir, router) = test_router().await;
    let (status, body) = send(
        router,
        "POST",
        "/api/login",
        Some("localhost:4321"),
        Some("https://evil.example.com"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");
    assert_eq!(body["error"]["code"], "forbidden");
}

#[tokio::test]
async fn matching_origin_on_login_passes() {
    let (_dir, router) = test_router().await;
    let (status, body) = send(
        router,
        "POST",
        "/api/login",
        Some("localhost:4321"),
        Some("http://localhost:4321"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body, json!({ "email": EMAIL, "public_base_url": null }));
}

#[tokio::test]
async fn evil_origin_on_get_is_not_guarded() {
    // Origin check applies to mutating methods only.
    let (_dir, router) = test_router().await;
    let (status, body) = send(
        router,
        "GET",
        "/api/me",
        Some("localhost:4321"),
        Some("https://evil.example.com"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");
}

#[tokio::test]
async fn health_exempt_from_host_guard() {
    let (_dir, router) = test_router().await;
    let (status, body) = send(router, "GET", "/health", Some("evil.example.com"), None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn evil_origin_on_put_patch_delete_is_403() {
    // The Origin check covers every mutating method, not only POST.
    let (_dir, router) = test_router().await;
    for method in ["PUT", "PATCH", "DELETE"] {
        let (status, body) = send(
            router.clone(),
            method,
            "/api/me",
            Some("localhost:4321"),
            Some("https://evil.example.com"),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} body: {body}");
        assert_eq!(body["error"]["code"], "forbidden", "{method}");
    }
}

#[tokio::test]
async fn mcp_exempt_from_admin_host_guard() {
    // `/mcp` carries its own guard. With a valid loopback Host but no
    // credentials, the request must pass the ADMIN guard (exempt) and
    // fail at mount auth with 401 invalid_api_key — a 403 "forbidden"
    // here would mean the exemption regressed (or the mount rejected
    // the host, which loopback must not).
    let (_dir, router) = test_router().await;
    let (status, body) = send(router, "POST", "/mcp", Some("127.0.0.1"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");
    assert_eq!(body["error"]["code"], "invalid_api_key", "body: {body}");
}

// Regression (/ship test gaps): a config-trusted public hostname must be
// accepted over HTTP (behind a TLS proxy), not 403'd. Zero HTTP-level
// coverage of the trusted path existed before this test.
#[tokio::test]
async fn trusted_public_host_passes_guard_over_http() {
    let cfg =
        Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "https://mcp.example.com")]).unwrap();
    let (_dir, router) = test_router_with_config(cfg).await;
    let (status, _headers, body) = send_raw(
        router,
        "GET",
        "/api/me",
        Some("mcp.example.com"),
        Vec::new(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "trusted host must pass the guard to auth: {}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn hsts_and_nosniff_headers_present_on_api_responses() {
    let (_dir, router) = test_router().await;
    let (status, headers, _body) =
        send_raw(router, "GET", "/api/me", Some("localhost:4321"), Vec::new()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let hsts = headers
        .get("strict-transport-security")
        .expect("HSTS header from the global layer");
    assert!(hsts.to_str().unwrap().contains("max-age=31536000"));
    let nosniff = headers
        .get("x-content-type-options")
        .expect("nosniff header from the global layer");
    assert_eq!(nosniff, "nosniff");
}

#[tokio::test]
async fn oversized_body_is_413() {
    let (_dir, router) = test_router().await;
    // The cap is 1 MiB; send just over it.
    let big = vec![b'x'; 1024 * 1024 + 1];
    let (status, _headers, body) =
        send_raw(router, "POST", "/api/login", Some("localhost:4321"), big).await;
    assert_eq!(
        status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "body: {}",
        String::from_utf8_lossy(&body)
    );
}
