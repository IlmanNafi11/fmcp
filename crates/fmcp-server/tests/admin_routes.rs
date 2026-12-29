//! Integration tests for the admin REST surface (plan 01, task 6).
//!
//! The router is driven through `tower::ServiceExt::oneshot` — no socket is
//! bound. Tests always assemble `AppState` through `AppStateBuilder`.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use fmcp_auth::{AuthService, LoginThrottle};
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::Store;
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";
const SESSION_COOKIE: &str = "fmcp_session";

/// Assemble a real state + router: tempdir data dir, generated secret key,
/// migrated SQLite store, short session TTL so expiry logic stays realistic.
async fn test_state() -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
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

/// Like `test_state`, but the deployment origin is set (with a trailing
/// slash) so D6 normalization is observable end to end.
async fn test_state_with_public_base_url() -> (tempfile::TempDir, axum::Router) {
    test_state_with_base_url("https://hello-world.example.com/").await
}

/// Like `test_state`, but `FMCP_PUBLIC_BASE_URL` is set to `value`, so
/// blank/odd values can be exercised end to end.
async fn test_state_with_base_url(value: &str) -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", value)]).unwrap();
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

/// Like `test_state`, but with a `max_attempts=1` throttle so the
/// old per-email budget (4 * max_attempts) is reached after only a
/// handful of failures and the new backoff stays sub-second. Keeps the
/// lockout regression test discriminative without making the suite slow.
async fn test_state_fast_throttle() -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let throttle = Arc::new(LoginThrottle::new(1, Duration::from_secs(15 * 60)));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth)
        .throttle(throttle)
        .build()
        .unwrap();
    (dir, router(state))
}

