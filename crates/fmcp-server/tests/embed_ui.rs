//! Integration tests for embedded-UI serving (plan 04, tasks 1 & 5).
//!
//! Gated on `--features embed-ui`: without the feature the binary simply
//! has no UI routes. The expectations here are the plan-04 contract:
//! - `GET /` redirects to `/workspace`
//! - unknown `/api/*` stays a JSON 404 (SPA fallback never swallows API)
//! - `/workspace/*` serves the SPA shell (`index.html`)
//! - `/assets/*` serves hashed files with immutable cache headers
//! - `index.html` itself is served `no-cache`
//!
//! `ui/dist` is the `rust-embed` folder; the test builds a minimal
//! stand-in dist is NOT possible (embed is compile-time), so this test
//! requires a real `npm run build` output. `workspace-embed` fixture
//! files (`index.html`, `assets/app.js`) are committed under
//! `ui/dist/` for the test harness; CI builds the real UI before
//! running with the feature.

#![cfg(feature = "embed-ui")]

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
use tower::ServiceExt;

/// Assemble a real state + router (mirrors `admin_routes.rs` helper).
async fn test_router() -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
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

async fn get(router: axum::Router, uri: &str) -> (StatusCode, axum::http::HeaderMap, bytes::Bytes) {
    let resp = router
        .oneshot(
            Request::builder()
                .uri(uri)
                .method("GET")
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, headers, body)
}

/// B2 regression: raw request with explicit Host/method/body, for
/// guard-ordering assertions the plain `get` helper cannot express.
async fn send_raw(
    router: axum::Router,
    method: &str,
    uri: &str,
    host: &str,
    body: Vec<u8>,
) -> (StatusCode, axum::http::HeaderMap, bytes::Bytes) {
    let resp = router
        .oneshot(
            Request::builder()
                .uri(uri)
                .method(method)
                .header("host", host)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, headers, bytes)
}

#[tokio::test]
async fn root_redirects_to_workspace() {
    let (_dir, router) = test_router().await;
    let (status, headers, _body) = get(router, "/").await;
    assert_eq!(status, StatusCode::SEE_OTHER, "GET / redirects");
    let loc = headers
        .get(axum::http::header::LOCATION)
        .expect("Location header");
    assert_eq!(loc, "/workspace");
}

#[tokio::test]
async fn unknown_api_stays_json_404() {
    let (_dir, router) = test_router().await;
    let (status, headers, body) = get(router, "/api/tidak-ada").await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "unknown /api/* is JSON 404, body: {body:?}"
    );
    let ct = headers
        .get(axum::http::header::CONTENT_TYPE)
        .expect("content-type");
    assert!(
        ct.to_str().unwrap().contains("application/json"),
        "api 404 content-type: {ct:?}"
    );
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["error"]["code"], "not_found");
}

