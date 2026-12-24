//! Integration tests for virtual keys + virtual MCP admin routes (T16).
//!
//! The router is driven through `tower::ServiceExt::oneshot` — no socket is
//! bound. A probe route guarded by the virtual-key extractor stands in for
//! the MCP inbound endpoint (T17) to prove header handling and the identical
//! 401 `invalid_api_key` body for every failure cause.

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode, header::COOKIE};
use axum::routing::get;
use fmcp_auth::virtual_key::VirtualKeyAuth;
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::types::{AuthConfig, McpServerRecord, Transport};
use fmcp_server::middleware::AuthedVirtualKey;
use fmcp_server::{AppState, AppStateBuilder, router};
use fmcp_store::Store;
use fmcp_store::r#virtual::{Grant, GrantMode, GrantTarget, VirtualRepo};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";

/// The one wire body every virtual-key authentication failure must produce.
fn invalid_key_body() -> Value {
    json!({"error": {"code": "invalid_api_key", "message": "Invalid API key."}})
}

/// Real state: temp DB, seeded admin. Returns (dir, state, admin router,
/// probe router) so store-level read-backs and the extractor probe share one
/// database.
async fn test_state() -> (tempfile::TempDir, AppState, axum::Router, axum::Router) {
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
    let probe = axum::Router::new()
        .route("/probe-key", get(probe_handler))
        .with_state(state.clone());
    let admin = router(state.clone());
    (dir, state, admin, probe)
}