/// GET /api/me with a `Cookie` header, returning status and JSON body.
async fn get_me(
    router: axum::Router,
    session_cookie: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let mut req = Request::builder()
        .uri("/api/me")
        .method("GET")
        .header("host", "127.0.0.1");
    if let Some(cookie) = session_cookie {
        req = req.header("Cookie", cookie.to_owned());
    }
    let resp = router
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

/// POST /api/login, returning status, JSON body, and the `fmcp_session` cookie
/// value from `Set-Cookie` when one is present.
async fn login(
    router: axum::Router,
    email: &str,
    password: &str,
) -> (StatusCode, serde_json::Value, Option<String>) {
    let resp = router
        .oneshot(
            Request::builder()
                .uri("/api/login")
                .method("POST")
                .header("Content-Type", "application/json")
                .header("host", "127.0.0.1")
                .body(Body::from(
                    json!({ "email": email, "password": password }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let cookie = resp
        .headers()
        .get("Set-Cookie")
        .map(|c| c.to_str().unwrap().to_owned());
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap();
    (status, body, cookie)
}

fn session_value(set_cookie: &str) -> String {
    let raw = set_cookie
        .split(';')
        .next()
        .expect("Set-Cookie has a value segment");
    let (name, value) = raw.split_once('=').expect("cookie is name=value");
    assert_eq!(name, SESSION_COOKIE, "cookie name is fmcp_session");
    value.to_owned()
}

#[tokio::test]
async fn login_sets_cookie_and_me_reads_it() {
    let (_dir, router) = test_state().await;
    let (status, body, cookie) = login(router.clone(), EMAIL, PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    // D6: no public_base_url configured -> explicit null, so the UI
    // falls back to window.location.origin instead of guessing.
    assert_eq!(body, json!({ "email": EMAIL, "public_base_url": null }));
    let set_cookie = cookie.expect("login sets fmcp_session");
    let session_id = session_value(&set_cookie);
    assert!(
        set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Lax"),
        "cookie must be HttpOnly and SameSite=Lax, got {set_cookie}"
    );

    let (me_status, me_body) = get_me(router.clone(), Some(&set_cookie)).await;
    assert_eq!(me_status, StatusCode::OK);
    assert_eq!(me_body, json!({ "email": EMAIL, "public_base_url": null }));
    assert!(!session_id.is_empty());
}

/// D6: a configured `public_base_url` rides on both login and /api/me,
/// trailing slash trimmed so guides build `<origin>/mcp/...` cleanly.
#[tokio::test]
async fn me_and_login_carry_normalized_public_base_url() {
    let (_dir, router) = test_state_with_public_base_url().await;
    let (status, body, cookie) = login(router.clone(), EMAIL, PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "email": EMAIL, "public_base_url": "https://hello-world.example.com" })
    );
    let set_cookie = cookie.expect("login sets fmcp_session");
    let (me_status, me_body) = get_me(router.clone(), Some(&set_cookie)).await;
    assert_eq!(me_status, StatusCode::OK);
    assert_eq!(
        me_body,
        json!({ "email": EMAIL, "public_base_url": "https://hello-world.example.com" })
    );
}

/// /ship Minor: normalization edges — multi-slash and padded origins
/// trim cleanly; a value of ONLY slashes reads as unset, never as an
/// empty origin the UI would join into `"/mcp"` URLs.
#[tokio::test]
async fn public_base_url_normalization_edges() {
    for (raw, expected) in [
        ("https://host.example.com///", "https://host.example.com"),
        ("  https://host.example.com/  ", "https://host.example.com"),
    ] {
        let (_dir, router) = test_state_with_base_url(raw).await;
        let (status, body, cookie) = login(router.clone(), EMAIL, PASSWORD).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["public_base_url"],
            serde_json::json!(expected),
            "raw {raw:?}"
        );
        let set_cookie = cookie.expect("login sets fmcp_session");
        let (_s, me_body) = get_me(router.clone(), Some(&set_cookie)).await;
        assert_eq!(
            me_body["public_base_url"],
            serde_json::json!(expected),
            "raw {raw:?}"
        );
    }
    for raw in ["/", "///", "  ///  "] {
        let (_dir, router) = test_state_with_base_url(raw).await;
        let (status, body, _cookie) = login(router.clone(), EMAIL, PASSWORD).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["public_base_url"],
            serde_json::Value::Null,
            "slash-only {raw:?} must normalize to null"
        );
    }
}

/// D6: a blank `public_base_url` (empty string, or whitespace only)
/// normalizes to `None` exactly like unset — the UI falls back to
/// `window.location.origin` instead of building guide URLs against
/// an empty/`///` origin (`/ship` code-reviewer).
#[tokio::test]
async fn blank_public_base_url_normalizes_to_null() {
    for blank in ["", "   "] {
        let (_dir, router) = test_state_with_base_url(blank).await;
        let (status, body, cookie) = login(router.clone(), EMAIL, PASSWORD).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["public_base_url"],
            serde_json::Value::Null,
            "blank {blank:?} must normalize to null on login"
        );
        let set_cookie = cookie.expect("login sets fmcp_session");
        let (_s, me_body) = get_me(router.clone(), Some(&set_cookie)).await;
        assert_eq!(
            me_body["public_base_url"],
            serde_json::Value::Null,
            "blank {blank:?} must normalize to null on /api/me"
        );
    }
}

#[tokio::test]
async fn wrong_password_and_unknown_email_are_indistinguishable() {
    let (_dir, router) = test_state().await;
    let (wrong_status, wrong_body, _) = login(router.clone(), EMAIL, "not-the-password").await;
    let (unknown_status, unknown_body, _) = login(router.clone(), "missing@b.c", PASSWORD).await;
    assert_eq!(wrong_status, StatusCode::UNAUTHORIZED);
    assert_eq!(unknown_status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong_body, unknown_body, "responses must be identical");
    assert_eq!(wrong_body["error"]["code"], "invalid_credentials");
}

#[tokio::test]
async fn me_without_session_is_401() {
    let (_dir, router) = test_state().await;
    let (status, body) = get_me(router.clone(), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "invalid_credentials");
}

#[tokio::test]
async fn fifth_login_attempt_is_429() {
    let (_dir, router) = test_state().await;
    for _ in 0..4 {
        let (status, _, _) = login(router.clone(), EMAIL, "not-the-password").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, body, _) = login(router.clone(), EMAIL, PASSWORD).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "too_many_attempts");
}

