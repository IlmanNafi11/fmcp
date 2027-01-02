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
use fmcp_store::r#virtual::{Grant, GrantMode, GrantTarget, VirtualRepo};
use fmcp_store::{NewAccount, Store};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

#[path = "support/query_log.rs"]
mod query_log;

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

async fn insert_server_with_auth(
    state: &AppState,
    id: &str,
    slug: &str,
    name: &str,
    enabled: bool,
    auth_mode: fmcp_mcp::types::AuthMode,
) {
    state
        .mcp_servers_repo()
        .insert(&McpServerRecord {
            id: id.into(),
            slug: slug.into(),
            name: name.into(),
            transport: Transport::StreamableHttp,
            url: Some("https://example.invalid/mcp".into()),
            command: None,
            args: vec![],
            env: Default::default(),
            auth_mode,
            auth_config: AuthConfig::default(),
            enabled,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        })
        .await
        .unwrap();
}

/// Insert one upstream registry row so grant targets validate.
async fn insert_server(state: &AppState, id: &str, slug: &str, name: &str, enabled: bool) {
    insert_server_with_auth(
        state,
        id,
        slug,
        name,
        enabled,
        fmcp_mcp::types::AuthMode::None,
    )
    .await;
}

/// Insert an api_key server and add a second account; returns
/// `(primary_account_id, second_account_id)`.
async fn insert_multi_account_server(
    state: &AppState,
    id: &str,
    slug: &str,
    name: &str,
) -> (String, String) {
    insert_server_with_auth(
        state,
        id,
        slug,
        name,
        true,
        fmcp_mcp::types::AuthMode::ApiKey,
    )
    .await;
    let primary = primary_account_id(state, id).await;
    let second = state
        .accounts_repo()
        .insert(&NewAccount {
            server_id: id.into(),
            name: "Personal".into(),
            email: None,
            enabled: true,
            auth_config: AuthConfig::default(),
            env: Default::default(),
        })
        .await
        .unwrap()
        .id;
    (primary, second)
}

async fn primary_account_id(state: &AppState, server_id: &str) -> String {
    state
        .accounts_repo()
        .primary_for_server(server_id)
        .await
        .unwrap()
        .expect("server has a primary account")
        .id
}

/// Create a key with `never` expiry and one `all` server grant; returns
/// (id, token, full response body).
async fn create_key(
    admin: &axum::Router,
    cookie: &str,
    name: &str,
    server_id: &str,
) -> (String, String, Value) {
    let (status, created) = req_json(
        admin,
        cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": name,
            "expiry_preset": "never",
            "grants": [{ "target_kind": "server", "target_id": server_id, "mode": "all" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create key body: {created}");
    let id = created["id"]
        .as_str()
        .expect("id in create response")
        .to_owned();
    let token = created["token"]
        .as_str()
        .expect("token in create response")
        .to_owned();
    (id, token, created)
}

/// Force a key's stored expiry into the past (create always maps a preset
/// to a future date, so expired rows are seeded directly).
async fn force_expire(state: &AppState, key_id: &str) {
    sqlx::query("UPDATE virtual_keys SET expires_at = '2000-01-01T00:00:00Z' WHERE id = ?")
        .bind(key_id)
        .execute(state.store.pool())
        .await
        .unwrap();
}

/// Acceptance: the plaintext token appears only in the create/rotate
/// responses; list/get never carry it; VirtualKeyAuth accepts it afterwards.
#[tokio::test]
async fn create_key_token_only_in_create_response() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    insert_server(&state, "srv-ci", "cisvc", "CI Svc", true).await;

    let (key_id, token, created) = create_key(&admin, &cookie, "ci", "srv-ci").await;
    assert_eq!(token.len(), 47, "token is fmk_ + 43 chars: {token}");
    assert!(token.starts_with("fmk_"), "token prefix: {token}");
    assert_eq!(created["name"], "ci");
    assert!(created["expires_at"].is_null());
    assert_eq!(created["expiry_preset"], "never");
    assert_eq!(created["status"], "active");
    assert_eq!(created["created_by_email"], EMAIL);
    assert_eq!(created["rotation_count"], 0);
    assert_eq!(created["rotated_from_id"], Value::Null);
    let account_id = primary_account_id(&state, "srv-ci").await;
    assert_eq!(
        created["grants_summary"],
        json!({ "server_ids": ["srv-ci"], "vmcp_ids": [], "account_ids": [account_id], "scoped_rows": 0 })
    );

    let (status, list) = req_json(&admin, &cookie, "GET", "/api/virtual-keys", None).await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(
        !list.to_string().contains(&token),
        "list must never carry the plaintext token: {list}"
    );
    assert!(
        list.to_string().find("token_hash").is_none(),
        "no hash on wire"
    );
    for field in [
        "status",
        "expiry_preset",
        "created_by_email",
        "rotation_count",
        "rotated_from_id",
        "grants_summary",
    ] {
        assert!(list[0].get(field).is_some(), "list row has {field}: {list}");
    }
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
    let authed = auth.authenticate(&token).await.unwrap();
    assert_eq!(authed.id, key_id);
}

/// Acceptance: Bearer and x-api-key are both accepted; conflicting headers,
/// malformed/unknown/revoked/expired tokens and missing headers all produce
/// the identical 401 `invalid_api_key` body.
#[tokio::test]
async fn header_extraction_and_identical_401s() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, probe) = test_state().await;
    let cookie = login(&admin).await;
    insert_server(&state, "srv-main", "mainsvc", "Main Svc", true).await;

    let (key_id, token, _created) = create_key(&admin, &cookie, "main", "srv-main").await;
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
    let (old_id, expired_token, _) = create_key(&admin, &cookie, "old", "srv-main").await;
    force_expire(&state, &old_id).await;
    let got = probe_req(
        &probe,
        &[("authorization", &format!("Bearer {expired_token}"))],
    )
    .await;
    assert_eq!(got, expected, "expired key");
    let (status, list) = req_json(&admin, &cookie, "GET", "/api/virtual-keys", None).await;
    assert_eq!(status, StatusCode::OK);
    let old_row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == old_id.as_str())
        .expect("expired row listed");
    assert_eq!(
        old_row["status"], "expired",
        "server-computed status: {old_row}"
    );

    // An unknown expiry preset is a field-named validation error.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "bad",
            "expiry_preset": "45d",
            "grants": [{ "target_kind": "server", "target_id": "srv-main", "mode": "all" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "validation_error");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("expiry_preset"),
        "names the field: {body}"
    );
}