async fn probe_handler(State(_state): State<AppState>, key: AuthedVirtualKey) -> Json<Value> {
    Json(json!({
        "key_id": key.0.key_id,
        "grants": key.0.grants.len(),
    }))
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

/// Authenticated JSON request helper returning (status, body).
async fn req_json(
    router: &axum::Router,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    builder = builder.header(COOKIE, cookie);
    builder = builder.header("host", "127.0.0.1");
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

/// Probe request with raw headers: (name, value) pairs.
async fn probe_req(router: &axum::Router, headers: &[(&str, &str)]) -> (StatusCode, Value) {
    let mut builder = Request::builder().method("GET").uri("/probe-key");
    builder = builder.header("host", "127.0.0.1");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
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

fn virtual_repo(state: &AppState) -> VirtualRepo {
    VirtualRepo::new(state.store.pool().clone())
}

/// Acceptance: the plaintext token appears only in the create response;
/// list/get never carry it; VirtualKeyAuth accepts it afterwards.
#[tokio::test]
async fn create_key_token_only_in_create_response() {
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;

    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "ci" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let token = created["token"].as_str().expect("token in create response");
    assert_eq!(token.len(), 47, "token is fmk_ + 43 chars: {token}");
    assert!(token.starts_with("fmk_"), "token prefix: {token}");
    let key_id = created["id"]
        .as_str()
        .expect("id in create response")
        .to_owned();
    assert_eq!(created["name"], "ci");
    assert!(created["expires_at"].is_null());

    let (status, list) = req_json(&admin, &cookie, "GET", "/api/virtual-keys", None).await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(
        !list.to_string().contains(token),
        "list must never carry the plaintext token: {list}"
    );
    // display_id is a non-secret label (fmk_… + UUID head), never a
    // slice of the token (/ship low).
    let display_id = list[0]["display_id"].as_str().expect("display_id present");
    assert!(display_id.starts_with("fmk_"), "display_id: {display_id}");
    assert!(
        !token.starts_with(display_id),
        "display_id must not be a token prefix: {display_id}"
    );

    // The same token authenticates through the auth service.
    let auth = VirtualKeyAuth::new(Arc::new(virtual_repo(&state)));
    let authed = auth.authenticate(token).await.unwrap();
    assert_eq!(authed.id, key_id);
}

/// Acceptance: Bearer and x-api-key are both accepted; conflicting headers,
/// malformed/unknown/revoked/expired tokens and missing headers all produce
/// the identical 401 `invalid_api_key` body.
#[tokio::test]
async fn header_extraction_and_identical_401s() {
    let (_dir, _state, admin, probe) = test_state().await;
    let cookie = login(&admin).await;

    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "main" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let token = created["token"].as_str().unwrap().to_owned();
    let key_id = created["id"].as_str().unwrap().to_owned();
    let bearer = format!("Bearer {token}");

    // Valid via Bearer, via x-api-key, and via both (identical value).
    for headers in [
        vec![("authorization", bearer.as_str())],
        vec![("x-api-key", token.as_str())],
        vec![
            ("authorization", bearer.as_str()),
            ("x-api-key", token.as_str()),
        ],
    ] {
        let (status, body) = probe_req(&probe, &headers).await;
        assert_eq!(status, StatusCode::OK, "headers {headers:?} body: {body}");
        assert_eq!(body["key_id"], key_id);
    }

    // Every failure cause: identical status and body.
    let expected = (StatusCode::UNAUTHORIZED, invalid_key_body());
    let unknown = format!("fmk_{}", "A".repeat(43));
    let failures: Vec<Vec<(&str, String)>> = vec![
        vec![], // missing headers
        vec![("authorization", "garbage".to_owned())],
        vec![("authorization", "Bearer not-a-real-token".to_owned())],
        vec![("authorization", format!("Bearer {unknown}"))],
        vec![
            ("authorization", bearer.clone()),
            ("x-api-key", unknown.clone()),
        ],
    ];
    for headers in &failures {
        let refs: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
        let got = probe_req(&probe, &refs).await;
        assert_eq!(got, expected, "headers {headers:?}");
    }

    // touch: a successful probe stamps last_used_at.
    let (status, list) = req_json(&admin, &cookie, "GET", "/api/virtual-keys", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        list[0]["last_used_at"].is_string(),
        "last_used_at set after probe: {list}"
    );

    // Revoked: identical 401 keeps the key record (revoked_at set).
    let (status, _) = req_json(
        &admin,
        &cookie,
        "DELETE",
        &format!("/api/virtual-keys/{key_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let got = probe_req(&probe, &[("authorization", &bearer)]).await;
    assert_eq!(got, expected, "revoked key");
    let (status, list) = req_json(&admin, &cookie, "GET", "/api/virtual-keys", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(list[0]["revoked_at"].is_string(), "revoked_at set: {list}");

    // Expired: identical 401.
    let (status, expired) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "old", "expires_at": "2000-01-01T00:00:00Z" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {expired}");
    let expired_token = expired["token"].as_str().unwrap();
    let got = probe_req(
        &probe,
        &[("authorization", &format!("Bearer {expired_token}"))],
    )
    .await;
    assert_eq!(got, expected, "expired key");

    // Bad expiry format is a validation error, not a silent store.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "bad", "expires_at": "not-a-date" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "validation_error");
}

/// Acceptance: grants persist, read back through the store and the
/// authenticator; unknown targets/modes are validation errors.
#[tokio::test]
async fn grants_persist_and_read_back() {
    let (_dir, state, admin, probe) = test_state().await;
    let cookie = login(&admin).await;

    // A real registry row so the grant target validates.
    state
        .mcp_servers_repo()
        .insert(&McpServerRecord {
            id: "srv-grants-1".into(),
            slug: "grantsvc".into(),
            name: "Grant Svc".into(),
            transport: Transport::StreamableHttp,
            url: Some("https://example.invalid/mcp".into()),
            command: None,
            args: vec![],
            env: Default::default(),
            auth_mode: fmcp_mcp::types::AuthMode::None,
            auth_config: AuthConfig::default(),
            enabled: false,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        })
        .await
        .unwrap();

    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "scoped" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let token = created["token"].as_str().unwrap().to_owned();
    let key_id = created["id"].as_str().unwrap().to_owned();

    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [
                { "target_kind": "server", "target_id": "srv-grants-1", "mode": "all" },
                { "target_kind": "server", "target_id": "srv-grants-1", "tool_pattern": "get_*", "mode": "include" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let stored = virtual_repo(&state).grants_for_key(&key_id).await.unwrap();
    assert_eq!(stored.len(), 2, "grants read back from store: {stored:?}");
    // D2: server-target grants are stored scoped to their own server.
    assert!(stored.contains(&Grant {
        target: GrantTarget::Server("srv-grants-1".into()),
        server_id: Some("srv-grants-1".into()),
        tool_pattern: None,
        mode: GrantMode::All,
    }));
    assert!(stored.contains(&Grant {
        target: GrantTarget::Server("srv-grants-1".into()),
        server_id: Some("srv-grants-1".into()),
        tool_pattern: Some("get_*".into()),
        mode: GrantMode::Include,
    }));

    // The authenticator surfaces the same grants for the MCP path.
    let auth = VirtualKeyAuth::new(Arc::new(virtual_repo(&state)));
    let authed = auth.authenticate_key(&token).await.unwrap();
    assert_eq!(authed.key_id, key_id);
    assert_eq!(authed.grants.len(), 2);

    // Probe sees both grants.
    let (status, body) = probe_req(&probe, &[("authorization", &format!("Bearer {token}"))]).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["grants"], 2);

    // Unknown target and unknown mode are validation errors.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [{ "target_kind": "server", "target_id": "nope", "mode": "all" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [{ "target_kind": "server", "target_id": "srv-grants-1", "mode": "bogus" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    // Unknown key id -> 404.
    let (status, _) = req_json(
        &admin,
        &cookie,
        "PUT",
        "/api/virtual-keys/missing/grants",
        Some(json!({ "grants": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// D1: `GET /api/virtual-keys/{id}/grants` returns the stored grant set
/// in store wire shape (target object + `server_id` scope present only
/// when scoped), so the editor seeds from reality; unknown key → 404.
#[tokio::test]
async fn get_grants_returns_stored_scoped_grants() {
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;

    // Real VMCP + rule so a scoped grant validates. The rule's server
    // must exist as a registry row first (FK on virtual_mcp_tools).
    let vrepo = virtual_repo(&state);
    state
        .mcp_servers_repo()
        .insert(&McpServerRecord {
            id: "srv-grants-1".into(),
            slug: "grantsvc".into(),
            name: "Grant Svc".into(),
            transport: Transport::StreamableHttp,
            url: Some("https://example.invalid/mcp".into()),
            command: None,
            args: vec![],
            env: Default::default(),
            auth_mode: fmcp_mcp::types::AuthMode::None,
            auth_config: AuthConfig::default(),
            enabled: false,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        })
        .await
        .unwrap();
    let vmcp = vrepo
        .create_vmcp(
            &fmcp_store::r#virtual::NewVmcp {
                slug: "d1scope".into(),
                name: "D1 scope".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();
    vrepo
        .set_vmcp_tools(
            &vmcp.id,
            &[fmcp_store::r#virtual::VmcpToolRule {
                server_id: "srv-grants-1".into(),
                tool_pattern: "*".into(),
                mode: fmcp_store::r#virtual::RuleMode::Include,
            }],
        )
        .await
        .unwrap();

    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "d1" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let key_id = created["id"].as_str().unwrap().to_owned();

    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [
                { "target_kind": "vmcp", "target_id": vmcp.id, "server_id": "srv-grants-1", "tool_pattern": "get_users", "mode": "include" },
                { "target_kind": "vmcp", "target_id": vmcp.id, "tool_pattern": "legacy_*", "mode": "exclude" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let (status, grants) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}/grants"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {grants}");
    let grants = grants.as_array().expect("grants is an array");
    assert_eq!(grants.len(), 2, "grants: {grants:?}");
    let scoped = grants
        .iter()
        .find(|g| g["server_id"] == json!("srv-grants-1"))
        .expect("scoped grant present");
    assert_eq!(scoped["target"], json!({ "Vmcp": vmcp.id }));
    assert_eq!(scoped["tool_pattern"], json!("get_users"));
    assert_eq!(scoped["mode"], json!("include"));
    let legacy = grants
        .iter()
        .find(|g| g.get("server_id").is_none())
        .expect("unscoped legacy grant carries no server_id field");
    assert_eq!(legacy["tool_pattern"], json!("legacy_*"));

    let (status, _) = req_json(
        &admin,
        &cookie,
        "GET",
        "/api/virtual-keys/missing/grants",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// D2 validation: a VMCP grant scoped to a server that has no rules in
/// that VMCP is a 400 on field `server_id`; a server-target grant
/// scoped to a different server is likewise rejected.
#[tokio::test]
async fn scoped_grants_validate_against_targets() {
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    let vrepo = virtual_repo(&state);
    state
        .mcp_servers_repo()
        .insert(&McpServerRecord {
            id: "srv-in".into(),
            slug: "insvc".into(),
            name: "In Svc".into(),
            transport: Transport::StreamableHttp,
            url: Some("https://example.invalid/mcp".into()),
            command: None,
            args: vec![],
            env: Default::default(),
            auth_mode: fmcp_mcp::types::AuthMode::None,
            auth_config: AuthConfig::default(),
            enabled: false,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        })
        .await
        .unwrap();
    let vmcp = vrepo
        .create_vmcp(
            &fmcp_store::r#virtual::NewVmcp {
                slug: "d2scope".into(),
                name: "D2 scope".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();
    vrepo
        .set_vmcp_tools(
            &vmcp.id,
            &[fmcp_store::r#virtual::VmcpToolRule {
                server_id: "srv-in".into(),
                tool_pattern: "*".into(),
                mode: fmcp_store::r#virtual::RuleMode::Include,
            }],
        )
        .await
        .unwrap();

    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "d2" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let key_id = created["id"].as_str().unwrap().to_owned();

    // VMCP scope naming a server outside this VMCP -> 400 server_id.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [
                { "target_kind": "vmcp", "target_id": vmcp.id, "server_id": "srv-out", "tool_pattern": "get_users", "mode": "include" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("server_id"),
        "body: {body}"
    );

    // Server target scoped to a different server -> 400 server_id.
    state
        .mcp_servers_repo()
        .insert(&McpServerRecord {
            id: "srv-target".into(),
            slug: "targetsvc".into(),
            name: "Target Svc".into(),
            transport: Transport::StreamableHttp,
            url: Some("https://example.invalid/mcp".into()),
            command: None,
            args: vec![],
            env: Default::default(),
            auth_mode: fmcp_mcp::types::AuthMode::None,
            auth_config: AuthConfig::default(),
            enabled: false,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        })
        .await
        .unwrap();
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [
                { "target_kind": "server", "target_id": "srv-target", "server_id": "srv-other", "mode": "all" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("server_id"),
        "body: {body}"
    );
}

/// Bind an in-process echo upstream (no required header); returns its URL.
async fn spawn_echo() -> String {
    fmcp_mcp::fixture::spawn_echo_http(CancellationToken::new(), None).await
}

/// Poll the layer-1 tool cache until the echo tool appears.
async fn wait_for_echo_tool(admin: &axum::Router, cookie: &str, server_id: &str) {
    for _ in 0..100 {
        let (status, body) = req_json(
            admin,
            cookie,
            "GET",
            &format!("/api/mcp-servers/{server_id}/tools"),
            None,
        )
        .await;
        if status == StatusCode::OK && body["tools"].as_array().is_some_and(|t| t.len() == 1) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("echo tools never appeared for server {server_id}");
}

/// /ship R1: preview `stale` is pinned deterministically, per server.
/// Server A is a real echo upstream: the supervisor publishes its
/// Connected status BEFORE the snapshot, and `tools()` derives `stale`
/// from that status — once the snapshot is visible the flag is
/// deterministically `false` (an always-true/inverted mapping would
/// fail). Killing A's listener + requesting an immediate reconnect
/// flips it to `true` while the snapshot keeps serving (the same
/// mechanism `tools_served_from_cache_while_down` pins at the manager
/// layer), which pins the other direction without any test-only
/// status hook. Server B (registered, never connected) has no
/// snapshot and contributes no preview rows.
#[tokio::test]
async fn preview_stale_flag_tracks_snapshot_presence() {
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;

    // Server A: real echo upstream with a published snapshot. The
    // listener token is kept so the test can kill the upstream later.
    let upstream_ct = CancellationToken::new();
    let url = fmcp_mcp::fixture::spawn_echo_http(upstream_ct.clone(), None).await;
    let (status, created_a) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "echo-a",
            "name": "Echo A",
            "transport": "streamable_http",
            "url": url,
            "enabled": true,
            "auth_mode": "none",
            "auth": {}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created_a}");
    let server_a = created_a["id"].as_str().unwrap().to_owned();
    wait_for_echo_tool(&admin, &cookie, &server_a).await;

    // Server B: registered but never connected — no snapshot at all.
    let (status, created_b) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "echo-b",
            "name": "Echo B",
            "transport": "streamable_http",
            "url": "http://127.0.0.1:1/unused",
            "enabled": false,
            "auth_mode": "none",
            "auth": {}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created_b}");
    let server_b = created_b["id"].as_str().unwrap().to_owned();

    let (status, vmcp) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-mcp",
        Some(json!({ "slug": "stalevm", "name": "Stale VM" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    let vmcp_id = vmcp["id"].as_str().unwrap().to_owned();

    let (status, _) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-mcp/{vmcp_id}/tools"),
        Some(json!({
            "tools": [
                { "server_id": server_a, "tool_pattern": "echo", "mode": "include" },
                { "server_id": server_b, "tool_pattern": "echo", "mode": "include" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, preview) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-mcp/{vmcp_id}/preview-tools"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {preview}");
    let stale_a = preview["stale_by_server"][server_a.as_str()].clone();
    let stale_b = preview["stale_by_server"][server_b.as_str()].clone();
    let preview = preview["tools"].as_array().expect("preview tools array");
    // Only server A's tool surfaces (B has no snapshot to serve).
    assert_eq!(preview.len(), 1, "preview: {preview:?}");
    assert_eq!(preview[0]["server_id"], json!(server_a));
    // Deterministic: Connected is published before the snapshot, so a
    // visible snapshot in this harness always reads stale=false. An
    // always-true (or inverted) mapping fails this assertion.
    assert_eq!(preview[0]["stale"], json!(false), "preview: {preview:?}");
    // The envelope carries B's snapshot-absence even though B
    // contributes zero tool rows — the only signal the UI's stale
    // badge can honestly show for the unscoped group.
    assert_eq!(stale_a, json!(false), "envelope stale A");
    assert_eq!(stale_b, json!(true), "envelope stale B (no snapshot)");
    assert!(
        matches!(
            state.upstreams.status(&server_a),
            Some(fmcp_mcp::types::ServerStatus::Connected { .. })
        ),
        "server A must be Connected for the stale=false pin"
    );

    // Kill the upstream and force an immediate reconnect cycle: the
    // supervisor leaves Connected (Reconnecting against the dead
    // listener) while the layer-1 snapshot keeps serving — the same
    // row must now read stale=true. Poll the manager status (not the
    // preview) so the flip is observed deterministically; the wait
    // spans a dead-connect attempt, which can spend the transport's
    // 10 s timeout (same bound as the manager-layer pin).
    upstream_ct.cancel();
    state
        .upstreams
        .reconnect_now(&server_a)
        .await
        .expect("reconnect request accepted");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
    loop {
        let status = state.upstreams.status(&server_a);
        if !matches!(
            status,
            Some(fmcp_mcp::types::ServerStatus::Connected { .. })
        ) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "server A never left Connected after upstream kill; status: {status:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let (status, preview) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-mcp/{vmcp_id}/preview-tools"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {preview}");
    assert_eq!(
        preview["stale_by_server"][server_a.as_str()],
        json!(true),
        "envelope stale A after kill: {preview:?}"
    );
    let preview = preview["tools"].as_array().expect("preview tools array");
    assert_eq!(
        preview.len(),
        1,
        "cached snapshot still serves: {preview:?}"
    );
    assert_eq!(preview[0]["server_id"], json!(server_a));
    assert_eq!(
        preview[0]["stale"],
        json!(true),
        "disconnected snapshot must read stale=true: {preview:?}"
    );
}

/// Acceptance: VMCP CRUD works and preview-tools resolves through the same
/// `visible_tools` matcher the MCP path will use (VMCP rules only).
#[tokio::test]
async fn vmcp_crud_and_preview_tools() {
    let (_dir, _state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;

    let url = spawn_echo().await;
    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/mcp-servers",
        Some(json!({
            "slug": "echo1",
            "name": "Echo",
            "transport": "streamable_http",
            "url": url,
            "enabled": true,
            "auth_mode": "none",
            "auth": {}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let server_id = created["id"].as_str().unwrap().to_owned();
    wait_for_echo_tool(&admin, &cookie, &server_id).await;

    let (status, vmcp) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-mcp",
        Some(json!({ "slug": "writing", "name": "Writing stack" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    let vmcp_id = vmcp["id"].as_str().unwrap().to_owned();
    assert_eq!(vmcp["slug"], "writing");

    // Duplicate slug conflicts.
    let (status, _) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-mcp",
        Some(json!({ "slug": "writing", "name": "Other" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Include the echo tool; preview shows exactly the VMCP view.
    let (status, vmcp) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-mcp/{vmcp_id}/tools"),
        Some(json!({
            "tools": [{ "server_id": server_id, "tool_pattern": "echo", "mode": "include" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {vmcp}");
    assert_eq!(vmcp["tools"].as_array().unwrap().len(), 1);

    let (status, preview) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-mcp/{vmcp_id}/preview-tools"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {preview}");
    // Envelope: stale_by_server mirrors the per-tool flag for every
    // member server (here the single echo server; exact per-tool
    // values are pinned deterministically by
    // `preview_stale_flag_tracks_snapshot_presence`).
    assert_eq!(
        preview["stale_by_server"][&server_id], preview["tools"][0]["stale"],
        "envelope must mirror per-tool stale: {preview:?}"
    );
    let preview = preview["tools"].as_array().expect("preview tools array");
    assert_eq!(preview.len(), 1, "preview: {preview:?}");
    assert_eq!(preview[0]["exposed_name"], "__writing__echo");
    assert_eq!(preview[0]["server_slug"], "echo1");
    assert_eq!(preview[0]["tool"], "echo");
    // D2: preview carries the originating server id so the UI groups
    // tools by server instead of guessing from exposed names.
    assert_eq!(preview[0]["server_id"], json!(server_id));
    assert!(
        preview[0]["stale"].is_boolean(),
        "preview stale flag present: {preview:?}",
    );

    // Excluding the only tool empties the preview.
    let (status, _) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-mcp/{vmcp_id}/tools"),
        Some(json!({
            "tools": [{ "server_id": server_id, "tool_pattern": "echo", "mode": "exclude" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, preview) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-mcp/{vmcp_id}/preview-tools"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        preview["tools"].as_array().unwrap().len(),
        0,
        "preview: {preview}"
    );
    assert!(
        preview["stale_by_server"].is_object(),
        "envelope stale map present even when empty: {preview:?}"
    );

    // Unknown server in a rule is a validation error.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-mcp/{vmcp_id}/tools"),
        Some(json!({
            "tools": [{ "server_id": "missing", "tool_pattern": "echo", "mode": "include" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    // Update + delete roundtrip.
    let (status, vmcp) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-mcp/{vmcp_id}"),
        Some(json!({ "name": "Renamed stack" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {vmcp}");
    assert_eq!(vmcp["name"], "Renamed stack");

    let (status, _) = req_json(
        &admin,
        &cookie,
        "DELETE",
        &format!("/api/virtual-mcp/{vmcp_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-mcp/{vmcp_id}/preview-tools"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// R7: the per-request existence caches in `set_grants`/`set_tools`
/// must not leak verdicts across targets or change error precedence.
/// Interleaving a valid target, an invalid one, then the valid one
/// again (and a second invalid target on the other kind) pins both:
/// a cache keyed without the target would wrongly accept the invalid
/// rows; a cache that skipped the repeat lookup would mis-order the
/// first failing grant.
#[tokio::test]
async fn existence_cache_keeps_per_target_verdicts_and_precedence() {
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    let vrepo = virtual_repo(&state);

    for (id, slug) in [("srv-good", "goodsvc"), ("srv-good2", "goodsvc2")] {
        state
            .mcp_servers_repo()
            .insert(&McpServerRecord {
                id: id.into(),
                slug: slug.into(),
                name: slug.into(),
                transport: Transport::StreamableHttp,
                url: Some("https://example.invalid/mcp".into()),
                command: None,
                args: vec![],
                env: Default::default(),
                auth_mode: fmcp_mcp::types::AuthMode::None,
                auth_config: AuthConfig::default(),
                enabled: false,
                created_at: "2026-12-09T00:00:00Z".into(),
                updated_at: "2026-12-09T00:00:00Z".into(),
                verified_at: None,
            })
            .await
            .unwrap();
    }
    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "cachepin" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let key_id = created["id"].as_str().unwrap().to_owned();

    // valid(srv-good) → invalid(srv-missing) → valid(srv-good2):
    // must 400 on target_id (the missing server), not silently pass.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [
                { "target_kind": "server", "target_id": "srv-good", "mode": "include", "tool_pattern": "a" },
                { "target_kind": "server", "target_id": "srv-missing", "mode": "include", "tool_pattern": "b" },
                { "target_kind": "server", "target_id": "srv-good2", "mode": "include", "tool_pattern": "c" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("target_id"),
        "body: {body}"
    );

    // Repeated VALID target twice in one request still succeeds
    // (cache hit path), and the stored set keeps both rows.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [
                { "target_kind": "server", "target_id": "srv-good", "mode": "include", "tool_pattern": "a" },
                { "target_kind": "server", "target_id": "srv-good", "mode": "include", "tool_pattern": "b" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body.as_array().unwrap().len(), 2, "body: {body}");

    // set_tools: valid → invalid → valid interleaving likewise 400s.
    let (status, vmcp) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-mcp",
        Some(json!({ "slug": "cachepin", "name": "Cache Pin" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    let vmcp_id = vmcp["id"].as_str().unwrap().to_owned();
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-mcp/{vmcp_id}/tools"),
        Some(json!({
            "tools": [
                { "server_id": "srv-good", "tool_pattern": "a", "mode": "include" },
                { "server_id": "srv-missing", "tool_pattern": "b", "mode": "include" },
                { "server_id": "srv-good", "tool_pattern": "c", "mode": "include" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("server_id"),
        "body: {body}"
    );
    let _ = vrepo;
}

/// Credential-carrying responses must never be retained by shared
/// caches: login and one-time token creation both send
/// `Cache-Control: no-store`.
#[tokio::test]
async fn credential_responses_carry_no_store() {
    let (_dir, _state, admin, _probe) = test_state().await;

    let resp = admin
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
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .expect("login no-store")
            .to_str()
            .unwrap(),
        "no-store"
    );
    let cookie = resp
        .headers()
        .get("set-cookie")
        .expect("login sets fmcp_session")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();

    let resp = admin
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/virtual-keys")
                .header("content-type", "application/json")
                .header("host", "127.0.0.1")
                .header(COOKIE, &cookie)
                .body(Body::from(json!({ "name": "nostore" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .expect("create-key no-store")
            .to_str()
            .unwrap(),
        "no-store"
    );
}

/// Admin routes stay behind admin session auth.
#[tokio::test]
async fn admin_routes_require_session() {
    let (_dir, _state, admin, _probe) = test_state().await;
    for uri in ["/api/virtual-keys", "/api/virtual-mcp"] {
        let resp = admin
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(uri)
                    .header("host", "127.0.0.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "uri {uri}");
    }
}
