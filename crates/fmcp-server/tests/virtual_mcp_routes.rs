//! Integration tests for the Virtual MCP admin surface (contracts §12–14):
//! list/get with counts and base_url, atomic create/update with rules and
//! enable state, slug conflicts, and the read-only per-server View.
//!
//! Drives the real router through `tower::ServiceExt::oneshot` against a real
//! SQLite store and real in-process echo-N upstreams (so tool counts come from
//! the same `visible_tools` matcher the gateway uses).

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header::COOKIE};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::auth::{InMemoryBackend, PendingAuthRegistry};
use fmcp_mcp::fixture::{spawn_echo_n_http, test_support};
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::Store;
use tokio_util::sync::CancellationToken;

#[path = "support/query_log.rs"]
mod query_log;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";
const PUBLIC_BASE: &str = "http://127.0.0.1:19090";

struct Fx {
    _dir: tempfile::TempDir,
    admin: axum::Router,
    cookie: String,
    state: fmcp_server::AppState,
    _ct: CancellationToken,
}

impl Fx {
    async fn req(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        req_json(&self.admin, &self.cookie, method, uri, body).await
    }
}

async fn test_state(
    public_base: Option<&str>,
) -> (tempfile::TempDir, axum::Router, fmcp_server::AppState) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = match public_base {
        Some(base) => Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", base)]).unwrap(),
        None => Config::from_parts(None, &[]).unwrap(),
    };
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
    let router = router(state.clone());
    (dir, router, state)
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
    let request = match body {
        Some(v) => Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1")
            .header(COOKIE, cookie)
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1")
            .header(COOKIE, cookie)
            .body(Body::empty())
            .unwrap(),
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

/// Create an MCP server pointing at an in-process echo-N upstream with the
/// given tool names and wait until its snapshot is cached.
async fn add_echo_server(fx: &Fx, ct: &CancellationToken, slug: &str, names: &[&str]) -> String {
    let url = spawn_echo_n_http(
        ct.clone(),
        names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>(),
    )
    .await;
    let (status, created) = fx
        .req(
            "POST",
            "/api/mcp-servers",
            Some(json!({
                "slug": slug,
                "name": slug,
                "transport": "streamable_http",
                "url": url,
                "enabled": true,
                "auth_mode": "none",
                "auth": {}
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    for _ in 0..100 {
        let (status, body) = fx
            .req("GET", &format!("/api/mcp-servers/{id}/tools"), None)
            .await;
        if status == StatusCode::OK
            && body["tools"]
                .as_array()
                .is_some_and(|t| t.len() == names.len())
        {
            return id;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("tool snapshot never appeared for server {slug}");
}

/// Register a disabled server (no snapshot, no connection attempts).
async fn add_offline_server(fx: &Fx, slug: &str) -> String {
    let (status, created) = fx
        .req(
            "POST",
            "/api/mcp-servers",
            Some(json!({
                "slug": slug,
                "name": slug,
                "transport": "streamable_http",
                "url": "http://127.0.0.1:1/unused",
                "enabled": false,
                "auth_mode": "none",
                "auth": {}
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    created["id"].as_str().unwrap().to_owned()
}

struct MultiAccountServer {
    id: String,
    primary_id: String,
    primary_handle: String,
    secondary_id: String,
    secondary_handle: String,
}

/// Create an api_key server with an echo-N upstream, add a second account,
/// reconcile the manager and wait until both accounts have tool snapshots.
async fn add_multi_account_server(fx: &Fx, slug: &str, names: &[&str]) -> MultiAccountServer {
    let url = spawn_echo_n_http(
        fx._ct.clone(),
        names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>(),
    )
    .await;
    let (status, created) = fx
        .req(
            "POST",
            "/api/mcp-servers",
            Some(json!({
                "slug": slug,
                "name": slug,
                "transport": "streamable_http",
                "url": url,
                "enabled": true,
                "auth_mode": "api_key",
                "auth": {
                    "api_key": { "location": "header", "name": "X-Api-Key", "value": "key-one" }
                }
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    for _ in 0..100 {
        let (status, body) = fx
            .req("GET", &format!("/api/mcp-servers/{id}/tools"), None)
            .await;
        if status == StatusCode::OK
            && body["tools"]
                .as_array()
                .is_some_and(|t| t.len() == names.len())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (status, accounts) = fx
        .req("GET", &format!("/api/mcp-servers/{id}/accounts"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "body: {accounts}");
    let primary = accounts
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["is_primary"] == json!(true))
        .expect("primary account")
        .clone();
    let (status, secondary) = fx
        .req(
            "POST",
            &format!("/api/mcp-servers/{id}/accounts"),
            Some(json!({
                "name": "Personal",
                "auth": {
                    "api_key": { "location": "header", "name": "X-Api-Key", "value": "key-two" }
                }
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {secondary}");
    fx.state
        .upstreams
        .apply_change(&id, fmcp_mcp::manager::Change::Updated)
        .await
        .expect("manager reconciles accounts");
    for account_id in [
        primary["id"].as_str().unwrap(),
        secondary["id"].as_str().unwrap(),
    ] {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            if fx
                .state
                .upstreams
                .tools_for_account(account_id)
                .is_some_and(|s| !s.tools.is_empty())
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "account {account_id} tools never cached"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    MultiAccountServer {
        id,
        primary_id: primary["id"].as_str().unwrap().to_owned(),
        primary_handle: primary["handle"].as_str().unwrap().to_owned(),
        secondary_id: secondary["id"].as_str().unwrap().to_owned(),
        secondary_handle: secondary["handle"].as_str().unwrap().to_owned(),
    }
}

async fn fixture() -> Fx {
    let (dir, admin, state) = test_state(Some(PUBLIC_BASE)).await;
    let cookie = login(&admin).await;
    Fx {
        _dir: dir,
        admin,
        cookie,
        state,
        _ct: CancellationToken::new(),
    }
}

#[tokio::test]
async fn create_with_rules_returns_counts_base_url_and_keeps_fields() {
    let _serial = query_log::serial().await;
    let fx = fixture().await;
    let a = add_echo_server(&fx, &fx._ct, "alpha", &["alpha", "beta", "gamma"]).await;
    let b = add_echo_server(&fx, &fx._ct, "beta-srv", &["delta", "epsilon", "zeta"]).await;

    let (status, vmcp) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({
                "slug": "design",
                "name": "Design and docs",
                "description": "Docs and design tools",
                "enabled": true,
                "tools": [
                    { "server_id": a, "tool_pattern": "*", "mode": "include" },
                    { "server_id": b, "tool_pattern": "d*", "mode": "include" }
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    let id = vmcp["id"].as_str().unwrap().to_owned();
    assert_eq!(vmcp["enabled"], json!(true));
    assert_eq!(vmcp["base_url"], json!(format!("{PUBLIC_BASE}/mcp/design")));
    assert_eq!(vmcp["server_count"], json!(2));
    assert_eq!(vmcp["tools_exposed"], json!(4), "3 + 1: {vmcp}");
    assert_eq!(vmcp["tools_total"], json!(6), "3 + 3: {vmcp}");
    assert_eq!(vmcp["tools"].as_array().unwrap().len(), 2);
    assert_eq!(vmcp["tools"][0]["server_id"], json!(a));
    assert_eq!(vmcp["tools"][1]["server_id"], json!(b));

    // The list and the single get agree with the create response.
    let (status, list) = fx.req("GET", "/api/virtual-mcp", None).await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    let rows = list.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["tools_exposed"], json!(4));
    assert_eq!(rows[0]["tools_total"], json!(6));
    let (status, one) = fx.req("GET", &format!("/api/virtual-mcp/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "body: {one}");
    assert_eq!(one["id"], json!(id));
    assert_eq!(one["server_count"], json!(2));
    assert_eq!(one["tools_exposed"], json!(4));
    assert_eq!(one["tools_total"], json!(6));
}

#[tokio::test]
async fn partial_toggle_disables_without_touching_other_fields_or_rules() {
    let _serial = query_log::serial().await;
    let fx = fixture().await;
    let a = add_echo_server(&fx, &fx._ct, "alpha", &["alpha", "beta", "gamma"]).await;
    let (status, vmcp) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({
                "slug": "design",
                "name": "Design and docs",
                "description": "Docs and design tools",
                "tools": [{ "server_id": a, "tool_pattern": "a*", "mode": "include" }]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    let id = vmcp["id"].as_str().unwrap().to_owned();
    assert_eq!(vmcp["tools_exposed"], json!(1));
    assert_eq!(vmcp["tools_total"], json!(3));
    let before = vmcp["tools"].clone();

    // Exactly `{"enabled": false}` — every other field and the rule set stay.
    let (status, disabled) = fx
        .req(
            "PUT",
            &format!("/api/virtual-mcp/{id}"),
            Some(json!({ "enabled": false })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {disabled}");
    assert_eq!(disabled["enabled"], json!(false));
    assert_eq!(disabled["slug"], json!("design"));
    assert_eq!(disabled["name"], json!("Design and docs"));
    assert_eq!(disabled["description"], json!("Docs and design tools"));
    assert_eq!(
        disabled["base_url"],
        json!(format!("{PUBLIC_BASE}/mcp/design"))
    );
    assert_eq!(disabled["tools_exposed"], json!(0));
    assert_eq!(disabled["tools_total"], json!(0));
    assert_eq!(disabled["server_count"], json!(1));
    assert_eq!(
        disabled["tools"], before,
        "rules are preserved while disabled"
    );

    // Re-enabling restores the counts without re-sending the rules.
    let (status, enabled) = fx
        .req(
            "PUT",
            &format!("/api/virtual-mcp/{id}"),
            Some(json!({ "enabled": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {enabled}");
    assert_eq!(enabled["enabled"], json!(true));
    assert_eq!(enabled["tools_exposed"], json!(1));
    assert_eq!(enabled["tools_total"], json!(3));
    assert_eq!(enabled["tools"], before);
}

#[tokio::test]
async fn rules_absent_keep_clear_replaces_and_failed_write_rolls_back() {
    let _serial = query_log::serial().await;
    let fx = fixture().await;
    let a = add_echo_server(&fx, &fx._ct, "alpha", &["alpha", "beta"]).await;
    let (status, vmcp) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({
                "slug": "design",
                "name": "Design",
                "tools": [{ "server_id": a, "tool_pattern": "*", "mode": "include" }]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    let id = vmcp["id"].as_str().unwrap().to_owned();

    // Rename without `tools`: existing rules stay.
    let (status, renamed) = fx
        .req(
            "PUT",
            &format!("/api/virtual-mcp/{id}"),
            Some(json!({ "name": "Renamed" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {renamed}");
    assert_eq!(renamed["tools"].as_array().unwrap().len(), 1);

    // `[]` removes every rule.
    let (status, cleared) = fx
        .req(
            "PUT",
            &format!("/api/virtual-mcp/{id}"),
            Some(json!({ "tools": [] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {cleared}");
    assert_eq!(cleared["tools"].as_array().unwrap().len(), 0);
    assert_eq!(cleared["server_count"], json!(0));
    assert_eq!(cleared["tools_exposed"], json!(0));

    // A bad rule (unknown server) rejects the whole update: the row's
    // name and rules are unchanged.
    let (status, body) = fx
        .req(
            "PUT",
            &format!("/api/virtual-mcp/{id}"),
            Some(json!({
                "name": "Should not stick",
                "tools": [{ "server_id": "missing", "tool_pattern": "*", "mode": "include" }]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], json!("validation_error"));
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("server_id")
    );
    let (_, stored) = fx.req("GET", &format!("/api/virtual-mcp/{id}"), None).await;
    assert_eq!(stored["name"], json!("Renamed"));
    assert_eq!(stored["tools"].as_array().unwrap().len(), 0);

    // Replacing rules works and reports the new counts immediately.
    let (status, replaced) = fx
        .req(
            "PUT",
            &format!("/api/virtual-mcp/{id}"),
            Some(json!({
                "tools": [{ "server_id": a, "tool_pattern": "b*", "mode": "include" }]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {replaced}");
    assert_eq!(replaced["tools"].as_array().unwrap().len(), 1);
    assert_eq!(replaced["tools_exposed"], json!(1));
    assert_eq!(replaced["tools_total"], json!(2));
}

#[tokio::test]
async fn slug_conflicts_return_slug_taken_and_reserved_slug_is_validation() {
    let _serial = query_log::serial().await;
    let fx = fixture().await;
    let server = add_offline_server(&fx, "canva").await;
    let expected = json!({
        "error": {
            "code": "slug_taken",
            "message": "`canva` is already used by another server."
        }
    });

    // Reusing a server slug on create.
    let (status, body) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({ "slug": "canva", "name": "Canva VM" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert_eq!(body, expected);

    // Creating a VMCP then reusing its slug from another VMCP and from
    // a server both conflict with the same contract body, and nothing
    // partially persists.
    let (status, first) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({ "slug": "design", "name": "Design" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {first}");
    let first_id = first["id"].as_str().unwrap().to_owned();
    let (status, body) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({ "slug": "design", "name": "Other" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert_eq!(body["error"]["code"], json!("slug_taken"));
    assert_eq!(
        body["error"]["message"],
        json!("`design` is already used by another server.")
    );
    let (status, body) = fx
        .req(
            "PUT",
            &format!("/api/virtual-mcp/{first_id}"),
            Some(json!({ "slug": "canva" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert_eq!(body, expected);
    let (_, stored) = fx
        .req("GET", &format!("/api/virtual-mcp/{first_id}"), None)
        .await;
    assert_eq!(
        stored["slug"],
        json!("design"),
        "failed rename keeps the slug"
    );

    // Reserved segments are a validation error naming slug.
    let (status, body) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({ "slug": "sse", "name": "Reserved" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], json!("validation_error"));
    assert!(body["error"]["message"].as_str().unwrap().contains("slug"));

    // The server row still owns its slug.
    let _ = server;

    // A disabled VMCP keeps its slug: creating a server on it conflicts.
    let (status, _) = fx
        .req(
            "PUT",
            &format!("/api/virtual-mcp/{first_id}"),
            Some(json!({ "enabled": false })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = fx
        .req(
            "POST",
            "/api/mcp-servers",
            Some(json!({
                "slug": "design",
                "name": "Design server",
                "transport": "streamable_http",
                "url": "http://127.0.0.1:1/unused",
                "enabled": false,
                "auth_mode": "none",
                "auth": {}
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
}

#[tokio::test]
async fn validation_reports_field_names_and_unknown_id_is_404() {
    let _serial = query_log::serial().await;
    let fx = fixture().await;

    let long = "x".repeat(201);
    let cases = [
        (
            json!({ "slug": "design", "name": "D", "description": long }),
            "description",
        ),
        (
            json!({ "slug": "design", "name": "D", "enabled": "yes" }),
            "enabled",
        ),
        (
            json!({ "slug": "design", "name": "D", "tools": "nope" }),
            "tools",
        ),
        (
            json!({ "slug": "design", "name": "D", "tools": [{ "server_id": 1, "tool_pattern": "*", "mode": "include" }] }),
            "server_id",
        ),
        (
            json!({ "slug": "design", "name": "D", "tools": [{ "server_id": "missing", "tool_pattern": "*", "mode": "include" }] }),
            "server_id",
        ),
        (
            json!({ "slug": "design", "name": "D", "tools": [{ "server_id": "missing", "tool_pattern": "[", "mode": "include" }] }),
            "tool_pattern",
        ),
        (
            json!({ "slug": "design", "name": "D", "tools": [{ "server_id": "missing", "tool_pattern": "*", "mode": "bogus" }] }),
            "mode",
        ),
        (json!({ "name": "D" }), "slug"),
        (json!({ "slug": "design" }), "name"),
    ];
    for (body, field) in cases {
        let (status, resp) = fx.req("POST", "/api/virtual-mcp", Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");
        assert_eq!(resp["error"]["code"], json!("validation_error"), "{resp}");
        assert!(
            resp["error"]["message"].as_str().unwrap().contains(field),
            "expected field {field} in {resp}"
        );
    }

    // 200-char description is accepted.
    let exact = "y".repeat(200);
    let (status, body) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({ "slug": "exact", "name": "Exact", "description": exact })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");

    for (method, uri, body) in [
        ("GET", "/api/virtual-mcp/nope", None),
        ("GET", "/api/virtual-mcp/nope/view", None),
        (
            "PUT",
            "/api/virtual-mcp/nope",
            Some(json!({ "enabled": false })),
        ),
    ] {
        let (status, resp) = fx.req(method, uri, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}: {resp}");
        assert_eq!(resp["error"]["code"], json!("not_found"), "{resp}");
    }
}

#[tokio::test]
async fn base_url_is_null_without_public_base_url() {
    let _serial = query_log::serial().await;
    let (dir, admin, _state) = test_state(None).await;
    let cookie = login(&admin).await;
    let (status, created) = req_json(
        &admin,
        &cookie,
        "POST",
        "/api/virtual-mcp",
        Some(json!({ "slug": "design", "name": "Design" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    assert_eq!(created["base_url"], Value::Null);
    let (status, one) = req_json(
        &admin,
        &cookie,
        "GET",
        &format!("/api/virtual-mcp/{}", created["id"].as_str().unwrap()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {one}");
    assert_eq!(one["base_url"], Value::Null);
    drop(dir);
    drop(admin);
}

#[tokio::test]
async fn view_breakdown_matches_list_counts_and_order() {
    let _serial = query_log::serial().await;
    let fx = fixture().await;
    let a = add_echo_server(&fx, &fx._ct, "alpha", &["alpha", "beta", "gamma"]).await;
    let b = add_echo_server(&fx, &fx._ct, "delta", &["delta", "epsilon", "zeta"]).await;

    // Rules list B before A; attach order (rule order) must be preserved.
    let (status, vmcp) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({
                "slug": "design",
                "name": "Design and docs",
                "tools": [
                    { "server_id": b, "tool_pattern": "d*", "mode": "include" },
                    { "server_id": a, "tool_pattern": "b*", "mode": "exclude" }
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    let id = vmcp["id"].as_str().unwrap().to_owned();

    let (status, view) = fx
        .req("GET", &format!("/api/virtual-mcp/{id}/view"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert_eq!(view["vmcp"]["id"], json!(id));
    assert_eq!(view["vmcp"]["tools_exposed"], vmcp["tools_exposed"]);
    assert_eq!(view["vmcp"]["tools_total"], vmcp["tools_total"]);
    let servers = view["servers"].as_array().unwrap();
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0]["server_id"], json!(b), "B attached first");
    assert_eq!(servers[1]["server_id"], json!(a), "A attached second");

    // B: include d* -> [delta] included, [epsilon, zeta] excluded.
    assert_eq!(servers[0]["server_slug"], json!("delta"));
    assert_eq!(servers[0]["server_name"], json!("delta"));
    assert_eq!(servers[0]["status"], json!("ready"));
    assert_eq!(servers[0]["tools_total"], json!(3));
    assert_eq!(servers[0]["included"], json!(["delta"]));
    assert_eq!(servers[0]["excluded"], json!(["epsilon", "zeta"]));

    // A: exclude b* with no include -> [alpha, gamma] included, [beta] excluded.
    assert_eq!(servers[1]["server_slug"], json!("alpha"));
    assert_eq!(servers[1]["status"], json!("ready"));
    assert_eq!(servers[1]["tools_total"], json!(3));
    assert_eq!(servers[1]["included"], json!(["alpha", "gamma"]));
    assert_eq!(servers[1]["excluded"], json!(["beta"]));

    // Sum of included == list tools_exposed; sum of tools_total == list tools_total.
    let cards_exposed: usize = servers
        .iter()
        .map(|s| s["included"].as_array().unwrap().len())
        .sum();
    let cards_total: usize = servers
        .iter()
        .map(|s| s["tools_total"].as_u64().unwrap() as usize)
        .sum();
    assert_eq!(cards_exposed, 3);
    assert_eq!(
        cards_exposed,
        vmcp["tools_exposed"].as_u64().unwrap() as usize
    );
    assert_eq!(cards_total, 6);
    assert_eq!(cards_total, vmcp["tools_total"].as_u64().unwrap() as usize);
}

#[tokio::test]
async fn view_reports_unavailable_without_snapshot_and_never_writes() {
    let _serial = query_log::serial().await;
    let fx = fixture().await;
    let ready = add_echo_server(&fx, &fx._ct, "alpha", &["alpha", "beta"]).await;
    let offline = add_offline_server(&fx, "offline").await;

    let (status, vmcp) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({
                "slug": "design",
                "name": "Design",
                "tools": [
                    { "server_id": ready, "tool_pattern": "*", "mode": "include" },
                    { "server_id": offline, "tool_pattern": "*", "mode": "include" }
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    let id = vmcp["id"].as_str().unwrap().to_owned();

    let (status, view) = fx
        .req("GET", &format!("/api/virtual-mcp/{id}/view"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "unavailable is a 200: {view}");
    let servers = view["servers"].as_array().unwrap();
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0]["status"], json!("ready"));
    assert_eq!(servers[0]["tools_total"], json!(2));
    assert_eq!(servers[1]["server_id"], json!(offline));
    assert_eq!(servers[1]["status"], json!("unavailable"));
    assert_eq!(servers[1]["tools_total"], json!(0));
    assert_eq!(servers[1]["included"], json!([]));
    assert_eq!(servers[1]["excluded"], json!([]));
    assert_eq!(view["vmcp"]["server_count"], json!(2));
    assert_eq!(view["vmcp"]["tools_exposed"], json!(2));
    assert_eq!(view["vmcp"]["tools_total"], json!(2));

    // GET /view never writes: rules and updated_at are unchanged.
    let (_, before) = fx.req("GET", &format!("/api/virtual-mcp/{id}"), None).await;
    let (status, _) = fx
        .req("GET", &format!("/api/virtual-mcp/{id}/view"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, after) = fx.req("GET", &format!("/api/virtual-mcp/{id}"), None).await;
    assert_eq!(before["updated_at"], after["updated_at"]);
    assert_eq!(before["tools"], after["tools"]);
}

/// (N3) A polled VMCP read costs a constant number of statements: rules come
/// from one indexed read and member servers from one `list()`, never one query
/// per VMCP or per member server. Offline members still resolve their names,
/// so the statement cost is the only thing that varies.
#[tokio::test]
async fn list_breakdown_costs_constant_statements_per_vmcp_count() {
    let _serial = query_log::exclusive().await;
    let fx = fixture().await;
    let mut rules = Vec::new();
    for slug in ["m-one", "m-two", "m-three", "m-four", "m-five"] {
        let id = add_offline_server(&fx, slug).await;
        rules.push(json!({ "server_id": id, "tool_pattern": "*", "mode": "include" }));
    }

    let (status, body) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({ "slug": "vmcp-0", "name": "0", "tools": rules })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");

    query_log::log().settled_count("").await;
    query_log::log().clear();
    let (status, body) = fx.req("GET", "/api/virtual-mcp", None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let one_vmcp = query_log::log().settled_count("SELECT").await;

    for i in 1..20 {
        let (status, body) = fx
            .req(
                "POST",
                "/api/virtual-mcp",
                Some(json!({
                    "slug": format!("vmcp-{i}"),
                    "name": format!("{i}"),
                    "tools": rules
                })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "body: {body}");
    }

    query_log::log().settled_count("").await;
    query_log::log().clear();
    let (status, body) = fx.req("GET", "/api/virtual-mcp", None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body.as_array().map(Vec::len), Some(20));
    let twenty_vmcps = query_log::log().settled_count("SELECT").await;

    assert_eq!(
        twenty_vmcps,
        one_vmcp,
        "20 VMCPs x 5 members must cost the same as 1 x 5: {:?}",
        query_log::log().sql()
    );
    assert!(
        one_vmcp <= 6,
        "GET /api/virtual-mcp ran {one_vmcp} statements: {:?}",
        query_log::log().sql()
    );
}

/// (N13) A 50-rule VMCP update costs TWO rule statements — one DELETE plus
/// one multi-row INSERT into `virtual_mcp_tools` — and the rules read back in
/// submitted (attach) order.
#[tokio::test]
async fn rule_save_costs_one_insert_however_many_rules() {
    let _serial = query_log::exclusive().await;
    let fx = fixture().await;
    let mut rules = Vec::new();
    for i in 0..50 {
        let id = add_offline_server(&fx, &format!("m-n13-{i}")).await;
        rules.push(json!({ "server_id": id, "tool_pattern": "*", "mode": "include" }));
    }
    let (status, body) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({ "slug": "vmcp-n13", "name": "n13", "tools": rules })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    let vmcp_id = body["id"].as_str().expect("id").to_owned();

    query_log::log().settled_count("").await;
    query_log::log().clear();
    // Statements logged before this save (by other tests sharing the
    // process-wide log) are not part of the measurement.
    let window_start = query_log::log().entries().len();
    let (status, body) = fx
        .req(
            "PUT",
            &format!("/api/virtual-mcp/{vmcp_id}"),
            Some(json!({ "tools": rules })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    query_log::log().settled_count("").await;
    let writes: Vec<String> = query_log::log().entries()[window_start..]
        .iter()
        .map(|(sql, _)| sql.clone())
        .filter(|q| {
            q.contains("INSERT INTO virtual_mcp_tools")
                || q.contains("DELETE FROM virtual_mcp_tools")
        })
        .collect();
    assert_eq!(
        writes.len(),
        2,
        "50 rules must be one DELETE + one multi-row INSERT: {writes:?}"
    );
    assert!(
        writes[0].contains("DELETE FROM virtual_mcp_tools"),
        "delete first: {writes:?}"
    );
    assert_eq!(
        writes[1].matches("(?, ?, ?, ?, ?, ?)").count(),
        50,
        "the single INSERT carries all 50 rule tuples: {}",
        writes[1]
    );

    let (status, body) = fx
        .req("GET", &format!("/api/virtual-mcp/{vmcp_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let stored = body["tools"].as_array().expect("tools array");
    assert_eq!(stored.len(), 50, "every rule persisted");
    assert_eq!(stored[49]["server_id"], rules[49]["server_id"]);
}

#[tokio::test]
async fn rules_target_accounts_and_view_breaks_down_per_account() {
    let _serial = query_log::serial().await;
    let fx = fixture().await;
    let srv = add_multi_account_server(&fx, "multi", &["echo", "other"]).await;

    let (status, vmcp) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({
                "slug": "design",
                "name": "Design",
                "tools": [
                    { "account_id": srv.primary_id, "tool_pattern": "echo", "mode": "include" },
                    { "account_id": srv.secondary_id, "tool_pattern": "echo", "mode": "exclude" }
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    assert_eq!(vmcp["server_count"], json!(1));
    assert_eq!(vmcp["account_count"], json!(2));
    assert_eq!(vmcp["tools_exposed"], json!(2));
    assert_eq!(vmcp["tools_total"], json!(4));
    let tools = vmcp["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["account_id"], json!(srv.primary_id));
    assert_eq!(tools[0]["server_id"], json!(srv.id));
    assert_eq!(tools[1]["account_id"], json!(srv.secondary_id));
    assert_eq!(tools[1]["server_id"], json!(srv.id));

    let id = vmcp["id"].as_str().unwrap();
    let (status, view) = fx
        .req("GET", &format!("/api/virtual-mcp/{id}/view"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    assert_eq!(view["vmcp"]["account_count"], json!(2));
    assert_eq!(view["vmcp"]["tools_exposed"], json!(2));
    let cards = view["servers"].as_array().unwrap();
    assert_eq!(cards.len(), 2, "one card per attached account: {view}");
    assert_eq!(cards[0]["server_id"], json!(srv.id));
    assert_eq!(cards[0]["account_id"], json!(srv.primary_id));
    assert_eq!(cards[0]["account_handle"], json!(srv.primary_handle));
    assert_eq!(cards[0]["included"], json!(["echo"]));
    assert_eq!(cards[0]["excluded"], json!(["other"]));
    assert_eq!(cards[1]["account_id"], json!(srv.secondary_id));
    assert_eq!(cards[1]["account_handle"], json!(srv.secondary_handle));
    assert_eq!(cards[1]["included"], json!(["other"]));
    assert_eq!(cards[1]["excluded"], json!(["echo"]));
    let included: usize = cards
        .iter()
        .map(|c| c["included"].as_array().unwrap().len())
        .sum();
    assert_eq!(included, 2);

    let (status, preview) = fx
        .req("GET", &format!("/api/virtual-mcp/{id}/preview-tools"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "body: {preview}");
    let preview_tools = preview["tools"].as_array().unwrap();
    assert_eq!(preview_tools.len(), 2, "preview: {preview}");
    let primary_name = format!("__design__multi__{}__echo", srv.primary_handle);
    let secondary_name = format!("__design__multi__{}__other", srv.secondary_handle);
    let primary_tool = preview_tools
        .iter()
        .find(|t| t["exposed_name"] == json!(primary_name))
        .unwrap_or_else(|| panic!("primary tool missing: {preview}"));
    assert_eq!(primary_tool["account_id"], json!(srv.primary_id));
    assert_eq!(primary_tool["account_handle"], json!(srv.primary_handle));
    assert_eq!(primary_tool["server_id"], json!(srv.id));
    assert_eq!(primary_tool["tool"], json!("echo"));
    let secondary_tool = preview_tools
        .iter()
        .find(|t| t["exposed_name"] == json!(secondary_name))
        .unwrap_or_else(|| panic!("secondary tool missing: {preview}"));
    assert_eq!(secondary_tool["account_id"], json!(srv.secondary_id));
    assert_eq!(
        secondary_tool["account_handle"],
        json!(srv.secondary_handle)
    );
}

#[tokio::test]
async fn rule_validation_rejects_missing_or_foreign_account_and_duplicates() {
    let _serial = query_log::serial().await;
    let fx = fixture().await;
    let multi = add_multi_account_server(&fx, "multi", &["echo"]).await;
    let single = add_echo_server(&fx, &fx._ct, "single", &["echo"]).await;

    for (tools, field) in [
        (
            json!([{ "server_id": multi.id, "tool_pattern": "*", "mode": "include" }]),
            "account_id",
        ),
        (
            json!([{ "account_id": "missing", "tool_pattern": "*", "mode": "include" }]),
            "account_id",
        ),
        (
            json!([{ "server_id": single, "account_id": multi.primary_id, "tool_pattern": "*", "mode": "include" }]),
            "account_id",
        ),
        (
            json!([
                { "account_id": multi.primary_id, "tool_pattern": "*", "mode": "include" },
                { "account_id": multi.primary_id, "tool_pattern": "*", "mode": "include" }
            ]),
            "tools",
        ),
    ] {
        let (status, body) = fx
            .req(
                "POST",
                "/api/virtual-mcp",
                Some(json!({ "slug": "design", "name": "D", "tools": tools })),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
        assert_eq!(body["error"]["code"], json!("validation_error"), "{body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains(field),
            "expected {field} in {body}"
        );
    }

    // Legacy server_id rule on a single-account server resolves to its
    // primary account and carries account_id in the response.
    let (status, accounts) = fx
        .req("GET", &format!("/api/mcp-servers/{single}/accounts"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let primary_id = accounts[0]["id"].as_str().unwrap().to_owned();
    let (status, vmcp) = fx
        .req(
            "POST",
            "/api/virtual-mcp",
            Some(json!({
                "slug": "legacy",
                "name": "Legacy",
                "tools": [{ "server_id": single, "tool_pattern": "echo", "mode": "include" }]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {vmcp}");
    assert_eq!(vmcp["tools"][0]["account_id"], json!(primary_id));
    assert_eq!(vmcp["tools"][0]["server_id"], json!(single));
    assert_eq!(vmcp["account_count"], json!(1));
}
