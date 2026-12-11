//! Integration tests for the event log API (plan 04 task 4 / T26).
//!
//! `GET /api/events` is admin-only; filters are `limit`, `server_id`,
//! `level`. Events are seeded through the shared repo so the route reads
//! exactly what the supervisor sink writes.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header::COOKIE};
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_core::events::{EventLevel, NewEvent};
use fmcp_server::{AppState, AppStateBuilder, router};
use fmcp_store::Store;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";

async fn test_state() -> (tempfile::TempDir, axum::Router, AppState) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .build()
        .unwrap();
    let seed = [
        (EventLevel::Info, Some("srv-a"), "a-info"),
        (EventLevel::Warn, Some("srv-a"), "a-warn"),
        (EventLevel::Error, Some("srv-b"), "b-error"),
    ];
    for (level, server_id, message) in seed {
        state
            .events
            .append(&NewEvent {
                level,
                server_id: server_id.map(str::to_owned),
                message: message.to_owned(),
                detail: None,
            })
            .await
            .unwrap();
    }
    (dir, router(state.clone()), state)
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

async fn req_json(router: &axum::Router, cookie: Option<&str>, uri: &str) -> (StatusCode, Value) {
    let mut builder = Request::builder().method("GET").uri(uri);
    builder = builder.header("host", "127.0.0.1");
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

fn messages(body: &Value) -> Vec<String> {
    body.as_array()
        .expect("events body is an array")
        .iter()
        .map(|e| e["message"].as_str().expect("message field").to_owned())
        .collect()
}

#[tokio::test]
async fn unauthenticated_events_is_401() {
    let (_dir, router, _state) = test_state().await;
    let (status, _) = req_json(&router, None, "/api/events").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn list_newest_first_with_limit() {
    let (_dir, router, _state) = test_state().await;
    let cookie = login(&router).await;
    let (status, body) = req_json(&router, Some(&cookie), "/api/events").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(messages(&body), ["b-error", "a-warn", "a-info"]);

    let (status, body) = req_json(&router, Some(&cookie), "/api/events?limit=2").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(messages(&body), ["b-error", "a-warn"]);
}

#[tokio::test]
async fn filters_by_server_and_level() {
    let (_dir, router, _state) = test_state().await;
    let cookie = login(&router).await;

    let (status, body) = req_json(&router, Some(&cookie), "/api/events?server_id=srv-a").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(messages(&body), ["a-warn", "a-info"]);

    let (status, body) = req_json(&router, Some(&cookie), "/api/events?level=warn").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(messages(&body), ["a-warn"]);
    assert_eq!(body[0]["level"], "warn");
    assert_eq!(body[0]["server_id"], "srv-a");
}

#[tokio::test]
async fn invalid_level_and_limit_are_400() {
    let (_dir, router, _state) = test_state().await;
    let cookie = login(&router).await;

    let (status, body) = req_json(&router, Some(&cookie), "/api/events?level=bogus").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "invalid_level");

    let (status, body) = req_json(&router, Some(&cookie), "/api/events?limit=abc").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "invalid_limit");

    let (status, body) = req_json(&router, Some(&cookie), "/api/events?limit=0").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "invalid_limit");
}