/// POST /api/login from a specific client IP (ConnectInfo extension),
/// so the throttle sees distinct (ip, email) pairs per attempt.
async fn login_from(
    router: axum::Router,
    ip: &str,
    email: &str,
    password: &str,
) -> (StatusCode, serde_json::Value, Option<String>) {
    let addr: std::net::SocketAddr = format!("{ip}:5000").parse().unwrap();
    let resp = router
        .oneshot(
            Request::builder()
                .uri("/api/login")
                .method("POST")
                .header("Content-Type", "application/json")
                .header("host", "127.0.0.1")
                .extension(axum::extract::ConnectInfo(addr))
                .body(Body::from(
                    json!({ "email": email, "password": password }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let cookie = resp
        .headers()
        .get("Set-Cookie")
        .map(|c| c.to_str().unwrap().to_owned());
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap();
    (status, body, cookie)
}

/// Login-lockout DoS regression: a wrong-password flood against the
/// admin email from many IPs must NOT lock the legitimate admin out.
/// The old per-email budget hard-rejected every login for that email
/// (429) once 4*max_attempts failures accrued across IPs; now those
/// failures only add a bounded backoff delay, and a correct password
/// from a fresh IP still succeeds.
#[tokio::test]
async fn distributed_failures_do_not_lock_out_legitimate_admin() {
    // Fast throttle (max_attempts=1): the old per-email budget
    // (4 * 1 = 4 failures) trips after just 4 distributed failures, and
    // the new backoff stays sub-second-to-~1s.
    let (_dir, router) = test_state_fast_throttle().await;
    // 6 failures from 6 distinct IPs (past the old budget of 4), none
    // of them from the legitimate admin's address.
    for i in 0..6u8 {
        let (status, _, _) = login_from(
            router.clone(),
            &format!("198.51.100.{i}"),
            EMAIL,
            "not-the-password",
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "attempt {i}");
    }
    // The legitimate admin, from a fresh IP with the right password,
    // still gets in (subject only to the bounded backoff delay). Under
    // the old semantics this login was 429 `too_many_attempts`.
    let (status, body, cookie) = login_from(router.clone(), "203.0.113.7", EMAIL, PASSWORD).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "legitimate login must not be locked out: {body}"
    );
    assert!(cookie.is_some(), "session cookie must be set");
}

#[tokio::test]
async fn logout_invalidates_session() {
    let (_dir, router) = test_state().await;
    let (_, _, cookie) = login(router.clone(), EMAIL, PASSWORD).await;
    let set_cookie = cookie.expect("login sets fmcp_session");

    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/logout")
                .method("POST")
                .header("Cookie", set_cookie.clone())
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let (me_status, me_body) = get_me(router.clone(), Some(&set_cookie)).await;
    assert_eq!(me_status, StatusCode::UNAUTHORIZED);
    assert_eq!(me_body["error"]["code"], "invalid_credentials");
}

/// I-3: every admin route must reject unauthenticated requests with
/// 401 `invalid_credentials` (table-driven; a route added without the
/// `AuthedAdmin` extractor fails here). Public routes (`/health`,
/// `/api/login`) are asserted separately — login without credentials is
/// a validation/credential error, never a bare 401 from the extractor.
#[tokio::test]
async fn all_admin_routes_require_auth() {
    let (_dir, router) = test_state().await;
    // (method, uri) for every AuthedAdmin-guarded route in lib.rs.
    let matrix: &[(&str, &str)] = &[
        ("GET", "/api/me"),
        ("POST", "/api/logout"),
        ("GET", "/api/mcp-servers"),
        ("POST", "/api/mcp-servers"),
        ("GET", "/api/mcp-servers/some-id"),
        ("PUT", "/api/mcp-servers/some-id"),
        ("DELETE", "/api/mcp-servers/some-id"),
        ("POST", "/api/mcp-servers/some-id/test"),
        ("GET", "/api/mcp-servers/some-id/tools"),
        ("POST", "/api/oauth/complete"),
        // oauth/callback authenticates manually and collapses every
        // unauthenticated failure to a generic 403 (anti-oracle).
        ("GET", "/api/oauth/callback"),
        ("PUT", "/api/mcp-servers/by-slug/github"),
        ("GET", "/api/catalog"),
        ("GET", "/api/events"),
        ("GET", "/api/dashboard/summary"),
        ("GET", "/api/virtual-keys"),
        ("POST", "/api/virtual-keys"),
        ("GET", "/api/virtual-keys/some-id"),
        ("PUT", "/api/virtual-keys/some-id"),
        ("DELETE", "/api/virtual-keys/some-id"),
        ("GET", "/api/virtual-keys/some-id/view"),
        ("POST", "/api/virtual-keys/some-id/rotate"),
        ("GET", "/api/virtual-mcp"),
        ("POST", "/api/virtual-mcp"),
        ("GET", "/api/virtual-mcp/some-id"),
        ("PUT", "/api/virtual-mcp/some-id"),
        ("DELETE", "/api/virtual-mcp/some-id"),
        ("PUT", "/api/virtual-mcp/some-id/tools"),
        ("GET", "/api/virtual-mcp/some-id/view"),
        ("GET", "/api/virtual-mcp/some-id/preview-tools"),
    ];
    for (method, uri) in matrix {
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(*uri)
                    .method(*method)
                    .header("host", "127.0.0.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
        let generic_forbidden = *uri == "/api/oauth/callback";
        let want_status = if generic_forbidden {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::UNAUTHORIZED
        };
        assert_eq!(
            status, want_status,
            "{method} {uri} must reject unauthenticated requests"
        );
        if !generic_forbidden {
            assert_eq!(
                body["error"]["code"], "invalid_credentials",
                "{method} {uri} must use the invalid_credentials code"
            );
        }
    }
    // Public surface stays reachable without a session.
    let health = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/health")
                .method("GET")
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK, "/health is public");
}
