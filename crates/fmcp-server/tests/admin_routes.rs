//! Integration tests for the admin REST surface (plan 01, task 6).
//!
//! The router is driven through `tower::ServiceExt::oneshot` — no socket is
//! bound. Tests always assemble `AppState` through `AppStateBuilder`.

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
    assert_eq!(body, json!({ "email": EMAIL }));
    let set_cookie = cookie.expect("login sets fmcp_session");
    let session_id = session_value(&set_cookie);
    assert!(
        set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Lax"),
        "cookie must be HttpOnly and SameSite=Lax, got {set_cookie}"
    );

    let (me_status, me_body) = get_me(router.clone(), Some(&set_cookie)).await;
    assert_eq!(me_status, StatusCode::OK);
    assert_eq!(me_body, json!({ "email": EMAIL }));
    assert!(!session_id.is_empty());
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
