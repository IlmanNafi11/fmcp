//! Integration tests for the per-server accounts REST surface (U8).

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header::COOKIE};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::auth::{InMemoryBackend, PendingAuthRegistry};
use fmcp_mcp::fixture::{spawn_echo_http, test_support};
use fmcp_mcp::types::StoredCredentials;
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::r#virtual::{
    Grant, GrantMode, GrantTarget, NewKeyWithGrants, NewVmcp, RuleMode, VirtualRepo, VmcpToolRule,
};
use fmcp_store::{AccountsRepo, OAuthCredentialRepo, Store};
use tokio_util::sync::CancellationToken;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";
const API_KEY: &str = "sk-account-test-secret-1";
const SECOND_KEY: &str = "sk-account-test-secret-2";
const CLIENT_SECRET: &str = "oauth-account-client-secret-9";

async fn test_state() -> (tempfile::TempDir, axum::Router, Store, Arc<Crypto>) {
    let dir = tempfile::tempdir().unwrap();
    let cfg =
        Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://127.0.0.1:19090")]).unwrap();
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
        .crypto(crypto.clone())
        .store(store.clone())
        .upstreams(upstreams)
        .build()
        .unwrap();
    (dir, router(state), store, crypto)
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
    let mut builder = Request::builder().method(method).uri(uri);
    builder = builder.header("host", "127.0.0.1");
    builder = builder.header(COOKIE, cookie);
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

fn api_key_server_body(slug: &str, key: &str) -> Value {
    json!({
        "slug": slug,
        "name": "Echo",
        "transport": "streamable_http",
        "url": "http://127.0.0.1:19090/mcp",
        "enabled": false,
        "auth_mode": "api_key",
        "auth": {
            "api_key": { "location": "header", "name": "X-Api-Key", "value": key }
        }
    })
}

fn live_api_key_server_body(slug: &str, url: &str, key: &str) -> Value {
    json!({
        "slug": slug,
        "name": "Echo",
        "transport": "streamable_http",
        "url": url,
        "enabled": true,
        "auth_mode": "api_key",
        "auth": {
            "api_key": { "location": "header", "name": "X-Api-Key", "value": key }
        }
    })
}

async fn wait_account_status(
    router: &axum::Router,
    cookie: &str,
    server_id: &str,
    account_id: &str,
    expected: &str,
) -> Value {
    let mut last = Value::Null;
    for _ in 0..100 {
        let (status, body) = req_json(
            router,
            cookie,
            "GET",
            &format!("/api/mcp-servers/{server_id}/accounts/{account_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "account poll body: {body}");
        if body["status"] == json!(expected) {
            return body;
        }
        last = body;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("account {account_id} never reached {expected}; last: {last}");
}

fn no_auth_server_body(slug: &str) -> Value {
    json!({
        "slug": slug,
        "name": "Plain",
        "transport": "streamable_http",
        "url": "http://127.0.0.1:19090/mcp",
        "enabled": false,
        "auth_mode": "none"
    })
}

async fn create_server(router: &axum::Router, cookie: &str, body: Value) -> String {
    let (status, created) = req_json(router, cookie, "POST", "/api/mcp-servers", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    created["id"].as_str().expect("server id").to_owned()
}

#[tokio::test]
async fn create_server_creates_primary_account_and_lists_it() {
    let (_dir, router, _store, _crypto) = test_state().await;
    let cookie = login(&router).await;
    let id = create_server(&router, &cookie, api_key_server_body("srv-a", API_KEY)).await;

    let (status, accounts) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {accounts}");
    let list = accounts.as_array().expect("array");
    assert_eq!(list.len(), 1, "server create yields one primary account");
    let primary = &list[0];
    assert_eq!(primary["is_primary"], json!(true));
    assert_eq!(primary["name"], json!("Echo"));
    assert_eq!(primary["server_id"], json!(id));
    assert_eq!(primary["status"], json!("disabled"));
    let handle = primary["handle"].as_str().unwrap();
    assert_eq!(handle.len(), 8);
    assert!(
        handle
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    );
    let raw = serde_json::to_string(&accounts).unwrap();
    assert!(!raw.contains(API_KEY), "list leaked the account key: {raw}");

    let account_id = primary["id"].as_str().unwrap();
    let (status, one) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts/{account_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {one}");
    assert_eq!(one["id"], json!(account_id));
    assert_eq!(one["handle"], json!(handle));

    let (status, _) = req_json(
        &router,
        &cookie,
        "GET",
        "/api/mcp-servers/missing/accounts",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts/missing"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn second_account_can_be_created_edited_and_deleted_but_primary_cannot() {
    let (_dir, router, store, crypto) = test_state().await;
    let cookie = login(&router).await;
    let id = create_server(&router, &cookie, api_key_server_body("srv-b", API_KEY)).await;

    let (status, primary_list) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let primary = &primary_list[0];
    let primary_id = primary["id"].as_str().unwrap().to_owned();
    let primary_handle = primary["handle"].as_str().unwrap().to_owned();

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/accounts"),
        Some(json!({
            "name": "Echo personal",
            "email": "me@example.com",
            "enabled": true,
            "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": SECOND_KEY } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert_eq!(created["is_primary"], json!(false));
    assert_eq!(created["name"], json!("Echo personal"));
    assert_eq!(created["email"], json!("me@example.com"));
    let second_id = created["id"].as_str().unwrap().to_owned();
    let second_handle = created["handle"].as_str().unwrap().to_owned();
    assert_ne!(second_handle, primary_handle);
    let raw = serde_json::to_string(&created).unwrap();
    assert!(!raw.contains(SECOND_KEY), "create leaked the key: {raw}");

    let (status, list) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["id"], json!(primary_id), "primary sorts first");

    let (status, updated) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}/accounts/{second_id}"),
        Some(json!({
            "name": "Echo personal (main)",
            "email": null,
            "enabled": false,
            "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": "sk-rotated" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["name"], json!("Echo personal (main)"));
    assert_eq!(updated["email"], json!(null));
    assert_eq!(updated["enabled"], json!(false));
    assert_eq!(
        updated["handle"],
        json!(second_handle),
        "handle is immutable"
    );
    let raw = serde_json::to_string(&updated).unwrap();
    assert!(!raw.contains("sk-rotated"), "update leaked the key: {raw}");

    let secrets = AccountsRepo::new(store.pool().clone(), crypto)
        .secrets_for_account(&second_id)
        .await
        .unwrap();
    assert_eq!(
        secrets.auth_config.api_key.unwrap().value,
        "sk-rotated",
        "account credential update is sealed and readable"
    );

    let (status, err) = req_json(
        &router,
        &cookie,
        "DELETE",
        &format!("/api/mcp-servers/{id}/accounts/{primary_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {err}");
    assert_eq!(err["error"]["code"], json!("primary_account"));

    let (status, _) = req_json(
        &router,
        &cookie,
        "DELETE",
        &format!("/api/mcp-servers/{id}/accounts/{second_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts"),
        None,
    )
    .await;
    assert_eq!(list.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn no_auth_server_rejects_a_second_account() {
    let (_dir, router, _store, _crypto) = test_state().await;
    let cookie = login(&router).await;
    let id = create_server(&router, &cookie, no_auth_server_body("srv-none")).await;

    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/accounts"),
        Some(json!({ "name": "Second" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {err}");
    assert_eq!(err["error"]["code"], json!("validation_error"));
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no-auth"),
        "body: {err}"
    );
    let (_, list) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts"),
        None,
    )
    .await;
    assert_eq!(list.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn account_validation_errors_name_the_field() {
    let (_dir, router, _store, _crypto) = test_state().await;
    let cookie = login(&router).await;
    let id = create_server(&router, &cookie, api_key_server_body("srv-val", API_KEY)).await;

    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/accounts"),
        Some(json!({ "name": "   " })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], json!("validation_error"));
    assert!(err["error"]["message"].as_str().unwrap().contains("name"));

    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/accounts"),
        Some(json!({ "name": "With handle", "handle": "abcd1234" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(err["error"]["message"].as_str().unwrap().contains("handle"));

    let (status, err) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/accounts"),
        Some(json!({ "name": "No key" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("auth.api_key")
    );

    let (status, _) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers/missing/accounts",
        Some(json!({ "name": "X" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}/accounts/missing"),
        Some(json!({ "name": "X" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn oauth_server_account_exposes_secret_free_oauth_summary_and_server_update_mirrors() {
    let (_dir, router, store, crypto) = test_state().await;
    let cookie = login(&router).await;
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "srv-oauth",
            "name": "OAuth Echo",
            "transport": "streamable_http",
            "url": "http://127.0.0.1:19090/mcp",
            "enabled": false,
            "auth_mode": "oauth2_code",
            "auth": {
                "oauth2": {
                    "client_id": "client-1",
                    "client_secret": CLIENT_SECRET,
                    "scopes": ["read"],
                    "authorize_url": "http://127.0.0.1:19090/authorize",
                    "token_url": "http://127.0.0.1:19090/token"
                }
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();

    let (status, accounts) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {accounts}");
    let primary = &accounts[0];
    assert_eq!(primary["is_primary"], json!(true));
    assert_eq!(primary["oauth"]["configured"], json!(true));
    assert_eq!(primary["oauth"]["client_id"], json!("client-1"));
    assert_eq!(primary["oauth"]["has_client_secret"], json!(true));
    assert_eq!(primary["oauth"]["scopes"], json!(["read"]));
    let raw = serde_json::to_string(&accounts).unwrap();
    assert!(!raw.contains(CLIENT_SECRET), "oauth secret leaked: {raw}");

    // Server update mirrors the new auth config into the primary account.
    let (status, updated) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({
            "auth": {
                "oauth2": {
                    "client_id": "client-2",
                    "client_secret": "rotated-client-secret",
                    "scopes": ["read", "write"],
                    "authorize_url": "http://127.0.0.1:19090/authorize",
                    "token_url": "http://127.0.0.1:19090/token"
                }
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    let account_id = primary["id"].as_str().unwrap();
    let secrets = AccountsRepo::new(store.pool().clone(), crypto)
        .secrets_for_account(account_id)
        .await
        .unwrap();
    let oauth = secrets.auth_config.oauth2.unwrap();
    assert_eq!(oauth.client_id, "client-2");
    assert_eq!(
        oauth.client_secret.as_deref(),
        Some("rotated-client-secret")
    );

    // A second account with its own OAuth client is allowed on the same server.
    let (status, second) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/accounts"),
        Some(json!({
            "name": "OAuth second",
            "auth": {
                "oauth2": {
                    "client_id": "client-second",
                    "client_secret": "second-client-secret",
                    "scopes": ["read"]
                }
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {second}");
    assert_eq!(second["is_primary"], json!(false));
    assert_eq!(second["oauth"]["client_id"], json!("client-second"));
    let raw = serde_json::to_string(&second).unwrap();
    assert!(!raw.contains("second-client-secret"));
}

#[tokio::test]
async fn live_accounts_report_isolated_status_and_aggregate_server_health() {
    let ct = CancellationToken::new();
    let url = spawn_echo_http(ct.clone(), Some(("X-Api-Key".into(), API_KEY.into()))).await;
    let (_dir, router, _store, _crypto) = test_state().await;
    let cookie = login(&router).await;

    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(live_api_key_server_body("srv-live", &url, API_KEY)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["account_count"], json!(1), "body: {created}");
    let primary_id = created["accounts"][0]["id"]
        .as_str()
        .expect("primary account id")
        .to_owned();
    let primary = wait_account_status(&router, &cookie, &id, &primary_id, "connected").await;
    assert_eq!(primary["is_primary"], json!(true));

    let (status, second) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/accounts"),
        Some(json!({
            "name": "Echo personal",
            "enabled": true,
            "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": SECOND_KEY } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {second}");
    let second_id = second["id"].as_str().unwrap().to_owned();
    let raw = serde_json::to_string(&second).unwrap();
    assert!(!raw.contains(SECOND_KEY), "create leaked the key: {raw}");

    let second_ready = wait_account_status(&router, &cookie, &id, &second_id, "needs_reauth").await;
    assert_eq!(second_ready["is_primary"], json!(false));
    assert_eq!(second_ready["enabled"], json!(true));
    let primary_after = wait_account_status(&router, &cookie, &id, &primary_id, "connected").await;
    assert_eq!(primary_after["status"], json!("connected"));

    let (status, server) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {server}");
    assert_eq!(
        server["status"]["status"],
        json!("connected"),
        "one account needing reauth must not mark the server needs_reauth: {server}"
    );
    assert_eq!(server["account_count"], json!(2));
    let summaries = server["accounts"].as_array().expect("account summaries");
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0]["id"], json!(primary_id));
    assert_eq!(summaries[0]["status"], json!("connected"));
    assert_eq!(summaries[1]["id"], json!(second_id));
    assert_eq!(summaries[1]["status"], json!("needs_reauth"));
    assert!(summaries[0].get("email").is_none());
    let raw = serde_json::to_string(&server).unwrap();
    assert!(
        !raw.contains(API_KEY) && !raw.contains(SECOND_KEY),
        "server view leaked a key: {raw}"
    );

    let (status, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    let listed = list
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(id))
        .expect("server listed");
    assert_eq!(listed["status"]["status"], json!("connected"));
    assert_eq!(listed["account_count"], json!(2));
    assert_eq!(listed["accounts"].as_array().unwrap().len(), 2);

    // Disabling one account stops only it; the healthy sibling and server stay connected.
    let (status, disabled) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}/accounts/{second_id}"),
        Some(json!({ "enabled": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {disabled}");
    assert_eq!(disabled["enabled"], json!(false));
    assert_eq!(disabled["status"], json!("disabled"));
    let (_, server) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(server["status"]["status"], json!("connected"));
    assert_eq!(server["accounts"][0]["status"], json!("connected"));
    assert_eq!(server["accounts"][1]["status"], json!("disabled"));

    // Re-enabling the bad-key account brings back only its needs_reauth state.
    let (status, reenabled) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}/accounts/{second_id}"),
        Some(json!({
            "enabled": true,
            "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": SECOND_KEY } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {reenabled}");
    wait_account_status(&router, &cookie, &id, &second_id, "needs_reauth").await;
    assert_eq!(
        wait_account_status(&router, &cookie, &id, &primary_id, "connected").await["status"],
        json!("connected")
    );
    let (_, server) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(server["status"]["status"], json!("connected"));

    // Deleting the second account removes only it; the primary stays connected.
    let (status, _) = req_json(
        &router,
        &cookie,
        "DELETE",
        &format!("/api/mcp-servers/{id}/accounts/{second_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, accounts) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts"),
        None,
    )
    .await;
    assert_eq!(accounts.as_array().unwrap().len(), 1);
    let (_, server) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(server["account_count"], json!(1));
    assert_eq!(server["status"]["status"], json!("connected"));
    assert_eq!(server["accounts"][0]["status"], json!("connected"));

    // Breaking the only enabled account turns the server aggregate to needs_reauth.
    let (status, broken) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}/accounts/{primary_id}"),
        Some(json!({
            "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": SECOND_KEY } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {broken}");
    wait_account_status(&router, &cookie, &id, &primary_id, "needs_reauth").await;
    let (_, server) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(server["status"]["status"], json!("needs_reauth"));
    assert_eq!(server["accounts"][0]["status"], json!("needs_reauth"));

    // Server update mirrors the primary account's key and reconnects it.
    let (status, repaired) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({
            "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": API_KEY } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {repaired}");
    wait_account_status(&router, &cookie, &id, &primary_id, "connected").await;
    let (_, server) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(server["status"]["status"], json!("connected"));
    ct.cancel();
}

#[tokio::test]
async fn server_update_mirrors_primary_and_disconnect_clears_every_account_key() {
    let (_dir, router, store, crypto) = test_state().await;
    let cookie = login(&router).await;
    let id = create_server(&router, &cookie, api_key_server_body("srv-disc", API_KEY)).await;
    let (_, accounts) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{id}/accounts"),
        None,
    )
    .await;
    let primary_id = accounts[0]["id"].as_str().unwrap().to_owned();
    let (status, second) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/accounts"),
        Some(json!({
            "name": "Second",
            "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": SECOND_KEY } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {second}");
    let second_id = second["id"].as_str().unwrap().to_owned();

    let (status, updated) = req_json(
        &router,
        &cookie,
        "PUT",
        &format!("/api/mcp-servers/{id}"),
        Some(json!({
            "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": "sk-rotated-primary" } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    let repo = AccountsRepo::new(store.pool().clone(), crypto.clone());
    let primary_secrets = repo.secrets_for_account(&primary_id).await.unwrap();
    assert_eq!(
        primary_secrets.auth_config.api_key.unwrap().value,
        "sk-rotated-primary"
    );
    let second_secrets = repo.secrets_for_account(&second_id).await.unwrap();
    assert_eq!(
        second_secrets.auth_config.api_key.unwrap().value,
        SECOND_KEY,
        "server update must not overwrite a sibling account's key"
    );

    let (status, view) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/disconnect"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert_eq!(view["auth"]["has_api_key"], json!(false));
    assert_eq!(view["account_count"], json!(2));
    let primary_secrets = repo.secrets_for_account(&primary_id).await.unwrap();
    assert!(primary_secrets.auth_config.api_key.is_none());
    let second_secrets = repo.secrets_for_account(&second_id).await.unwrap();
    assert!(second_secrets.auth_config.api_key.is_none());
    let legacy = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto)
        .get(&id)
        .await
        .unwrap()
        .unwrap();
    assert!(legacy.auth_config.api_key.is_none());
}

#[tokio::test]
async fn deleting_account_and_server_cascades_grants_rules_and_oauth_credentials() {
    let (_dir, router, store, crypto) = test_state().await;
    let cookie = login(&router).await;
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "srv-cascade",
            "name": "Cascade OAuth",
            "transport": "streamable_http",
            "url": "http://127.0.0.1:19090/mcp",
            "enabled": false,
            "auth_mode": "oauth2_code",
            "auth": {
                "oauth2": {
                    "client_id": "client-1",
                    "client_secret": CLIENT_SECRET,
                    "scopes": ["read"],
                    "authorize_url": "http://127.0.0.1:19090/authorize",
                    "token_url": "http://127.0.0.1:19090/token"
                }
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    let primary_id = created["accounts"][0]["id"].as_str().unwrap().to_owned();
    let (status, second) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{id}/accounts"),
        Some(json!({
            "name": "Cascade second",
            "auth": {
                "oauth2": {
                    "client_id": "client-second",
                    "client_secret": "second-secret",
                    "scopes": ["read"]
                }
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {second}");
    let second_id = second["id"].as_str().unwrap().to_owned();

    let creds = OAuthCredentialRepo::new(store.pool().clone(), crypto);
    let stored = StoredCredentials {
        client_id: "client-1".into(),
        client_secret: Some("secret".into()),
        access_token: "tok-cascade".into(),
        refresh_token: None,
        expires_at: "2030-01-01T00:00:00Z".into(),
        scope: None,
        token_type: None,
    };
    creds.save(&primary_id, &stored).await.unwrap();
    creds.save(&second_id, &stored).await.unwrap();

    let virtual_repo = VirtualRepo::new(store.pool().clone());
    virtual_repo
        .create_vmcp(
            &NewVmcp {
                slug: "vmcp-cascade".into(),
                name: "Cascade VMCP".into(),
                description: None,
                enabled: false,
            },
            Some(&[
                VmcpToolRule {
                    server_id: id.clone(),
                    account_id: Some(second_id.clone()),
                    tool_pattern: "echo".into(),
                    mode: RuleMode::Include,
                },
                VmcpToolRule {
                    server_id: id.clone(),
                    account_id: Some(primary_id.clone()),
                    tool_pattern: "echo".into(),
                    mode: RuleMode::Include,
                },
            ]),
        )
        .await
        .unwrap();
    let (_key, _token) = virtual_repo
        .create_key_with_grants(&NewKeyWithGrants {
            name: "Cascade key".into(),
            expiry_preset: None,
            expires_at: None,
            created_by_email: None,
            grants: vec![
                Grant {
                    target: GrantTarget::Server(id.clone()),
                    server_id: Some(id.clone()),
                    account_id: Some(second_id.clone()),
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
                Grant {
                    target: GrantTarget::Server(id.clone()),
                    server_id: Some(id.clone()),
                    account_id: Some(primary_id.clone()),
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
            ],
        })
        .await
        .unwrap();

    let (status, _) = req_json(
        &router,
        &cookie,
        "DELETE",
        &format!("/api/mcp-servers/{id}/accounts/{second_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let count = |sql: &'static str, value: String| {
        let pool = store.pool().clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(value)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM mcp_server_accounts WHERE id = ?",
            second_id.clone()
        )
        .await,
        0
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM oauth_credentials WHERE account_id = ?",
            second_id.clone()
        )
        .await,
        0
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM virtual_mcp_tools WHERE account_id = ?",
            second_id.clone()
        )
        .await,
        0
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM virtual_key_grants WHERE account_id = ?",
            second_id.clone()
        )
        .await,
        0
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM oauth_credentials WHERE account_id = ?",
            primary_id.clone()
        )
        .await,
        1
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM mcp_server_accounts WHERE id = ?",
            primary_id.clone()
        )
        .await,
        1
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM virtual_mcp_tools WHERE account_id = ?",
            primary_id.clone()
        )
        .await,
        1
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM virtual_key_grants WHERE account_id = ?",
            primary_id.clone()
        )
        .await,
        1
    );

    let (status, _) = req_json(
        &router,
        &cookie,
        "DELETE",
        &format!("/api/mcp-servers/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM mcp_server_accounts WHERE server_id = ?",
            id.clone()
        )
        .await,
        0
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM oauth_credentials WHERE account_id = ?",
            primary_id.clone()
        )
        .await,
        0
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM virtual_mcp_tools WHERE account_id = ?",
            primary_id.clone()
        )
        .await,
        0
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM virtual_key_grants WHERE account_id = ?",
            primary_id.clone()
        )
        .await,
        0
    );
}

/// Acceptance (saved_not_applied window): an account row saved while no
/// supervisor ever applied it reports `unavailable`, not a perpetual
/// `connecting`. The manager here reads a second, empty store, so no
/// supervisor is ever spawned for the account the handlers write.
#[tokio::test]
async fn account_without_a_supervisor_reports_unavailable_not_connecting() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    let other_crypto = Arc::new(Crypto::resolve(None, other.path()).unwrap());
    let other_store = Store::open(&other.path().join("fmcp.sqlite"))
        .await
        .unwrap();
    let detached_repo = fmcp_store::McpServersRepo::new(other_store.pool().clone(), other_crypto);
    let oauth = Arc::new(test_support::oauth_flow(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        cfg.public_base_url.clone(),
    ));
    let upstreams = Arc::new(test_support::upstream_manager(
        detached_repo,
        crypto.clone(),
        oauth.clone(),
    ));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg.clone()))
        .crypto(crypto.clone())
        .store(store.clone())
        .upstreams(upstreams)
        .build()
        .unwrap();
    let router = router(state);
    let cookie = login(&router).await;

    // The api_key server row survives the failed apply (500 saved_not_applied).
    let (status, created) = req_json(
        &router,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "no-supervisor", "name": "Echo", "transport": "streamable_http",
            "url": "http://127.0.0.1:9/mcp", "enabled": true, "auth_mode": "api_key",
            "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": API_KEY } }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "body: {created}");
    let (status, list) = req_json(&router, &cookie, "GET", "/api/mcp-servers", None).await;
    assert_eq!(status, StatusCode::OK);
    let server_id = list[0]["id"].as_str().expect("server id").to_owned();

    // The account row is likewise saved, but no supervisor applies it.
    let (status, account) = req_json(
        &router,
        &cookie,
        "POST",
        &format!("/api/mcp-servers/{server_id}/accounts"),
        Some(json!({ "name": "No supervisor",
                     "auth": { "api_key": { "location": "header", "name": "X-Api-Key", "value": API_KEY } } })),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "body: {account}");
    let (status, stored) = req_json(
        &router,
        &cookie,
        "GET",
        &format!("/api/mcp-servers/{server_id}/accounts"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {stored}");
    let rows = stored.as_array().expect("account rows");
    assert_eq!(rows.len(), 2, "primary + saved second account: {stored:?}");
    for row in rows {
        assert_eq!(
            row["status"], "unavailable",
            "no supervisor must read unavailable, not connecting: {row}"
        );
    }
}