/// Acceptance: grants persist, read back through the store and the
/// authenticator; unknown targets/modes are validation errors.
#[tokio::test]
async fn grants_persist_and_read_back() {
    let _serial = query_log::serial().await;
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

    let (key_id, token, created) = create_key(&admin, &cookie, "scoped", "srv-grants-1").await;
    assert_eq!(
        created["grants_summary"]["server_ids"],
        json!(["srv-grants-1"]),
        "create response carries the summary: {created}"
    );

    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({
            "grants": [
                { "target_kind": "server", "target_id": "srv-grants-1", "mode": "all" },
                { "target_kind": "server", "target_id": "srv-grants-1", "tool_pattern": "get_*", "mode": "include" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["grants_summary"]["scoped_rows"], 1, "body: {body}");

    let account_id = primary_account_id(&state, "srv-grants-1").await;
    let stored = virtual_repo(&state).grants_for_key(&key_id).await.unwrap();
    assert_eq!(stored.len(), 2, "grants read back from store: {stored:?}");
    // D2: server-target grants are stored scoped to their own server and
    // resolved to the server's primary account.
    assert!(stored.contains(&Grant {
        target: GrantTarget::Server("srv-grants-1".into()),
        server_id: Some("srv-grants-1".into()),
        account_id: Some(account_id.clone()),
        tool_pattern: None,
        mode: GrantMode::All,
    }));
    assert!(stored.contains(&Grant {
        target: GrantTarget::Server("srv-grants-1".into()),
        server_id: Some("srv-grants-1".into()),
        account_id: Some(account_id),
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
        &format!("/api/virtual-keys/{key_id}"),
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
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({
            "grants": [{ "target_kind": "server", "target_id": "srv-grants-1", "mode": "bogus" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    // Empty replacement is rejected and writes nothing.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({ "grants": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(
        body["error"]["message"],
        "validation error: grants: at least one server or virtual mcp"
    );
    assert_eq!(
        virtual_repo(&state)
            .grants_for_key(&key_id)
            .await
            .unwrap()
            .len(),
        2
    );

    // Unknown key id -> 404.
    let (status, _) = req_json(
        &admin,
        &cookie,
        "PUT",
        "/api/virtual-keys/missing",
        Some(json!({ "name": "x" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The removed grants routes are gone (router fallback 404).
    for (method, uri) in [
        ("GET", format!("/api/virtual-keys/{key_id}/grants")),
        ("PUT", format!("/api/virtual-keys/{key_id}/grants")),
    ] {
        let (status, body) = req_json(&admin, &cookie, method, &uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}: {body}");
    }
}

/// D1 (§18/§19): `GET /api/virtual-keys/{id}` returns the stored grant set
/// in store wire shape (target object + `server_id` scope present only
/// when scoped), and `GET /{id}/view` resolves names and reach without
/// writing; unknown key → 404 on both.
#[tokio::test]
async fn get_key_detail_and_view_return_stored_scoped_grants() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;

    // Real VMCP + rule so a scoped grant validates. The rule's server
    // must exist as a registry row first (FK on virtual_mcp_tools).
    let vrepo = virtual_repo(&state);
    insert_server(&state, "srv-grants-1", "grantsvc", "Grant Svc", false).await;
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
                account_id: None,
                tool_pattern: "*".into(),
                mode: fmcp_store::r#virtual::RuleMode::Include,
            }],
        )
        .await
        .unwrap();

    let (key_id, _token, _created) = create_key(&admin, &cookie, "d1", "srv-grants-1").await;

    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({
            "grants": [
                { "target_kind": "vmcp", "target_id": vmcp.id, "server_id": "srv-grants-1", "tool_pattern": "get_users", "mode": "include" },
                { "target_kind": "vmcp", "target_id": vmcp.id, "tool_pattern": "legacy_*", "mode": "exclude" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let account_id = primary_account_id(&state, "srv-grants-1").await;
    assert_eq!(
        body["grants_summary"],
        json!({ "server_ids": [], "vmcp_ids": [vmcp.id], "account_ids": [account_id], "scoped_rows": 2 })
    );

    let (status, detail) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    assert_eq!(detail["key"]["id"], key_id.as_str());
    assert_eq!(detail["key"]["status"], "active");
    let grants = detail["grants"].as_array().expect("grants is an array");
    assert_eq!(grants.len(), 2, "grants: {grants:?}");
    let scoped = grants
        .iter()
        .find(|g| g["tool_pattern"] == json!("get_users"))
        .expect("scoped grant present");
    assert_eq!(scoped["target"], json!({ "Vmcp": vmcp.id }));
    assert_eq!(scoped["server_id"], json!("srv-grants-1"));
    assert_eq!(scoped["account_id"], json!(account_id));
    assert_eq!(scoped["mode"], json!("include"));
    let legacy = grants
        .iter()
        .find(|g| g["tool_pattern"] == json!("legacy_*"))
        .expect("pattern grant present");
    assert_eq!(
        legacy["server_id"],
        json!("srv-grants-1"),
        "0020 derives server_id from account_id"
    );
    assert_eq!(legacy["account_id"], json!(account_id));
    assert_eq!(legacy["mode"], json!("exclude"));

    // View grants: one entry per distinct target in first-seen order, names
    // resolved from the store, all=false because patterns narrow it.
    let (status, view) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}/view"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert_eq!(view["key"]["id"], key_id.as_str());
    assert_eq!(view["servers"], json!([]));
    let vmcps = view["vmcps"].as_array().expect("vmcps array");
    assert_eq!(vmcps.len(), 1, "one entry per distinct target: {vmcps:?}");
    assert_eq!(vmcps[0]["id"], vmcp.id.as_str());
    assert_eq!(vmcps[0]["name"], "D1 scope");
    assert_eq!(vmcps[0]["slug"], "d1scope");
    assert_eq!(vmcps[0]["enabled"], true);
    assert_eq!(vmcps[0]["account_id"], json!(account_id));
    assert_eq!(
        vmcps[0]["account_name"],
        json!(
            state
                .accounts_repo()
                .get(&account_id)
                .await
                .unwrap()
                .unwrap()
                .name
        )
    );
    assert_eq!(
        vmcps[0]["tools"],
        json!({ "all": false, "include": ["get_users"], "exclude": ["legacy_*"] })
    );

    for uri in [
        "/api/virtual-keys/missing",
        "/api/virtual-keys/missing/view",
    ] {
        let (status, _) = req_json(&admin, &cookie, "GET", uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "uri {uri}");
    }
}

/// D2 validation: a VMCP grant scoped to a server that has no rules in
/// that VMCP is a 400 on field `server_id`; a server-target grant
/// scoped to a different server is likewise rejected.
#[tokio::test]
async fn scoped_grants_validate_against_targets() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    let vrepo = virtual_repo(&state);
    insert_server(&state, "srv-in", "insvc", "In Svc", false).await;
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
                account_id: None,
                tool_pattern: "*".into(),
                mode: fmcp_store::r#virtual::RuleMode::Include,
            }],
        )
        .await
        .unwrap();

    let (key_id, _token, _created) = create_key(&admin, &cookie, "d2", "srv-in").await;

    // VMCP scope naming a server outside this VMCP -> 400 server_id.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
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
    insert_server(&state, "srv-target", "targetsvc", "Target Svc", false).await;
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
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
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;

    // Server A: real echo upstream with a published snapshot, behind the
    // gated listener so the kill is accept-then-close (no cancel race).
    let upstream = fmcp_mcp::fixture::GatedEcho::start().await;
    let url = upstream.url().to_string();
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

    // Stop the upstream and force an immediate reconnect cycle: the
    // supervisor leaves Connected (Reconnecting against the accept-then-
    // closed listener) while the layer-1 snapshot keeps serving — the
    // same row must now read stale=true. Poll the manager status (not the
    // preview) so the flip is observed deterministically.
    upstream.stop();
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
    let _serial = query_log::serial().await;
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
    assert_eq!(preview[0]["exposed_name"], "__writing__echo1__echo");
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
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    let vrepo = virtual_repo(&state);

    for (id, slug) in [("srv-good", "goodsvc"), ("srv-good2", "goodsvc2")] {
        insert_server(&state, id, slug, slug, false).await;
    }
    let (key_id, _token, _created) = create_key(&admin, &cookie, "cachepin", "srv-good").await;

    // valid(srv-good) → invalid(srv-missing) → valid(srv-good2):
    // must 400 on target_id (the missing server), not silently pass.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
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
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({
            "grants": [
                { "target_kind": "server", "target_id": "srv-good", "mode": "include", "tool_pattern": "a" },
                { "target_kind": "server", "target_id": "srv-good", "mode": "include", "tool_pattern": "b" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(
        virtual_repo(&state)
            .grants_for_key(&key_id)
            .await
            .unwrap()
            .len(),
        2
    );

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
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    insert_server(&state, "srv-nostore", "nostoresvc", "NoStore", true).await;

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

    let create_body = json!({
        "name": "nostore",
        "expiry_preset": "30d",
        "grants": [{ "target_kind": "server", "target_id": "srv-nostore", "mode": "all" }]
    })
    .to_string();
    let resp = admin
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/virtual-keys")
                .header("content-type", "application/json")
                .header("host", "127.0.0.1")
                .header(COOKIE, &cookie)
                .body(Body::from(create_body))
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
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let created: Value = serde_json::from_slice(&bytes).unwrap();
    let key_id = created["id"].as_str().unwrap().to_owned();
    let resp = admin
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/virtual-keys/{key_id}/rotate"))
                .header("host", "127.0.0.1")
                .header(COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .expect("rotate no-store")
            .to_str()
            .unwrap(),
        "no-store"
    );
}

/// Admin routes stay behind admin session auth.
#[tokio::test]
async fn admin_routes_require_session() {
    let _serial = query_log::serial().await;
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

/// §17: create with a server grant and a VMCP grant returns 201 with the
/// token, the extended view fields and the summary counts; an empty grant
/// list returns the exact 400 body and writes nothing.
#[tokio::test]
async fn create_with_server_and_vmcp_grants_and_empty_rejection() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    insert_server(&state, "srv-a", "srva", "Server A", true).await;
    let vmcp = virtual_repo(&state)
        .create_vmcp(
            &fmcp_store::r#virtual::NewVmcp {
                slug: "design".into(),
                name: "Design and docs".into(),
                description: None,
                enabled: true,
            },
            Some(&[fmcp_store::r#virtual::VmcpToolRule {
                server_id: "srv-a".into(),
                account_id: None,
                tool_pattern: "*".into(),
                mode: fmcp_store::r#virtual::RuleMode::Include,
            }]),
        )
        .await
        .unwrap();

    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "Design ops",
            "expiry_preset": "90d",
            "grants": [
                { "target_kind": "server", "target_id": "srv-a", "mode": "all" },
                { "target_kind": "vmcp", "target_id": vmcp.id, "mode": "all" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert!(created["token"].as_str().unwrap().starts_with("fmk_"));
    assert_eq!(created["name"], "Design ops");
    assert_eq!(created["status"], "active");
    assert_eq!(created["expiry_preset"], "90d");
    assert_eq!(created["created_by_email"], EMAIL);
    assert_eq!(created["rotation_count"], 0);
    let account_id = primary_account_id(&state, "srv-a").await;
    assert_eq!(
        created["grants_summary"],
        json!({ "server_ids": ["srv-a"], "vmcp_ids": [vmcp.id], "account_ids": [account_id], "scoped_rows": 0 })
    );
    let expires_at = created["expires_at"].as_str().expect("expires_at set");
    let parsed =
        time::OffsetDateTime::parse(expires_at, &time::format_description::well_known::Rfc3339)
            .expect("RFC3339 expires_at");
    let days = (parsed - time::OffsetDateTime::now_utc()).whole_days();
    assert!((89..=90).contains(&days), "90 days from now, got {days}");

    // Empty grants: exact contract body, nothing written.
    let before = virtual_repo(&state).list_keys().await.unwrap().len();
    let (status, body) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "Empty", "expiry_preset": "never", "grants": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(
        body,
        json!({"error": {"code": "validation_error",
            "message": "validation error: grants: at least one server or virtual mcp"}})
    );
    assert_eq!(
        virtual_repo(&state).list_keys().await.unwrap().len(),
        before
    );

    // Missing expiry preset and a name over 60 chars both name their field.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "x", "grants": [{ "target_kind": "server", "target_id": "srv-a", "mode": "all" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("expiry_preset")
    );
    let long = "a".repeat(61);
    let (status, body) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": long, "expiry_preset": "never", "grants": [{ "target_kind": "server", "target_id": "srv-a", "mode": "all" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(body["error"]["message"].as_str().unwrap().contains("name"));
}

/// §17: preset → expires_at mapping is 30 / 90 / 365 days and null for never.
#[tokio::test]
async fn preset_maps_to_the_right_expires_at() {
    let now = time::OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .unwrap();
    for (preset, days) in [("30d", Some(30)), ("90d", Some(90)), ("1y", Some(365))] {
        let at = fmcp_server::handlers::virtual_keys::preset_expires_at(preset, now)
            .unwrap()
            .expect("preset sets a date");
        let parsed =
            time::OffsetDateTime::parse(&at, &time::format_description::well_known::Rfc3339)
                .unwrap();
        assert_eq!(
            (parsed - now).whole_days(),
            days.unwrap(),
            "preset {preset}"
        );
    }
    assert_eq!(
        fmcp_server::handlers::virtual_keys::preset_expires_at("never", now).unwrap(),
        None
    );
    let err = fmcp_server::handlers::virtual_keys::preset_expires_at("45d", now).unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert!(err.body.error.message.contains("expiry_preset"));
}

/// §20: a PUT with the stored preset keeps `expires_at` byte-identical, a
/// different preset recomputes it, and a change on an expired key returns
/// the contract `409 key_not_active` body with nothing changed.
#[tokio::test]
async fn put_same_preset_keeps_expiry_and_expired_key_is_409() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    insert_server(&state, "srv-p", "srvp", "P", true).await;
    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "Keep me",
            "expiry_preset": "90d",
            "grants": [{ "target_kind": "server", "target_id": "srv-p", "mode": "all" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let key_id = created["id"].as_str().unwrap().to_owned();
    let original_expiry = created["expires_at"].as_str().unwrap().to_owned();

    // Same preset + new name + new grants: expiry byte-identical.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({
            "name": "Keep me (laptop)",
            "expiry_preset": "90d",
            "grants": [{ "target_kind": "server", "target_id": "srv-p", "mode": "all" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["name"], "Keep me (laptop)");
    assert_eq!(body["expires_at"], original_expiry.as_str());
    assert_eq!(body["expiry_preset"], "90d");

    // Different preset on an Active key recomputes from now.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({ "expiry_preset": "1y" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["expiry_preset"], "1y");
    let new_expiry = body["expires_at"].as_str().unwrap().to_owned();
    let original_parsed = time::OffsetDateTime::parse(
        &original_expiry,
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let new_parsed =
        time::OffsetDateTime::parse(&new_expiry, &time::format_description::well_known::Rfc3339)
            .unwrap();
    assert!(
        (new_parsed - original_parsed).whole_days() > 200,
        "1y moves the date out: {original_expiry} -> {new_expiry}"
    );

    // Same body twice is idempotent.
    let payload = json!({ "name": "Idempotent", "expiry_preset": "never" });
    let (status, first) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(payload.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {first}");
    let (status, second) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(payload),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {second}");
    assert_eq!(first, second);

    // Expired key: a change is the contract 409 body, nothing changes.
    force_expire(&state, &key_id).await;
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({ "name": "Renamed" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert_eq!(
        body,
        json!({"error": {"code": "key_not_active",
            "message": "This key is expired or revoked; its expiry and grants cannot be edited."}})
    );
    let stored = virtual_repo(&state)
        .get_key(&key_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.name, "Idempotent");
}

/// §21: rotate returns 201 with a fresh token and `no-store`, revokes the
/// old key immediately (old token → 401 `invalid_api_key`), keeps name,
/// preset, absolute `expires_at` and grants, and a second rotate is 409.
#[tokio::test]
async fn rotate_replaces_old_token_and_second_rotate_is_409() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, probe) = test_state().await;
    let cookie = login(&admin).await;
    insert_server(&state, "srv-r", "srvr", "R", true).await;
    let first = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "Design ops",
            "expiry_preset": "30d",
            "grants": [
                { "target_kind": "server", "target_id": "srv-r", "tool_pattern": "echo", "mode": "include" }
            ]
        })),
    )
    .await;
    assert_eq!(first.0, StatusCode::CREATED, "body: {}", first.1);
    let old = first.1;
    let old_id = old["id"].as_str().unwrap().to_owned();
    let old_token = old["token"].as_str().unwrap().to_owned();

    // Healthy before rotate.
    let (status, _) = probe_req(&probe, &[("authorization", &format!("Bearer {old_token}"))]).await;
    assert_eq!(status, StatusCode::OK);

    let resp = admin
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/virtual-keys/{old_id}/rotate"))
                .header("host", "127.0.0.1")
                .header(COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store"
    );
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let replacement: Value = serde_json::from_slice(&bytes).unwrap();
    let new_token = replacement["token"].as_str().unwrap().to_owned();
    assert_ne!(new_token, old_token, "fresh token");
    assert_ne!(replacement["id"].as_str().unwrap(), old_id);
    assert_eq!(replacement["name"], "Design ops");
    assert_eq!(replacement["expiry_preset"], "30d");
    assert_eq!(replacement["expires_at"], old["expires_at"]);
    assert_eq!(replacement["rotation_count"], 1);
    assert_eq!(replacement["rotated_from_id"], old_id.as_str());
    assert_eq!(replacement["status"], "active");
    assert_eq!(replacement["created_by_email"], EMAIL);
    let account_id = primary_account_id(&state, "srv-r").await;
    assert_eq!(
        replacement["grants_summary"],
        json!({ "server_ids": ["srv-r"], "vmcp_ids": [], "account_ids": [account_id], "scoped_rows": 1 })
    );

    // Old token is rejected with the identical 401 body; new token works.
    let old_got = probe_req(&probe, &[("authorization", &format!("Bearer {old_token}"))]).await;
    assert_eq!(old_got, (StatusCode::UNAUTHORIZED, invalid_key_body()));
    let new_got = probe_req(&probe, &[("authorization", &format!("Bearer {new_token}"))]).await;
    assert_eq!(new_got.0, StatusCode::OK, "body: {}", new_got.1);
    assert_eq!(new_got.1["grants"], 1, "copied grant row");

    // Old row stays listed as revoked; the replacement is listed active.
    let (_, list) = req_json(&admin, &cookie, "GET", "/api/virtual-keys", None).await;
    let rows = list.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let old_row = rows.iter().find(|r| r["id"] == old_id.as_str()).unwrap();
    assert_eq!(old_row["status"], "revoked");
    assert!(old_row["revoked_at"].is_string());
    assert_eq!(old_row["rotated_from_id"], Value::Null);

    // Second rotate on the old key is 409 key_not_active.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "POST",
        &format!("/api/virtual-keys/{old_id}/rotate"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert_eq!(body["error"]["code"], "key_not_active");
    assert_eq!(
        body["error"]["message"],
        "This key is expired or revoked; its expiry and grants cannot be edited."
    );

    // Rotate on an expired key and on an unknown id.
    let (expired_id, _tok, _) = create_key(&admin, &cookie, "stale", "srv-r").await;
    force_expire(&state, &expired_id).await;
    let (status, body) = req_json(
        &admin,
        &cookie,
        "POST",
        &format!("/api/virtual-keys/{expired_id}/rotate"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert_eq!(body["error"]["code"], "key_not_active");
    let (status, _) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys/missing/rotate",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// §19: a granted target deleted after the grant stays visible in View
/// grants with null name/slug and enabled=false; a pattern-less `all`
/// grant reads tools.all true with empty include/exclude.
#[tokio::test]
async fn view_keeps_deleted_target_with_nulls() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    insert_server(&state, "srv-gone", "gonesvc", "Gone Svc", false).await;
    let account = state
        .accounts_repo()
        .primary_for_server("srv-gone")
        .await
        .unwrap()
        .unwrap();
    let vrepo = virtual_repo(&state);
    let vmcp = vrepo
        .create_vmcp(
            &fmcp_store::r#virtual::NewVmcp {
                slug: "gonesoon".into(),
                name: "Gone Soon".into(),
                description: None,
                enabled: true,
            },
            Some(&[fmcp_store::r#virtual::VmcpToolRule {
                server_id: "srv-gone".into(),
                account_id: None,
                tool_pattern: "*".into(),
                mode: fmcp_store::r#virtual::RuleMode::Include,
            }]),
        )
        .await
        .unwrap();
    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "viewy",
            "expiry_preset": "never",
            "grants": [{ "target_kind": "vmcp", "target_id": vmcp.id, "mode": "all" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let key_id = created["id"].as_str().unwrap().to_owned();

    let (status, view) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}/view"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert_eq!(view["servers"], json!([]));
    assert_eq!(
        view["vmcps"],
        json!([{ "id": vmcp.id, "name": "Gone Soon", "slug": "gonesoon", "enabled": true,
            "account_id": account.id, "account_name": account.name,
            "account_handle": account.handle,
            "tools": { "all": true, "include": [], "exclude": [] } }])
    );

    vrepo.delete_vmcp(&vmcp.id).await.unwrap();
    let (status, view) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}/view"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    let stale = &view["vmcps"][0];
    assert_eq!(stale["id"], vmcp.id);
    assert_eq!(stale["name"], Value::Null);
    assert_eq!(stale["slug"], Value::Null);
    assert_eq!(stale["enabled"], false);
    assert_eq!(stale["account_id"], json!(account.id));
}

/// §33: multi-account server grants require an explicit account, an
/// unknown/foreign account is rejected, account A's grant stays isolated
/// from account B, and view shows each account's name, handle and tools.
#[tokio::test]
async fn multi_account_grants_require_account_isolate_and_show_view() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    let (primary, personal) =
        insert_multi_account_server(&state, "srv-m", "multisvc", "Multi Svc").await;
    insert_server(&state, "srv-other", "othersvc", "Other Svc", false).await;
    let other_primary = primary_account_id(&state, "srv-other").await;

    for (account_id, expected_reason) in [
        (None, "required for a multi-account server"),
        (Some("nope".to_string()), "unknown account"),
        (Some(other_primary.clone()), "does not belong"),
    ] {
        let mut grant = json!({
            "target_kind": "server",
            "target_id": "srv-m",
            "mode": "all"
        });
        if let Some(account_id) = &account_id {
            grant["account_id"] = json!(account_id);
        }
        let (status, body) = req_json(
            &admin,
            &cookie,
            "POST",
            "/api/virtual-keys",
            Some(json!({
                "name": "bad account",
                "expiry_preset": "never",
                "grants": [grant]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
        assert_eq!(body["error"]["code"], "validation_error", "body: {body}");
        let message = body["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains("account_id"), "body: {body}");
        assert!(message.contains(expected_reason), "body: {body}");
    }

    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "accounts",
            "expiry_preset": "never",
            "grants": [
                { "target_kind": "server", "target_id": "srv-m", "account_id": primary, "tool_pattern": "list_*", "mode": "include" },
                { "target_kind": "server", "target_id": "srv-m", "account_id": personal, "tool_pattern": "secret_*", "mode": "exclude" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert_eq!(
        created["grants_summary"],
        json!({
            "server_ids": ["srv-m"],
            "vmcp_ids": [],
            "account_ids": [primary, personal],
            "scoped_rows": 2
        })
    );
    let key_id = created["id"].as_str().unwrap().to_owned();

    let primary_account = state.accounts_repo().get(&primary).await.unwrap().unwrap();
    let personal_account = state.accounts_repo().get(&personal).await.unwrap().unwrap();
    let (status, view) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}/view"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    let servers = view["servers"].as_array().expect("servers array");
    assert_eq!(
        servers.len(),
        2,
        "one card per granted account: {servers:?}"
    );
    assert_eq!(servers[0]["account_id"], json!(primary));
    assert_eq!(servers[0]["account_name"], json!(primary_account.name));
    assert_eq!(servers[0]["account_handle"], json!(primary_account.handle));
    assert_eq!(
        servers[0]["tools"],
        json!({ "all": false, "include": ["list_*"], "exclude": [] })
    );
    assert_eq!(servers[1]["account_id"], json!(personal));
    assert_eq!(servers[1]["account_name"], json!(personal_account.name));
    assert_eq!(servers[1]["account_handle"], json!(personal_account.handle));
    assert_eq!(
        servers[1]["tools"],
        json!({ "all": false, "include": [], "exclude": ["secret_*"] })
    );

    // Replace with only the primary account's grant: the personal account
    // disappears from summary, view and stored rows.
    let (status, updated) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({
            "grants": [
                { "target_kind": "server", "target_id": "srv-m", "account_id": primary, "mode": "all" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["grants_summary"]["account_ids"], json!([primary]));
    assert_eq!(updated["grants_summary"]["scoped_rows"], 0);
    let (status, detail) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    let grants = detail["grants"].as_array().expect("grants array");
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0]["account_id"], json!(primary));
    let (status, view) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}/view"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert_eq!(view["servers"].as_array().map(Vec::len), Some(1));
    assert_eq!(view["servers"][0]["account_id"], json!(primary));
    assert_eq!(view["servers"][0]["tools"]["all"], true);

    // Single-account server resolves the primary implicitly.
    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "single",
            "expiry_preset": "never",
            "grants": [{ "target_kind": "server", "target_id": "srv-other", "mode": "all" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert_eq!(
        created["grants_summary"]["account_ids"],
        json!([other_primary])
    );
}

/// §33: a VMCP grant targets one account and narrows both the account and
/// its tool rules; multi-account VMCP members require account_id, and
/// unknown/foreign accounts are rejected.
#[tokio::test]
async fn vmcp_grants_narrow_account_and_tool() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    let (primary, personal) =
        insert_multi_account_server(&state, "srv-vm", "vmsvc", "VM Svc").await;
    insert_server(&state, "srv-out", "outsvc", "Out Svc", false).await;
    let out_primary = primary_account_id(&state, "srv-out").await;
    let vrepo = virtual_repo(&state);
    let vmcp = vrepo
        .create_vmcp(
            &fmcp_store::r#virtual::NewVmcp {
                slug: "acctvmcp".into(),
                name: "Account VMCP".into(),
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
            &[
                fmcp_store::r#virtual::VmcpToolRule {
                    server_id: "srv-vm".into(),
                    account_id: Some(primary.clone()),
                    tool_pattern: "*".into(),
                    mode: fmcp_store::r#virtual::RuleMode::Include,
                },
                fmcp_store::r#virtual::VmcpToolRule {
                    server_id: "srv-vm".into(),
                    account_id: Some(personal.clone()),
                    tool_pattern: "*".into(),
                    mode: fmcp_store::r#virtual::RuleMode::Include,
                },
            ],
        )
        .await
        .unwrap();

    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "vmcp accounts",
            "expiry_preset": "never",
            "grants": [
                { "target_kind": "vmcp", "target_id": vmcp.id, "account_id": personal, "tool_pattern": "search_*", "mode": "include" },
                { "target_kind": "vmcp", "target_id": vmcp.id, "account_id": primary, "tool_pattern": "delete_*", "mode": "exclude" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert_eq!(
        created["grants_summary"],
        json!({
            "server_ids": [],
            "vmcp_ids": [vmcp.id],
            "account_ids": [personal, primary],
            "scoped_rows": 2
        })
    );
    let key_id = created["id"].as_str().unwrap().to_owned();

    let (status, detail) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    let grants = detail["grants"].as_array().expect("grants array");
    assert_eq!(grants.len(), 2);
    assert_eq!(grants[0]["account_id"], json!(personal));
    assert_eq!(grants[0]["tool_pattern"], json!("search_*"));
    assert_eq!(grants[1]["account_id"], json!(primary));
    assert_eq!(grants[1]["tool_pattern"], json!("delete_*"));

    let (status, view) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}/view"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    let vmcps = view["vmcps"].as_array().expect("vmcps array");
    assert_eq!(vmcps.len(), 2, "one card per VMCP account: {vmcps:?}");
    let personal_account = state.accounts_repo().get(&personal).await.unwrap().unwrap();
    let primary_account = state.accounts_repo().get(&primary).await.unwrap().unwrap();
    assert_eq!(vmcps[0]["id"], vmcp.id.as_str());
    assert_eq!(vmcps[0]["account_id"], json!(personal));
    assert_eq!(vmcps[0]["account_name"], json!(personal_account.name));
    assert_eq!(vmcps[0]["account_handle"], json!(personal_account.handle));
    assert_eq!(
        vmcps[0]["tools"],
        json!({ "all": false, "include": ["search_*"], "exclude": [] })
    );
    assert_eq!(vmcps[1]["account_id"], json!(primary));
    assert_eq!(vmcps[1]["account_name"], json!(primary_account.name));
    assert_eq!(
        vmcps[1]["tools"],
        json!({ "all": false, "include": [], "exclude": ["delete_*"] })
    );

    for (grant, expected_reason) in [
        (
            json!({ "target_kind": "vmcp", "target_id": vmcp.id, "mode": "all" }),
            "required for a multi-account server",
        ),
        (
            json!({ "target_kind": "vmcp", "target_id": vmcp.id, "server_id": "srv-vm", "mode": "all" }),
            "required for a multi-account server",
        ),
        (
            json!({ "target_kind": "vmcp", "target_id": vmcp.id, "account_id": out_primary, "mode": "all" }),
            "does not belong to a server in this virtual mcp",
        ),
        (
            json!({ "target_kind": "vmcp", "target_id": vmcp.id, "account_id": "nope", "mode": "all" }),
            "unknown account",
        ),
    ] {
        let (status, body) = req_json(
            &admin,
            &cookie,
            "PUT",
            &format!("/api/virtual-keys/{key_id}"),
            Some(json!({ "grants": [grant] })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
        assert_eq!(body["error"]["code"], "validation_error", "body: {body}");
        let message = body["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains("account_id"), "body: {body}");
        assert!(message.contains(expected_reason), "body: {body}");
    }
}

/// §33: rotate copies account-scoped grants atomically; a legacy single
/// account grant reads back as its server's primary account with the
/// account name and handle in View grants.
#[tokio::test]
async fn rotate_copies_account_grants_and_legacy_reads_primary() {
    let _serial = query_log::serial().await;
    let (_dir, state, admin, probe) = test_state().await;
    let cookie = login(&admin).await;
    let (primary, personal) =
        insert_multi_account_server(&state, "srv-rot", "rotsvc", "Rot Svc").await;
    insert_server(&state, "srv-leg", "legsvc", "Leg Svc", true).await;
    let legacy_primary = primary_account_id(&state, "srv-leg").await;

    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "rotate accounts",
            "expiry_preset": "never",
            "grants": [
                { "target_kind": "server", "target_id": "srv-rot", "account_id": primary, "tool_pattern": "list_*", "mode": "include" },
                { "target_kind": "server", "target_id": "srv-rot", "account_id": personal, "tool_pattern": "secret_*", "mode": "exclude" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let old_id = created["id"].as_str().unwrap().to_owned();
    let old_token = created["token"].as_str().unwrap().to_owned();

    let (status, replacement) = req_json(
        &admin,
        &cookie,
        "POST",
        &format!("/api/virtual-keys/{old_id}/rotate"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {replacement}");
    assert_eq!(
        replacement["grants_summary"],
        json!({
            "server_ids": ["srv-rot"],
            "vmcp_ids": [],
            "account_ids": [primary, personal],
            "scoped_rows": 2
        })
    );
    let new_id = replacement["id"].as_str().unwrap().to_owned();
    let new_token = replacement["token"].as_str().unwrap().to_owned();
    assert_ne!(old_token, new_token);
    let (status, detail) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{new_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    let grants = detail["grants"].as_array().expect("grants array");
    assert_eq!(grants.len(), 2);
    assert_eq!(grants[0]["account_id"], json!(primary));
    assert_eq!(grants[0]["tool_pattern"], json!("list_*"));
    assert_eq!(grants[1]["account_id"], json!(personal));
    assert_eq!(grants[1]["tool_pattern"], json!("secret_*"));
    let old_got = probe_req(&probe, &[("authorization", &format!("Bearer {old_token}"))]).await;
    assert_eq!(old_got, (StatusCode::UNAUTHORIZED, invalid_key_body()));
    let new_got = probe_req(&probe, &[("authorization", &format!("Bearer {new_token}"))]).await;
    assert_eq!(new_got.0, StatusCode::OK, "body: {}", new_got.1);
    assert_eq!(new_got.1["grants"], 2, "copied account grant rows");

    // Legacy single-account input resolves the primary implicitly and reads
    // back with that account's identity.
    let (status, legacy) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "legacy single",
            "expiry_preset": "never",
            "grants": [{ "target_kind": "server", "target_id": "srv-leg", "mode": "all" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {legacy}");
    assert_eq!(
        legacy["grants_summary"]["account_ids"],
        json!([legacy_primary])
    );
    let legacy_id = legacy["id"].as_str().unwrap().to_owned();
    let (status, detail) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{legacy_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    assert_eq!(detail["grants"][0]["account_id"], json!(legacy_primary));
    let (status, view) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{legacy_id}/view"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    let legacy_account = state
        .accounts_repo()
        .get(&legacy_primary)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(view["servers"][0]["account_id"], json!(legacy_primary));
    assert_eq!(
        view["servers"][0]["account_name"],
        json!(legacy_account.name)
    );
    assert_eq!(
        view["servers"][0]["account_handle"],
        json!(legacy_account.handle)
    );
    assert_eq!(view["servers"][0]["tools"]["all"], true);
}

/// (N5) GET /api/virtual-keys/{id}/view resolves every grant target from
/// one server list and one VMCP list, so its statement count does not grow
/// with the number of distinct targets.
#[tokio::test]
async fn key_view_costs_constant_statements_per_target_count() {
    let _serial = query_log::exclusive().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    for i in 0..5 {
        insert_server(
            &state,
            &format!("srv-n5-{i}"),
            &format!("srv-n5-{i}"),
            &format!("Srv {i}"),
            true,
        )
        .await;
    }
    let vrepo = virtual_repo(&state);
    let mut vmcp_ids = Vec::new();
    for i in 0..10 {
        let vmcp = vrepo
            .create_vmcp(
                &fmcp_store::r#virtual::NewVmcp {
                    slug: format!("vmcp-n5-{i}"),
                    name: format!("Vmcp {i}"),
                    description: None,
                    enabled: true,
                },
                Some(&[fmcp_store::r#virtual::VmcpToolRule {
                    server_id: "srv-n5-0".into(),
                    account_id: None,
                    tool_pattern: "*".into(),
                    mode: fmcp_store::r#virtual::RuleMode::Include,
                }]),
            )
            .await
            .unwrap();
        vmcp_ids.push(vmcp.id);
    }

    let (key_id, _token, _created) = create_key(&admin, &cookie, "n5", "srv-n5-0").await;
    let measure = || async {
        query_log::log().settled_count("").await;
        query_log::log().clear();
        let (status, body) = req_json(
            &admin,
            &cookie,
            "GET",
            &format!("/api/virtual-keys/{key_id}/view"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body: {body}");
        let queries = query_log::log().settled_count("SELECT").await;
        (body, queries)
    };
    let (one, one_queries) = measure().await;
    assert_eq!(one["servers"].as_array().map(Vec::len), Some(1));

    let mut grants: Vec<Value> = (0..5)
        .map(|i| {
            json!({
                "target_kind": "server",
                "target_id": format!("srv-n5-{i}"),
                "mode": "all"
            })
        })
        .collect();
    for id in &vmcp_ids {
        grants.push(json!({
            "target_kind": "vmcp",
            "target_id": id,
            "mode": "all"
        }));
    }
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({ "grants": grants })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let (many, many_queries) = measure().await;
    assert_eq!(many["servers"].as_array().map(Vec::len), Some(5));
    assert_eq!(many["vmcps"].as_array().map(Vec::len), Some(10));
    assert_eq!(
        many_queries,
        one_queries,
        "15 distinct targets must cost the same as 1: {:?}",
        query_log::log().sql()
    );
    assert!(
        one_queries <= 7,
        "GET /api/virtual-keys/{{id}}/view ran {one_queries} statements: {:?}",
        query_log::log().sql()
    );
}

/// (N13) A 50-grant save costs TWO grant statements — one DELETE plus one
/// multi-row INSERT — not one INSERT per grant. Every grant save is an admin
/// form submit carrying the whole set, so the per-row write made a large key
/// slow to save on a WAL-checkpointing SQLite.
#[tokio::test]
async fn grant_save_costs_one_insert_however_many_grants() {
    let _serial = query_log::exclusive().await;
    let (_dir, state, admin, _probe) = test_state().await;
    let cookie = login(&admin).await;
    let mut grants = Vec::new();
    for i in 0..50 {
        let id = format!("srv-n13-{i}");
        insert_server(&state, &id, &id, &format!("Srv {i}"), true).await;
        grants.push(json!({ "target_kind": "server", "target_id": id, "mode": "all" }));
    }
    let (key_id, _token, _created) = create_key(&admin, &cookie, "n13", "srv-n13-0").await;

    query_log::log().settled_count("").await;
    query_log::log().clear();
    // Statements logged before this save (by other tests sharing the
    // process-wide log) are not part of the measurement.
    let window_start = query_log::log().entries().len();
    let (status, body) = req_json(
        &admin,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}"),
        Some(json!({ "grants": grants })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    query_log::log().settled_count("").await;
    let writes: Vec<String> = query_log::log().entries()[window_start..]
        .iter()
        .map(|(sql, _)| sql.clone())
        .filter(|q| {
            q.contains("INSERT INTO virtual_key_grants")
                || q.contains("DELETE FROM virtual_key_grants")
        })
        .collect();
    assert_eq!(
        writes.len(),
        2,
        "50 grants must be one DELETE + one multi-row INSERT: {writes:?}"
    );
    assert!(
        writes[0].contains("DELETE FROM virtual_key_grants"),
        "delete first: {writes:?}"
    );
    assert_eq!(
        writes[1].matches("(?, ?, ?, ?, ?, ?, ?)").count(),
        50,
        "the single INSERT carries all 50 grant tuples: {}",
        writes[1]
    );

    // The same set reads back whole, in submitted order.
    let (status, body) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-keys/{key_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let stored = body["grants"].as_array().expect("grants array");
    assert_eq!(stored.len(), 50, "every grant persisted");
    assert_eq!(stored[0]["target"], json!({ "Server": "srv-n13-0" }));
    assert_eq!(stored[49]["target"], json!({ "Server": "srv-n13-49" }));
}

/// A grant on a server whose accounts are gone (hand-edited or legacy data —
/// unreachable through the API today) must be a field-level validation error
/// on `account_id`, not a raw store failure from the grant INSERT.
#[tokio::test]
async fn grant_on_a_zero_account_server_is_a_field_error_not_a_db_error() {
    let (dir, state, admin, _probe) = test_state().await;
    let _ = &dir;
    let cookie = login(&admin).await;
    insert_server(&state, "srv-empty", "emptysvc", "Empty", true).await;
    sqlx::query("DELETE FROM mcp_server_accounts WHERE server_id = 'srv-empty'")
        .execute(state.store.pool())
        .await
        .unwrap();

    let (status, body) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({
            "name": "k",
            "expiry_preset": "never",
            "grants": [{ "target_kind": "server", "target_id": "srv-empty", "mode": "all" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "validation_error");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("account_id") && m.contains("no accounts")),
        "field error names account_id and the cause: {body}"
    );
}
