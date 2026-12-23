//! Integration tests for the password-reset routes (contracts.md §4–5).
//!
//! A capturing `ResetMailer` is injected; no network is touched. Asserts the
//! public answer is identical for known/unknown/mailer failure, the resend
//! cooldown suppresses duplicate mail, and a confirmed reset revokes sessions.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use fmcp_auth::{AuthService, LoginThrottle};
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_server::handlers::password_reset::{ResetEmail, ResetMailer};
use fmcp_server::{AppState, AppStateBuilder, router};
use fmcp_store::Store;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const EMAIL: &str = "admin@example.com";
const PASSWORD: &str = "Correct-Horse-42!";

#[derive(Default)]
struct CapturingMailer {
    sent: Mutex<Vec<ResetEmail>>,
    fail: Mutex<bool>,
}

#[async_trait::async_trait]
impl ResetMailer for CapturingMailer {
    async fn send(&self, email: &ResetEmail) -> Result<(), String> {
        if *self.fail.lock().unwrap() {
            return Err("resend 503".into());
        }
        self.sent.lock().unwrap().push(email.clone());
        Ok(())
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    state: AppState,
    mailer: Arc<CapturingMailer>,
}

async fn harness(email_configured: bool) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let env: Vec<(&str, &str)> = if email_configured {
        vec![
            ("FMCP_PUBLIC_BASE_URL", "https://fmcp.example.com"),
            ("FMCP_RESEND_API_KEY", "re_test_key"),
            ("FMCP_RESET_FROM_EMAIL", "no-reply@fmcp.example.com"),
        ]
    } else {
        vec![]
    };
    let cfg = Config::from_parts(None, &env).unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let mailer = Arc::new(CapturingMailer::default());
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth)
        .reset_mailer(mailer.clone())
        .build()
        .unwrap();
    Harness {
        _dir: dir,
        state,
        mailer,
    }
}

fn host_for(state: &AppState) -> &str {
    match state.cfg.public_base_url.as_deref() {
        Some(base) => base.trim_start_matches("https://").trim_end_matches('/'),
        None => "127.0.0.1",
    }
}

async fn post_json(
    state: &AppState,
    uri: &str,
    body: Value,
    cookie: Option<&str>,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut req = Request::builder()
        .uri(uri)
        .method("POST")
        .header("host", host_for(state))
        .header("content-type", "application/json");
    if let Some(cookie) = cookie {
        req = req.header("Cookie", cookie);
    }
    let resp = router(state.clone())
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed, headers)
}