#[tokio::test]
async fn workspace_serves_spa_shell() {
    let (_dir, router) = test_router().await;
    for uri in [
        "/workspace",
        "/workspace/",
        "/workspace/servers",
        "/workspace/anything/deep",
    ] {
        let (status, headers, body) = get(router.clone(), uri).await;
        assert_eq!(status, StatusCode::OK, "{uri} serves shell, body: {body:?}");
        let ct = headers
            .get(axum::http::header::CONTENT_TYPE)
            .expect("content-type");
        assert!(
            ct.to_str().unwrap().contains("text/html"),
            "{uri} content-type: {ct:?}"
        );
        assert!(!body.is_empty(), "{uri} body non-empty");
        let cache = headers
            .get(axum::http::header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(cache.contains("no-cache"), "{uri} cache-control: {cache}");
        // Security headers on every UI response (ship regression).
        let csp = headers
            .get("content-security-policy")
            .expect("CSP header")
            .to_str()
            .unwrap();
        assert!(csp.contains("default-src 'self'"), "CSP: {csp}");
        assert!(csp.contains("script-src 'self'"), "CSP: {csp}");
        assert!(
            !csp.contains("'unsafe-eval'"),
            "CSP must not allow eval: {csp}"
        );
        assert_eq!(
            headers
                .get("x-frame-options")
                .expect("x-frame-options")
                .to_str()
                .unwrap(),
            "DENY"
        );
        assert_eq!(
            headers
                .get(axum::http::header::X_CONTENT_TYPE_OPTIONS)
                .expect("nosniff")
                .to_str()
                .unwrap(),
            "nosniff"
        );
        assert_eq!(
            headers
                .get("referrer-policy")
                .expect("referrer-policy")
                .to_str()
                .unwrap(),
            "no-referrer"
        );
        // HSTS on embedded UI responses too (router layer covers /api
        // and /mcp, but embed routes are added after those layers, so
        // the embed header set must carry it itself).
        let hsts = headers
            .get("strict-transport-security")
            .expect("strict-transport-security")
            .to_str()
            .unwrap();
        assert!(
            hsts.contains("max-age=31536000"),
            "HSTS must pin one year: {hsts}"
        );
    }
}

#[tokio::test]
async fn assets_served_with_immutable_cache() {
    let (_dir, router) = test_router().await;
    // Discover the real hashed asset name from the served index.html;
    // Vite hashes filenames, so a hardcoded name would rot.
    let (status, _h, index) = get(router.clone(), "/workspace").await;
    assert_eq!(status, StatusCode::OK);
    let index = String::from_utf8_lossy(&index);
    let marker = "/assets/";
    let start = index
        .find(marker)
        .expect("index.html references a hashed asset");
    let rest = &index[start + marker.len()..];
    let end = rest.find(['"', '\'', ' ', '<']).unwrap_or(rest.len());
    let asset = format!("/workspace/assets/{}", &rest[..end]);
    let (status, headers, body) = get(router, &asset).await;
    assert_eq!(status, StatusCode::OK, "{asset} served, body: {body:?}");
    let ct = headers
        .get(axum::http::header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap();
    // Acceptance: correct content-type per asset extension (plan 04 task 5).
    let expected_ct = if asset.ends_with(".js") {
        "javascript"
    } else if asset.ends_with(".css") {
        "text/css"
    } else {
        "octet-stream"
    };
    assert!(
        ct.contains(expected_ct),
        "{asset} content-type {ct:?} contains {expected_ct:?}"
    );
    let cache = headers
        .get(axum::http::header::CACHE_CONTROL)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        cache.contains("immutable"),
        "asset cache-control immutable: {cache}"
    );
}

#[tokio::test]
async fn health_still_works_with_embed() {
    let (_dir, router) = test_router().await;
    let (status, _headers, body) = get(router, "/health").await;
    assert_eq!(status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["status"], "ok");
}

/// M-1: traversal-shaped paths under `/workspace` must never escape
/// the embedded asset set: every variant resolves to the SPA shell
/// (200 `index.html`) or a clean 4xx — never a 500, never host file
/// content, never a redirect loop.
#[tokio::test]
async fn workspace_traversal_paths_never_escape_embed() {
    let (_dir, router) = test_router().await;
    let shell = {
        let (status, _h, body) = get(router.clone(), "/workspace").await;
        assert_eq!(status, StatusCode::OK);
        body
    };
    for uri in [
        "/workspace/../Cargo.toml",
        "/workspace/%2e%2e/Cargo.toml",
        "/workspace/%2e%2e%2fCargo.toml",
        "/workspace/..%2f..%2fetc%2fpasswd",
        "/workspace//etc/passwd",
        "/workspace/assets/../../secret.key",
        "/workspace/%2e%2e/%2e%2e/secret.key",
    ] {
        let (status, _h, body) = get(router.clone(), uri).await;
        assert!(
            status.is_success() || status.is_client_error(),
            "{uri} must be 2xx/4xx, got {status}"
        );
        assert_ne!(status, StatusCode::INTERNAL_SERVER_ERROR, "{uri} -> 500");
        if status == StatusCode::OK {
            assert_eq!(
                body,
                shell,
                "{uri} must fall back to the SPA shell, got {} bytes",
                body.len()
            );
        }
        let text = String::from_utf8_lossy(&body);
        assert!(
            !text.contains("root:") && !text.contains("[workspace]"),
            "{uri} leaked host file content"
        );
    }
}

// Regression (/ship B2): embed routes must sit INSIDE the guard layers.
// Before the fix they were added after `.layer(...)` calls, so the
// Host/Origin guard and the HSTS/nosniff layers never applied to them.
#[tokio::test]
async fn embed_routes_are_inside_host_guard() {
    let (_dir, router) = test_router().await;
    let (status, _h, body) = send_raw(
        router.clone(),
        "GET",
        "/workspace",
        "evil.example.com",
        Vec::new(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "evil Host on embed route must be guarded, body: {body:?}"
    );
    // Loopback Host still serves the shell.
    let (status, _h, _body) = send_raw(router, "GET", "/workspace", "127.0.0.1", Vec::new()).await;
    assert_eq!(status, StatusCode::OK, "loopback Host serves the shell");
}

#[tokio::test]
async fn embed_root_is_inside_host_guard() {
    // `/` is a GET-only embed route too; the guard layer must reject a
    // foreign Host before the redirect handler runs (same layering
    // proof as /workspace above).
    let (_dir, router) = test_router().await;
    let (status, _h, body) = send_raw(router, "GET", "/", "evil.example.com", Vec::new()).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "evil Host on embed root must be guarded, body: {body:?}"
    );
}
