//! U3 proof: server icon upload, validation and serving.
//!
//! Real router + real SQLite (no socket). Covers the ADR-004 contract:
//! a 64 KB square PNG is accepted and served with ETag/304 and the sandbox
//! headers; too-large, WebP, non-square and unsafe-SVG uploads are rejected
//! `400 validation_error`; the endpoint is authenticated; and neither list
//! nor read JSON ever carries icon bytes.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header::COOKIE};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::auth::{InMemoryBackend, PendingAuthRegistry};
use fmcp_mcp::fixture::test_support;
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::Store;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";
const PUBLIC_BASE: &str = "https://beta-fmcp.example.test/";

async fn test_state() -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", PUBLIC_BASE)]).unwrap();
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
    cookie: Option<&str>,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, _, bytes) = req_raw(router, cookie, method, uri, body, None).await;
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, body)
}

async fn req_raw(
    router: &axum::Router,
    cookie: Option<&str>,
    method: &str,
    uri: &str,
    body: Option<Value>,
    extra: Option<(&str, String)>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "127.0.0.1");
    if let Some(cookie) = cookie {
        builder = builder.header(COOKIE, cookie);
    }
    if let Some((name, value)) = extra {
        builder = builder.header(name, value);
    }
    let request = match body {
        Some(v) => builder
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = router.clone().oneshot(request).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

/// Minimal but structurally valid PNG of `side`×`side` pixels. The handler
/// reads width/height from IHDR, so the pixel data need not be complete.
fn png(side: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&side.to_be_bytes());
    out.extend_from_slice(&side.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&[0, 0, 0, 0]); // CRC placeholder
    out
}

/// Pad `bytes` to exactly `total` bytes by appending an unknown-size chunk,
/// so the 65536-byte boundary is exercised without a real encoder.
fn padded_to(bytes: &[u8], total: usize) -> Vec<u8> {
    let mut out = bytes.to_vec();
    if out.len() < total {
        out.resize(total, 0);
    }
    out
}

fn icon_body(slug: &str, mime: &str, bytes: &[u8]) -> Value {
    json!({
        "slug": slug,
        "name": "Icon Test",
        "transport": "streamable_http",
        "url": "http://127.0.0.1:1/mcp",
        "enabled": false,
        "auth_mode": "none",
        "icon": { "mime": mime, "data_base64": STANDARD.encode(bytes) }
    })
}

async fn create_with_icon(
    router: &axum::Router,
    cookie: &str,
    slug: &str,
    mime: &str,
    bytes: &[u8],
) -> (StatusCode, Value) {
    req_json(
        router,
        Some(cookie),
        "POST",
        "/api/mcp-servers",
        Some(icon_body(slug, mime, bytes)),
    )
    .await
}