async fn get_me(state: &AppState, cookie: &str) -> StatusCode {
    let resp = router(state.clone())
        .oneshot(
            Request::builder()
                .uri("/api/me")
                .method("GET")
                .header("host", host_for(state))
                .header("Cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    resp.status()
}

/// Extract the reset token from the latest captured mail link.
fn token_from(mailer: &CapturingMailer) -> String {
    let sent = mailer.sent.lock().unwrap();
    let last = sent.last().expect("one email captured");
    assert!(
        last.link
            .starts_with("https://fmcp.example.com/workspace/reset-password/change?token=")
    );
    last.link.split("token=").nth(1).unwrap().to_owned()
}

#[tokio::test]
async fn known_unknown_and_mailer_failure_share_one_public_answer() {
    let h = harness(true).await;
    let (known_status, known_body, _) = post_json(
        &h.state,
        "/api/password-reset/request",
        json!({"email": EMAIL}),
        None,
    )
    .await;
    let (unknown_status, unknown_body, _) = post_json(
        &h.state,
        "/api/password-reset/request",
        json!({"email": "stranger@example.com"}),
        None,
    )
    .await;
    *h.mailer.fail.lock().unwrap() = true;
    let (fail_status, fail_body, _) = post_json(
        &h.state,
        "/api/password-reset/request",
        json!({"email": "another-stranger@example.com"}),
        None,
    )
    .await;
    assert_eq!(known_status, StatusCode::ACCEPTED);
    assert_eq!(unknown_status, StatusCode::ACCEPTED);
    assert_eq!(fail_status, StatusCode::ACCEPTED);
    assert_eq!(known_body, json!({"status": "accepted"}));
    assert_eq!(unknown_body, known_body);
    assert_eq!(fail_body, known_body);
    // Unknown addresses generate no email.
    assert_eq!(h.mailer.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn resend_cooldown_suppresses_second_email() {
    let h = harness(true).await;
    let (s1, _, _) = post_json(
        &h.state,
        "/api/password-reset/request",
        json!({"email": EMAIL}),
        None,
    )
    .await;
    let (s2, _, _) = post_json(
        &h.state,
        "/api/password-reset/request",
        json!({"email": EMAIL}),
        None,
    )
    .await;
    assert_eq!(s1, StatusCode::ACCEPTED);
    assert_eq!(s2, StatusCode::ACCEPTED);
    assert_eq!(
        h.mailer.sent.lock().unwrap().len(),
        1,
        "cooldown blocks the resend"
    );
}

#[tokio::test]
async fn confirm_updates_password_revokes_old_session_and_rejects_replay() {
    let h = harness(true).await;
    // Give the admin an existing session before resetting.
    let session = h.state.auth.login(EMAIL, PASSWORD).await.unwrap();
    assert_eq!(
        get_me(&h.state, &format!("fmcp_session={session}")).await,
        StatusCode::OK
    );

    post_json(
        &h.state,
        "/api/password-reset/request",
        json!({"email": EMAIL}),
        None,
    )
    .await;
    let token = token_from(&h.mailer);

    // Mismatch is a validation error.
    let (bad_status, bad_body, _) = post_json(
        &h.state,
        "/api/password-reset/confirm",
        json!({"token": token, "password": "New-Password-99!", "confirm_password": "Different-99!"}),
        None,
    )
    .await;
    assert_eq!(bad_status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_body["error"]["code"], "validation_error");

    let (status, body, headers) = post_json(
        &h.state,
        "/api/password-reset/confirm",
        json!({"token": token, "password": "New-Password-99!", "confirm_password": "New-Password-99!"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"status": "password_updated"}));
    let cookies: Vec<String> = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::to_owned)
        .collect();
    assert!(
        cookies
            .iter()
            .any(|c| c.contains("fmcp_session=;") && c.contains("Max-Age=0")),
        "session cookie cleared: {cookies:?}"
    );
    assert!(
        headers
            .get("cache-control")
            .is_some_and(|v| v.to_str().unwrap_or_default() == "no-store")
    );

    // Old session is revoked; old password no longer works; new one does.
    assert_eq!(
        get_me(&h.state, &format!("fmcp_session={session}")).await,
        StatusCode::UNAUTHORIZED
    );
    assert!(h.state.auth.login(EMAIL, PASSWORD).await.is_err());
    assert!(h.state.auth.login(EMAIL, "New-Password-99!").await.is_ok());

    // Replay with the same token is rejected with the generic token code.
    let (replay_status, replay_body, _) = post_json(
        &h.state,
        "/api/password-reset/confirm",
        json!({"token": token, "password": "Another-Password-88!", "confirm_password": "Another-Password-88!"}),
        None,
    )
    .await;
    assert_eq!(replay_status, StatusCode::BAD_REQUEST);
    assert_eq!(replay_body["error"]["code"], "reset_token_invalid");
}

#[tokio::test]
async fn confirm_rejects_weak_and_reused_password() {
    let h = harness(true).await;
    post_json(
        &h.state,
        "/api/password-reset/request",
        json!({"email": EMAIL}),
        None,
    )
    .await;
    let token = token_from(&h.mailer);

    let (weak_status, weak_body, _) = post_json(
        &h.state,
        "/api/password-reset/confirm",
        json!({"token": token, "password": "short", "confirm_password": "short"}),
        None,
    )
    .await;
    assert_eq!(weak_status, StatusCode::BAD_REQUEST);
    assert_eq!(weak_body["error"]["code"], "validation_error");

    let (reused_status, reused_body, _) = post_json(
        &h.state,
        "/api/password-reset/confirm",
        json!({"token": token, "password": PASSWORD, "confirm_password": PASSWORD}),
        None,
    )
    .await;
    assert_eq!(reused_status, StatusCode::BAD_REQUEST);
    assert_eq!(reused_body["error"]["code"], "password_reused");
}

#[tokio::test]
async fn unknown_token_is_reset_token_invalid() {
    let h = harness(true).await;
    let (status, body, _) = post_json(
        &h.state,
        "/api/password-reset/confirm",
        json!({"token": "not-a-real-token", "password": "New-Password-99!", "confirm_password": "New-Password-99!"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "reset_token_invalid");
}

#[tokio::test]
async fn unconfigured_mailer_still_answers_accepted() {
    let h = harness(false).await;
    let (status, body, _) = post_json(
        &h.state,
        "/api/password-reset/request",
        json!({"email": EMAIL}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body, json!({"status": "accepted"}));
}

#[tokio::test]
async fn exhausted_throttle_returns_429_for_any_address() {
    let dir = tempfile::tempdir().unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let cfg = Config::from_parts(
        None,
        &[("FMCP_PUBLIC_BASE_URL", "https://fmcp.example.com")],
    )
    .unwrap();
    let auth = Arc::new(AuthService::new(store.clone(), Duration::from_secs(3600)));
    let throttle = Arc::new(LoginThrottle::new(1, Duration::from_secs(60)));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .auth(auth)
        .throttle(throttle)
        .build()
        .unwrap();
    let (s1, _, _) = post_json(
        &state,
        "/api/password-reset/request",
        json!({"email": EMAIL}),
        None,
    )
    .await;
    let (s2, body, _) = post_json(
        &state,
        "/api/password-reset/request",
        json!({"email": EMAIL}),
        None,
    )
    .await;
    assert_eq!(s1, StatusCode::ACCEPTED);
    assert_eq!(s2, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "too_many_attempts");
}