#[tokio::test]
async fn square_png_roundtrip_serves_bytes_with_etag_and_304() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let bytes = padded_to(&png(32), 65536);

    let (status, created) =
        create_with_icon(&router, &cookie, "srv-icon", "image/png", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let icon_url = created["icon_url"].as_str().expect("icon_url present");
    assert!(
        icon_url.starts_with("/workspace/api/mcp-servers/") && icon_url.contains("/icon?v="),
        "icon_url: {icon_url}"
    );
    // base_url is the gateway endpoint, never the upstream URL.
    assert_eq!(
        created["base_url"],
        json!("https://beta-fmcp.example.test/mcp/srv-icon")
    );

    // icon_url is browser-facing (`/workspace/...`); the router serves it
    // under `/api/...` (the SPA basename is stripped by the web layer).
    let path = icon_url
        .strip_prefix("/workspace")
        .expect("icon_url carries the SPA basename")
        .split('?')
        .next()
        .unwrap();
    let (status, headers, body) = req_raw(&router, Some(&cookie), "GET", path, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, bytes, "served bytes must equal uploaded bytes");
    assert_eq!(headers["content-type"], "image/png");
    let etag = headers["etag"].to_str().unwrap().to_owned();
    assert!(etag.starts_with('"') && etag.ends_with('"'), "etag: {etag}");
    assert_eq!(
        headers["cache-control"],
        "private, max-age=31536000, immutable"
    );
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(
        headers["content-security-policy"],
        "default-src 'none'; sandbox"
    );

    // Conditional GET on the same ETag → 304, still with the security headers.
    let (status, headers, body) = req_raw(
        &router,
        Some(&cookie),
        "GET",
        path,
        None,
        Some(("if-none-match", etag)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(body.is_empty());
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(
        headers["content-security-policy"],
        "default-src 'none'; sandbox"
    );
}

#[tokio::test]
async fn oversize_webp_and_non_square_are_rejected() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    let oversize = padded_to(&png(32), 65537);
    let (status, err) = create_with_icon(&router, &cookie, "too-big", "image/png", &oversize).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {err}");
    assert_eq!(err["error"]["code"], "validation_error");
    assert!(err["error"]["message"].as_str().unwrap().contains("icon"));

    let (status, err) =
        create_with_icon(&router, &cookie, "webp", "image/webp", b"RIFF0000WEBPVP8 ").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {err}");
    assert_eq!(err["error"]["code"], "validation_error");

    // 32×16 PNG: square gate.
    let mut wide = png(32);
    wide[20..24].copy_from_slice(&16u32.to_be_bytes());
    let (status, err) = create_with_icon(&router, &cookie, "wide", "image/png", &wide).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {err}");
    assert_eq!(err["error"]["code"], "validation_error");
}

#[tokio::test]
async fn svg_with_script_or_external_ref_is_rejected_and_square_svg_is_accepted() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    for (slug, svg) in [
        (
            "svg-script",
            r#"<svg viewBox="0 0 24 24"><script>alert(1)</script></svg>"#,
        ),
        (
            "svg-href",
            r#"<svg viewBox="0 0 24 24"><image href="https://evil.test/x.png"/></svg>"#,
        ),
        (
            "svg-doctype",
            r#"<!DOCTYPE svg PUBLIC><svg viewBox="0 0 24 24"></svg>"#,
        ),
    ] {
        let (status, err) =
            create_with_icon(&router, &cookie, slug, "image/svg+xml", svg.as_bytes()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{slug}: {err}");
        assert_eq!(err["error"]["code"], "validation_error", "{slug}");
    }

    let ok = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M0 0h24v24H0z"/></svg>"#;
    let (status, created) =
        create_with_icon(&router, &cookie, "svg-ok", "image/svg+xml", ok.as_bytes()).await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let icon_url = created["icon_url"].as_str().unwrap();
    let path = icon_url.strip_prefix("/workspace").expect("SPA basename");
    let (status, headers, _) = req_raw(
        &router,
        Some(&cookie),
        "GET",
        path.split('?').next().unwrap(),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "image/svg+xml");
    assert_eq!(
        headers["content-security-policy"], "default-src 'none'; sandbox",
        "an SVG must always carry the sandbox CSP"
    );
}

#[tokio::test]
async fn icon_endpoint_is_authenticated_and_absent_icon_is_404() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let bytes = png(16);
    let (status, created) =
        create_with_icon(&router, &cookie, "srv-auth", "image/png", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap();

    let (status, err) = req_json(
        &router,
        None,
        "GET",
        &format!("/api/mcp-servers/{id}/icon"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "anonymous: {err}");

    // A server created without an icon answers 404 and carries no icon_url.
    let (status, plain) = req_json(
        &router,
        Some(&cookie),
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "no-icon",
            "name": "No Icon",
            "transport": "streamable_http",
            "url": "http://127.0.0.1:1/mcp",
            "enabled": false,
            "auth_mode": "none"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {plain}");
    assert_eq!(plain["icon_url"], Value::Null);
    let plain_id = plain["id"].as_str().unwrap();
    let (status, _) = req_json(
        &router,
        Some(&cookie),
        "GET",
        &format!("/api/mcp-servers/{plain_id}/icon"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn list_and_get_never_carry_icon_bytes() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let bytes = padded_to(&png(24), 4096);
    let b64 = STANDARD.encode(&bytes);
    let (status, created) =
        create_with_icon(&router, &cookie, "srv-list", "image/png", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();

    let (status, list) = req_json(&router, Some(&cookie), "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    let raw = serde_json::to_string(&list).unwrap();
    assert!(!raw.contains(&b64[..40]), "list JSON carried icon base64");
    assert!(
        !raw.contains("icon_bytes"),
        "list JSON named icon_bytes: {raw}"
    );
    let row = &list.as_array().unwrap()[0];
    assert!(row["icon_url"].as_str().is_some(), "row: {row}");
    assert_eq!(
        row["base_url"],
        json!("https://beta-fmcp.example.test/mcp/srv-list")
    );

    let (status, one) = req_json(
        &router,
        Some(&cookie),
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let raw = serde_json::to_string(&one).unwrap();
    assert!(!raw.contains("icon_bytes"), "get JSON named icon_bytes");
    assert!(one["icon_url"].as_str().is_some());
}

#[tokio::test]
async fn update_semantics_keep_clear_and_replace() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;
    let first = png(20);
    let (status, created) =
        create_with_icon(&router, &cookie, "srv-upd", "image/png", &first).await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    let first_url = created["icon_url"].as_str().unwrap().to_owned();

    // Absent icon → kept.
    let (status, kept) = req_json(
        &router,
        Some(&cookie),
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "name": "Renamed" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {kept}");
    assert_eq!(
        kept["icon_url"],
        json!(first_url),
        "absent icon must keep it"
    );

    // Replace → new sha in the URL.
    let second = png(28);
    let (status, replaced) = req_json(
        &router,
        Some(&cookie),
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "icon": { "mime": "image/png", "data_base64": STANDARD.encode(&second) } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {replaced}");
    assert_ne!(
        replaced["icon_url"],
        json!(first_url),
        "replace must bump sha"
    );

    // Explicit null → cleared, and the endpoint 404s afterwards.
    let (status, cleared) = req_json(
        &router,
        Some(&cookie),
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({ "icon": null })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {cleared}");
    assert_eq!(cleared["icon_url"], Value::Null);
    let (status, _) = req_json(
        &router,
        Some(&cookie),
        "GET",
        &format!("/api/mcp-servers/{id}/icon"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
