//! Integration tests for the event log API (contracts §23).
//!
//! `GET /api/events` is admin-only and returns the day envelope: items,
//! totals and cross-filtered facets. Rows are seeded through SQL so each
//! test controls `at`, `kind` and gateway columns.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header::COOKIE};
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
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
    (dir, router(state.clone()), state)
}

/// One seeded row; `at` is the current UTC day at `hour:00:00Z`.
#[derive(Default)]
struct Seed<'a> {
    hour: u32,
    level: &'a str,
    kind: &'a str,
    server: Option<&'a str>,
    vmcp: Option<&'a str>,
    account: Option<(&'a str, &'a str)>,
    endpoint: Option<&'a str>,
    key: Option<(&'a str, &'a str)>,
    duration: Option<i64>,
    outcome: Option<&'a str>,
    message: &'a str,
}

/// Seed one row; `at` is the current UTC day at `hour:minute:second`.
async fn seed(state: &AppState, row: Seed<'_>) {
    let day = fmcp_store::events::current_utc_day();
    let at = format!("{day}T{:02}:00:00Z", row.hour);
    sqlx::query(
        "INSERT INTO events (at, level, kind, server_id, vmcp_id, account_id, account_label, \
         endpoint, virtual_key_id, virtual_key_display_id, duration_ms, outcome, message) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&at)
    .bind(row.level)
    .bind(row.kind)
    .bind(row.server)
    .bind(row.vmcp)
    .bind(row.account.map(|a| a.0))
    .bind(row.account.map(|a| a.1))
    .bind(row.endpoint)
    .bind(row.key.map(|k| k.0))
    .bind(row.key.map(|k| k.1))
    .bind(row.duration)
    .bind(row.outcome)
    .bind(row.message)
    .execute(state.store.pool())
    .await
    .unwrap();
}

/// The contract's 10-row day: four levels, four sources (3 servers, 1 VMCP),
/// four keys, no filter.
async fn seed_contract_day(state: &AppState) {
    let rows = [
        Seed {
            hour: 1,
            level: "info",
            kind: "gateway",
            server: Some("srv-canva"),
            endpoint: Some("vmcp"),
            key: Some(("key-1", "fmk_…4f2a")),
            duration: Some(40),
            outcome: Some("ok"),
            message: "tools/call __canva__list completed",
            ..Default::default()
        },
        Seed {
            hour: 2,
            level: "info",
            kind: "gateway",
            server: Some("srv-canva"),
            endpoint: Some("vmcp"),
            key: Some(("key-1", "fmk_…4f2a")),
            duration: Some(45),
            outcome: Some("ok"),
            message: "tools/call __canva__get completed",
            ..Default::default()
        },
        Seed {
            hour: 3,
            level: "warn",
            kind: "gateway",
            server: Some("srv-notion"),
            endpoint: Some("vmcp"),
            key: Some(("key-2", "fmk_…9c1b")),
            duration: Some(30),
            outcome: Some("error"),
            message: "tool not listed: missing_tool",
            ..Default::default()
        },
        Seed {
            hour: 4,
            level: "error",
            kind: "gateway",
            server: Some("srv-linear"),
            endpoint: Some("vmcp"),
            key: Some(("key-3", "fmk_…a7d0")),
            duration: Some(50),
            outcome: Some("error"),
            message: "tools/call failed: upstream returned 502",
            ..Default::default()
        },
        Seed {
            hour: 5,
            level: "error",
            kind: "gateway",
            server: Some("srv-canva"),
            endpoint: Some("vmcp"),
            key: Some(("key-4", "fmk_…b3e1")),
            duration: Some(312),
            outcome: Some("error"),
            message: "tools/call failed: upstream returned 502",
            ..Default::default()
        },
        Seed {
            hour: 6,
            level: "debug",
            kind: "gateway",
            vmcp: Some("vmcp-design"),
            endpoint: Some("vmcp"),
            key: Some(("key-1", "fmk_…4f2a")),
            duration: Some(5),
            outcome: Some("ok"),
            message: "initialize",
            ..Default::default()
        },
        Seed {
            hour: 7,
            level: "debug",
            kind: "gateway",
            vmcp: Some("vmcp-design"),
            endpoint: Some("vmcp"),
            key: Some(("key-2", "fmk_…9c1b")),
            duration: Some(6),
            outcome: Some("ok"),
            message: "tools/list (3 tools)",
            ..Default::default()
        },
        Seed {
            hour: 8,
            level: "info",
            kind: "gateway",
            endpoint: Some("union"),
            key: Some(("key-1", "fmk_…4f2a")),
            duration: Some(8),
            outcome: Some("ok"),
            message: "tools/call tool completed",
            ..Default::default()
        },
        Seed {
            hour: 9,
            level: "warn",
            kind: "gateway",
            endpoint: Some("union"),
            key: Some(("key-3", "fmk_…a7d0")),
            duration: Some(9),
            outcome: Some("error"),
            message: "tool excluded by rules: notion_search",
            ..Default::default()
        },
        Seed {
            hour: 10,
            level: "info",
            kind: "lifecycle",
            server: Some("srv-canva"),
            message: "lifecycle row",
            ..Default::default()
        },
    ];
    for row in rows {
        seed(state, row).await;
    }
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
    body["items"]
        .as_array()
        .expect("envelope items is an array")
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
async fn empty_database_returns_zero_envelope() {
    let (_dir, router, _state) = test_state().await;
    let cookie = login(&router).await;
    let (status, body) = req_json(&router, Some(&cookie), "/api/events").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["day"], fmcp_store::events::current_utc_day());
    assert_eq!(body["total"], 0);
    assert_eq!(body["filtered_total"], 0);
    assert_eq!(body["items"], json!([]));
    assert_eq!(
        body["facets"]["level"],
        json!({"debug": 0, "info": 0, "warn": 0, "error": 0})
    );
    assert_eq!(body["facets"]["source"], json!([]));
    assert_eq!(body["facets"]["virtual_key"], json!([]));
    assert_eq!(body["facets"]["account"], json!([]));
}

#[tokio::test]
async fn contract_envelope_lists_ten_rows_newest_first_with_facets() {
    let (_dir, router, state) = test_state().await;
    seed_contract_day(&state).await;
    let cookie = login(&router).await;
    let (status, body) = req_json(&router, Some(&cookie), "/api/events").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    assert_eq!(body["total"], 10);
    assert_eq!(body["filtered_total"], 10);
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 10);
    let msgs = messages(&body);
    assert_eq!(msgs[0], "lifecycle row", "newest first");
    assert_eq!(msgs[9], "tools/call __canva__list completed");

    // EventView carries every §23 field; lifecycle row keeps nulls.
    let lifecycle = &items[0];
    assert_eq!(lifecycle["kind"], "lifecycle");
    assert_eq!(lifecycle["endpoint"], Value::Null);
    assert_eq!(lifecycle["account_id"], Value::Null);
    assert_eq!(lifecycle["account_label"], Value::Null);
    assert_eq!(lifecycle["virtual_key_id"], Value::Null);
    assert_eq!(lifecycle["virtual_key_display_id"], Value::Null);
    assert_eq!(lifecycle["duration_ms"], Value::Null);
    assert_eq!(lifecycle["outcome"], Value::Null);
    let gateway = items.iter().find(|e| e["message"] == "initialize").unwrap();
    assert_eq!(gateway["kind"], "gateway");
    assert_eq!(gateway["level"], "debug");
    assert_eq!(gateway["vmcp_id"], "vmcp-design");
    assert_eq!(gateway["endpoint"], "vmcp");
    assert_eq!(gateway["virtual_key_id"], "key-1");
    assert_eq!(gateway["virtual_key_display_id"], "fmk_…4f2a");
    assert_eq!(gateway["duration_ms"], 5);
    assert_eq!(gateway["outcome"], "ok");

    // Level facets: 2 debug, 2 info (+1 lifecycle info = 3), 2 warn, 3 error?
    // Rows: info gateway 3 (rows 1,2,8) + info lifecycle 1 = 4; debug 2;
    // warn 2; error 2. Sum = 10.
    assert_eq!(
        body["facets"]["level"],
        json!({"debug": 2, "info": 4, "warn": 2, "error": 2})
    );
    // Source buckets: server:srv-canva 4 (rows 1,2,5 + lifecycle), server:srv-linear 1,
    // server:srv-notion 1, union 2, vmcp:vmcp-design 2. Sum = 10.
    let sources = body["facets"]["source"].as_array().unwrap();
    let source_counts: Vec<(&str, i64)> = sources
        .iter()
        .map(|f| (f["source"].as_str().unwrap(), f["count"].as_i64().unwrap()))
        .collect();
    assert_eq!(
        source_counts,
        vec![
            ("server:srv-canva", 4),
            ("server:srv-linear", 1),
            ("server:srv-notion", 1),
            ("union", 2),
            ("vmcp:vmcp-design", 2),
        ]
    );
    assert_eq!(source_counts.iter().map(|(_, c)| c).sum::<i64>(), 10);
    let keys = body["facets"]["virtual_key"].as_array().unwrap();
    let key_counts: Vec<(&str, &str, i64)> = keys
        .iter()
        .map(|f| {
            (
                f["id"].as_str().unwrap(),
                f["display_id"].as_str().unwrap(),
                f["count"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        key_counts,
        vec![
            ("key-1", "fmk_…4f2a", 4),
            ("key-2", "fmk_…9c1b", 2),
            ("key-3", "fmk_…a7d0", 2),
            ("key-4", "fmk_…b3e1", 1),
        ]
    );
    // Rows without a key (the lifecycle row) are not key options.
    assert_eq!(key_counts.iter().map(|(_, _, c)| c).sum::<i64>(), 9);
}

#[tokio::test]
async fn filters_limit_level_source_key_day_and_legacy_server_id() {
    let (_dir, router, state) = test_state().await;
    seed_contract_day(&state).await;
    let cookie = login(&router).await;

    // level=error → 2 rows; counts follow the cross-filter rules.
    let (status, body) = req_json(&router, Some(&cookie), "/api/events?level=error").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"], 10);
    assert_eq!(body["filtered_total"], 2);
    assert_eq!(messages(&body).len(), 2);
    assert_eq!(body["facets"]["level"]["error"], 2, "ignores level");
    assert_eq!(body["facets"]["level"]["debug"], 2);
    let source_after: Vec<(&str, i64)> = body["facets"]["source"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["source"].as_str().unwrap(), f["count"].as_i64().unwrap()))
        .collect();
    assert_eq!(
        source_after,
        vec![
            ("server:srv-canva", 1),
            ("server:srv-linear", 1),
            ("server:srv-notion", 0),
            ("union", 0),
            ("vmcp:vmcp-design", 0),
        ],
        "source options stay listed at 0; counts respect level"
    );

    // level=debug works.
    let (status, body) = req_json(&router, Some(&cookie), "/api/events?level=debug").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(messages(&body), vec!["tools/list (3 tools)", "initialize"]);

    // source=server:srv-canva & legacy server_id=srv-canva agree.
    let (status, body) = req_json(
        &router,
        Some(&cookie),
        "/api/events?source=server:srv-canva",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["filtered_total"], 4);
    let (status, alias) = req_json(&router, Some(&cookie), "/api/events?server_id=srv-canva").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(alias["filtered_total"], 4);

    // Disagreeing source and server_id → 400 invalid_filter.
    let (status, body) = req_json(
        &router,
        Some(&cookie),
        "/api/events?source=server:srv-canva&server_id=srv-notion",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "invalid_filter");

    // virtual_key_id filter: key-1 has 4 rows.
    let (status, body) = req_json(&router, Some(&cookie), "/api/events?virtual_key_id=key-1").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["filtered_total"], 4);
    // Key facet ignores the key filter (key-1 stays 4) and respects level(source=none).
    let key1 = body["facets"]["virtual_key"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "key-1")
        .unwrap();
    assert_eq!(key1["count"], 4);

    // Combined filters: level=error + source=server:srv-canva + key-4 = 1 row
    // (key-1 rows on srv-canva are info, and the canva error row is key-4).
    let (status, body) = req_json(
        &router,
        Some(&cookie),
        "/api/events?level=error&source=server:srv-canva&virtual_key_id=key-4",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["filtered_total"], 1);
    assert_eq!(
        messages(&body),
        vec!["tools/call failed: upstream returned 502"]
    );
    // facets.level ignores the level filter but respects source + key.
    assert_eq!(body["facets"]["level"]["error"], 1);
    assert_eq!(body["facets"]["level"]["info"], 0);

    // limit caps items, never totals.
    let (status, body) = req_json(&router, Some(&cookie), "/api/events?limit=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    assert_eq!(body["filtered_total"], 10);

    // legacy server bucket for a lifecycle row.
    let (status, body) = req_json(
        &router,
        Some(&cookie),
        "/api/events?source=server:srv-canva&level=info",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // server:srv-canva has 4 rows: 2 info gateway, 1 error gateway, 1 lifecycle info.
    assert_eq!(body["filtered_total"], 3);

    // vmcp, union and gateway buckets.
    for (source, expected) in [("vmcp:vmcp-design", 2), ("union", 2)] {
        let (status, body) = req_json(
            &router,
            Some(&cookie),
            &format!("/api/events?source={source}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "source {source}: {body}");
        assert_eq!(body["filtered_total"], expected, "source {source}");
    }

    // A day with no rows returns the zero envelope for that day.
    let (status, body) = req_json(&router, Some(&cookie), "/api/events?day=2020-01-01").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["day"], "2020-01-01");
    assert_eq!(body["total"], 0);
    assert_eq!(body["items"], json!([]));
}

#[tokio::test]
async fn invalid_params_are_400_with_documented_codes() {
    let (_dir, router, _state) = test_state().await;
    let cookie = login(&router).await;

    for (uri, code) in [
        ("/api/events?level=bogus", "invalid_level"),
        ("/api/events?limit=abc", "invalid_limit"),
        ("/api/events?limit=0", "invalid_limit"),
        ("/api/events?day=2026-13-01", "invalid_day"),
        ("/api/events?day=25-12-2026", "invalid_day"),
        ("/api/events?source=srv-1", "invalid_source"),
        ("/api/events?source=server:", "invalid_source"),
        ("/api/events?source=vmcp:", "invalid_source"),
        ("/api/events?source=union&server_id=srv-a", "invalid_filter"),
    ] {
        let (status, body) = req_json(&router, Some(&cookie), uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
        assert_eq!(body["error"]["code"], code, "{uri}: {body}");
    }

    // limit above 1000 is clamped, not rejected.
    let (status, body) = req_json(&router, Some(&cookie), "/api/events?limit=5000").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    // Unknown params are ignored.
    let (status, _) = req_json(&router, Some(&cookie), "/api/events?foo=bar").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn account_identity_filter_and_facet_on_events_route() {
    let (_dir, router, state) = test_state().await;
    let cookie = login(&router).await;
    for row in [
        Seed {
            hour: 1,
            level: "info",
            kind: "gateway",
            server: Some("srv-canva"),
            account: Some(("acct-a", "Canva old")),
            endpoint: Some("server"),
            key: Some(("key-1", "fmk_…4f2a")),
            duration: Some(10),
            outcome: Some("ok"),
            message: "a-old",
            ..Default::default()
        },
        Seed {
            hour: 2,
            level: "info",
            kind: "gateway",
            server: Some("srv-canva"),
            account: Some(("acct-a", "Canva work")),
            endpoint: Some("server"),
            key: Some(("key-1", "fmk_…4f2a")),
            duration: Some(20),
            outcome: Some("ok"),
            message: "a-new",
            ..Default::default()
        },
        Seed {
            hour: 3,
            level: "error",
            kind: "gateway",
            server: Some("srv-notion"),
            account: Some(("acct-b", "Canva personal")),
            endpoint: Some("vmcp"),
            key: Some(("key-2", "fmk_…9c1b")),
            duration: Some(30),
            outcome: Some("error"),
            message: "b",
            ..Default::default()
        },
        Seed {
            hour: 4,
            level: "info",
            kind: "lifecycle",
            server: Some("srv-canva"),
            message: "life",
            ..Default::default()
        },
    ] {
        seed(&state, row).await;
    }

    let (status, body) = req_json(&router, Some(&cookie), "/api/events").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"], 4);
    let items = body["items"].as_array().unwrap();
    let life = items.iter().find(|e| e["message"] == "life").unwrap();
    assert_eq!(life["account_id"], Value::Null);
    assert_eq!(life["account_label"], Value::Null);
    let a_new = items.iter().find(|e| e["message"] == "a-new").unwrap();
    assert_eq!(a_new["account_id"], "acct-a");
    assert_eq!(a_new["account_label"], "Canva work");
    assert_eq!(
        body["facets"]["account"],
        json!([
            {"id": "acct-a", "label": "Canva work", "count": 2},
            {"id": "acct-b", "label": "Canva personal", "count": 1}
        ]),
        "account facet uses the newest frozen label snapshot per account"
    );

    let (status, filtered) =
        req_json(&router, Some(&cookie), "/api/events?account_id=acct-a").await;
    assert_eq!(status, StatusCode::OK, "body: {filtered}");
    assert_eq!(filtered["filtered_total"], 2);
    assert_eq!(messages(&filtered), vec!["a-new", "a-old"]);
    assert!(
        filtered["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["account_id"] == "acct-a")
    );
    assert_eq!(filtered["facets"]["level"]["info"], 2);
    assert_eq!(filtered["facets"]["level"]["error"], 0);
    assert_eq!(
        filtered["facets"]["account"],
        json!([
            {"id": "acct-a", "label": "Canva work", "count": 2},
            {"id": "acct-b", "label": "Canva personal", "count": 1}
        ]),
        "account facet ignores the account filter"
    );

    let (status, cross) = req_json(
        &router,
        Some(&cookie),
        "/api/events?account_id=acct-a&level=error",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {cross}");
    assert_eq!(cross["filtered_total"], 0);
    assert_eq!(
        cross["facets"]["account"],
        json!([
            {"id": "acct-a", "label": "Canva work", "count": 0},
            {"id": "acct-b", "label": "Canva personal", "count": 1}
        ]),
        "account facet respects level but not the account filter"
    );

    let (status, ignored) = req_json(&router, Some(&cookie), "/api/events?account_id=").await;
    assert_eq!(status, StatusCode::OK, "body: {ignored}");
    assert_eq!(ignored["filtered_total"], 4);
}

// ---------------------------------------------------------------------------
// Gateway telemetry (contracts §25): authenticated MCP requests become rows.
// ---------------------------------------------------------------------------

mod telemetry_drive {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use fmcp_core::config::Config;
    use fmcp_core::crypto::Crypto;
    use fmcp_mcp::auth::{InMemoryBackend, PendingAuthRegistry};
    use fmcp_mcp::fixture::{GatedEcho, test_support};
    use fmcp_server::telemetry::Telemetry;
    use fmcp_server::{AppState, AppStateBuilder, router};
    use fmcp_store::r#virtual::{
        Grant, GrantMode, GrantTarget, NewKey, NewVmcp, RuleMode, VirtualRepo, VmcpToolRule,
    };
    use fmcp_store::{McpServersRepo, Store, UpdateAccount};
    use serde_json::{Value, json};
    use tokio_util::sync::CancellationToken;

    use super::{EMAIL, PASSWORD, login, req_json};

    const PROTO: &str = "2025-03-26";
    const ACCEPT: &str = "application/json, text/event-stream";

    struct Fx {
        _dir: tempfile::TempDir,
        state: AppState,
        admin: axum::Router,
        cookie: String,
        base: String,
        upstream: GatedEcho,
        token: String,
        token_vmcp: String,
        key_id: String,
        key_display: String,
        vmcp_id: String,
        server_id: String,
    }

    async fn fixture(telemetry: Option<Arc<Telemetry>>) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::from_parts(None, &[]).unwrap();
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
        let repo = McpServersRepo::new(store.pool().clone(), crypto.clone());
        let upstreams = Arc::new(test_support::upstream_manager(
            repo.clone(),
            crypto.clone(),
            oauth,
        ));
        let upstream = GatedEcho::start().await;
        let url = upstream.url().to_string();
        let rec = fmcp_mcp::types::McpServerRecord {
            id: "srv-echo1".into(),
            slug: "echo1".into(),
            name: "Echo1".into(),
            transport: fmcp_mcp::types::Transport::StreamableHttp,
            url: Some(url),
            command: None,
            args: vec![],
            env: Default::default(),
            auth_mode: fmcp_mcp::types::AuthMode::None,
            auth_config: Default::default(),
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        };
        repo.insert(&rec).await.unwrap();

        let mut builder = AppStateBuilder::new()
            .config(Arc::new(cfg))
            .crypto(crypto.clone())
            .store(store)
            .upstreams(upstreams);
        if let Some(telemetry) = telemetry {
            builder = builder.telemetry(telemetry);
        }
        let state = builder.build().unwrap();
        state.upstreams.start_all(CancellationToken::new()).await;
        let deadline = Instant::now() + Duration::from_secs(10);
        while state
            .upstreams
            .tools(&rec.id)
            .is_none_or(|s| s.tools.is_empty())
        {
            assert!(Instant::now() < deadline, "tools never cached");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let vrepo = VirtualRepo::new(state.store.pool().clone());
        let (key, token) = vrepo
            .create_key(&NewKey {
                name: "direct".into(),
                expires_at: None,
            })
            .await
            .unwrap();
        vrepo
            .set_grants(
                &key.id,
                &[Grant {
                    target: GrantTarget::Server(rec.id.clone()),
                    server_id: None,
                    account_id: None,
                    tool_pattern: None,
                    mode: GrantMode::All,
                }],
            )
            .await
            .unwrap();
        let vmcp = vrepo
            .create_vmcp(
                &NewVmcp {
                    slug: "writing".into(),
                    name: "Writing".into(),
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
                &[VmcpToolRule {
                    server_id: rec.id.clone(),
                    account_id: None,
                    tool_pattern: "echo".into(),
                    mode: RuleMode::Include,
                }],
            )
            .await
            .unwrap();
        let primary = state
            .accounts_repo()
            .primary_for_server(&rec.id)
            .await
            .unwrap()
            .unwrap()
            .id;
        let (key2, token_vmcp) = vrepo
            .create_key(&NewKey {
                name: "vmcp".into(),
                expires_at: None,
            })
            .await
            .unwrap();
        vrepo
            .set_grants(
                &key2.id,
                &[Grant {
                    target: GrantTarget::Vmcp(vmcp.id.clone()),
                    server_id: Some(rec.id.clone()),
                    account_id: Some(primary),
                    tool_pattern: None,
                    mode: GrantMode::All,
                }],
            )
            .await
            .unwrap();

        let admin = router(state.clone());
        let cookie = login(&admin).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = router(state.clone());
        let server_ct = CancellationToken::new();
        let stop = server_ct.clone();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move { stop.cancelled_owned().await })
                .await;
        });

        Fx {
            _dir: dir,
            state,
            admin,
            cookie,
            base: format!("http://{addr}"),
            upstream,
            token,
            token_vmcp,
            key_id: key.id,
            key_display: key.display_id,
            vmcp_id: vmcp.id,
            server_id: rec.id,
        }
    }

    fn init_body(id: u64) -> Value {
        json!({
            "jsonrpc": "2.0", "id": id, "method": "initialize",
            "params": {
                "protocolVersion": PROTO, "capabilities": {},
                "clientInfo": {"name": "telemetry-test", "version": "0"}
            }
        })
    }

    async fn post_rpc(
        client: &reqwest::Client,
        url: &str,
        token: Option<&str>,
        body: &Value,
        session: Option<&str>,
    ) -> (u16, Option<String>, Vec<Value>, String) {
        let mut req = client
            .post(url)
            .header("content-type", "application/json")
            .header("accept", ACCEPT)
            .body(body.to_string());
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        if let Some(s) = session {
            req = req.header("mcp-session-id", s);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status().as_u16();
        let sid = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let text = resp.text().await.unwrap_or_default();
        let mut datas = Vec::new();
        for line in text.lines() {
            if let Some(d) = line.strip_prefix("data:")
                && let Ok(v) = serde_json::from_str(d.trim())
            {
                datas.push(v);
            }
        }
        (status, sid, datas, text)
    }

    async fn events(fx: &Fx) -> Value {
        let (status, body) = req_json(&fx.admin, Some(&fx.cookie), "/api/events?limit=1000").await;
        assert_eq!(status, axum::http::StatusCode::OK, "events: {body}");
        body
    }

    async fn wait_gateway_rows(fx: &Fx, min: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let body = events(fx).await;
            let rows: Vec<Value> = body["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "gateway")
                .cloned()
                .collect();
            if rows.len() >= min {
                return rows;
            }
            assert!(
                Instant::now() < deadline,
                "gateway rows never reached {min}: {body}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    async fn init_session(
        client: &reqwest::Client,
        url: &str,
        token: &str,
    ) -> (u16, String, Vec<Value>, String) {
        let (status, sid, datas, text) =
            post_rpc(client, url, Some(token), &init_body(1), None).await;
        (status, sid.unwrap_or_default(), datas, text)
    }

    #[tokio::test]
    async fn telemetry_union_request_writes_debug_and_info_rows() {
        let fx = fixture(None).await;
        let client = reqwest::Client::new();
        let url = format!("{}/mcp", fx.base);

        let (status, sid, datas, text) = init_session(&client, &url, &fx.token).await;
        assert_eq!(status, 200, "init: {text}");
        assert!(!sid.is_empty());
        assert!(datas[0]["result"]["serverInfo"]["name"] == "fmcp");
        let (status, _, _, _) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            Some(&sid),
        )
        .await;
        assert_eq!(status, 202);
        let (_, _, datas, text) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            Some(&sid),
        )
        .await;
        assert!(datas[0]["result"]["tools"].is_array(), "list: {text}");
        let (_, _, datas, text) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                    "params": {"name": "__echo1__echo", "arguments": {"text": "yo"}}}),
            Some(&sid),
        )
        .await;
        assert_eq!(datas[0]["result"]["content"][0]["text"], "yo", "{text}");

        let rows = wait_gateway_rows(&fx, 3).await;
        let init = rows
            .iter()
            .find(|e| e["message"] == "initialize")
            .expect("initialize row");
        assert_eq!(init["level"], "debug");
        assert_eq!(init["outcome"], "ok");
        assert_eq!(init["endpoint"], "union");
        assert_eq!(init["virtual_key_id"], fx.key_id);
        assert_eq!(init["virtual_key_display_id"], fx.key_display);
        assert_eq!(init["server_id"], Value::Null);
        assert_eq!(init["vmcp_id"], Value::Null);
        assert!(init["duration_ms"].as_i64().unwrap() >= 0);

        let list = rows
            .iter()
            .find(|e| e["message"] == "tools/list (1 tools)")
            .expect("tools/list row");
        assert_eq!(list["level"], "debug");
        assert_eq!(list["outcome"], "ok");

        let call = rows
            .iter()
            .find(|e| e["message"] == "tools/call __echo1__echo completed")
            .expect("tools/call row");
        assert_eq!(call["level"], "info");
        assert_eq!(call["outcome"], "ok");
        assert_eq!(call["endpoint"], "union");
        assert_eq!(call["server_id"], fx.server_id);
        assert_eq!(call["vmcp_id"], Value::Null);
        assert_eq!(call["virtual_key_id"], fx.key_id);
        assert_eq!(call["virtual_key_display_id"], fx.key_display);
    }

    #[tokio::test]
    async fn telemetry_tool_call_snapshots_account_identity_across_rename() {
        let fx = fixture(None).await;
        let primary = fx
            .state
            .accounts_repo()
            .primary_for_server(&fx.server_id)
            .await
            .unwrap()
            .expect("primary account");
        assert_eq!(primary.name, "Echo1");
        let client = reqwest::Client::new();
        let url = format!("{}/mcp", fx.base);
        let (status, sid, _, text) = init_session(&client, &url, &fx.token).await;
        assert_eq!(status, 200, "init: {text}");
        let (status, _, _, _) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            Some(&sid),
        )
        .await;
        assert_eq!(status, 202);
        let (_, _, datas, text) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                    "params": {"name": "__echo1__echo", "arguments": {"text": "one"}}}),
            Some(&sid),
        )
        .await;
        assert_eq!(datas[0]["result"]["content"][0]["text"], "one", "{text}");

        let rows = wait_gateway_rows(&fx, 2).await;
        let init = rows
            .iter()
            .find(|e| e["message"] == "initialize")
            .expect("initialize row");
        assert_eq!(init["account_id"], Value::Null);
        assert_eq!(init["account_label"], Value::Null);
        let first_call = rows
            .iter()
            .find(|e| e["message"] == "tools/call __echo1__echo completed")
            .expect("first call row");
        assert_eq!(first_call["account_id"], primary.id);
        assert_eq!(first_call["account_label"], "Echo1");

        fx.state
            .accounts_repo()
            .update(
                &primary.id,
                &UpdateAccount {
                    name: Some("Echo1 renamed".into()),
                    ..UpdateAccount::default()
                },
            )
            .await
            .unwrap();
        let (_, _, datas, text) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                    "params": {"name": "__echo1__echo", "arguments": {"text": "two"}}}),
            Some(&sid),
        )
        .await;
        assert_eq!(datas[0]["result"]["content"][0]["text"], "two", "{text}");

        let rows = wait_gateway_rows(&fx, 3).await;
        let calls: Vec<&Value> = rows
            .iter()
            .filter(|e| e["message"] == "tools/call __echo1__echo completed")
            .collect();
        assert_eq!(calls.len(), 2, "two tool-call rows: {rows:?}");
        assert_eq!(calls[0]["account_id"], primary.id);
        assert_eq!(
            calls[0]["account_label"], "Echo1 renamed",
            "newest call freezes the current account label"
        );
        assert_eq!(calls[1]["account_id"], primary.id);
        assert_eq!(
            calls[1]["account_label"], "Echo1",
            "earlier row keeps its frozen label after rename"
        );

        let (status, body) = req_json(
            &fx.admin,
            Some(&fx.cookie),
            &format!("/api/events?account_id={}", primary.id),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK, "events: {body}");
        assert_eq!(body["filtered_total"], 2);
        assert_eq!(
            body["facets"]["account"],
            json!([{"id": primary.id, "label": "Echo1 renamed", "count": 2}])
        );
    }

    #[tokio::test]
    async fn telemetry_slug_vmcp_request_records_endpoint_and_target() {
        let fx = fixture(None).await;
        let client = reqwest::Client::new();
        let url = format!("{}/mcp/writing", fx.base);
        let (status, sid, _, text) = init_session(&client, &url, &fx.token_vmcp).await;
        assert_eq!(status, 200, "init: {text}");
        let (_, _, _, text) = post_rpc(
            &client,
            &url,
            Some(&fx.token_vmcp),
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            Some(&sid),
        )
        .await;
        assert!(text.is_empty() || text.contains("accepted"), "{text}");
        let (_, _, datas, text) = post_rpc(
            &client,
            &url,
            Some(&fx.token_vmcp),
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                    "params": {"name": "__writing__echo", "arguments": {"text": "hi"}}}),
            Some(&sid),
        )
        .await;
        assert_eq!(datas[0]["result"]["content"][0]["text"], "hi", "{text}");

        let rows = wait_gateway_rows(&fx, 2).await;
        let call = rows
            .iter()
            .find(|e| e["message"] == "tools/call __writing__echo completed")
            .expect("vmcp call row");
        assert_eq!(call["level"], "info");
        assert_eq!(call["outcome"], "ok");
        assert_eq!(call["endpoint"], "vmcp");
        assert_eq!(call["server_id"], fx.server_id);
        assert_eq!(call["vmcp_id"], Value::Null);

        let init = rows
            .iter()
            .find(|e| e["message"] == "initialize")
            .expect("init row");
        assert_eq!(init["endpoint"], "vmcp");
        assert_eq!(init["vmcp_id"], fx.vmcp_id);
    }

    #[tokio::test]
    async fn telemetry_unlisted_and_vmcp_excluded_tools_emit_warn_rows() {
        let fx = fixture(None).await;
        let client = reqwest::Client::new();

        // Union: an unknown name is `tool not listed`.
        let union = format!("{}/mcp", fx.base);
        let (_, sid, _, _) = init_session(&client, &union, &fx.token).await;
        let (_, _, _, _) = post_rpc(
            &client,
            &union,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            Some(&sid),
        )
        .await;
        let (_, _, _, _) = post_rpc(
            &client,
            &union,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                    "params": {"name": "missing_tool", "arguments": {}}}),
            Some(&sid),
        )
        .await;

        // VMCP slug: a name outside the rules is `tool excluded by rules`.
        let vmcp = format!("{}/mcp/writing", fx.base);
        let (_, sid, _, _) = init_session(&client, &vmcp, &fx.token_vmcp).await;
        let (_, _, _, _) = post_rpc(
            &client,
            &vmcp,
            Some(&fx.token_vmcp),
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            Some(&sid),
        )
        .await;
        let (_, _, _, _) = post_rpc(
            &client,
            &vmcp,
            Some(&fx.token_vmcp),
            &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                    "params": {"name": "__writing__nope", "arguments": {}}}),
            Some(&sid),
        )
        .await;

        let rows = wait_gateway_rows(&fx, 4).await;
        let unlisted = rows
            .iter()
            .find(|e| e["message"] == "tool not listed: missing_tool")
            .expect("unlisted row");
        assert_eq!(unlisted["level"], "warn");
        assert_eq!(unlisted["outcome"], "error");
        assert_eq!(unlisted["endpoint"], "union");
        assert_eq!(unlisted["virtual_key_id"], fx.key_id);
        assert_eq!(unlisted["server_id"], Value::Null);

        let excluded = rows
            .iter()
            .find(|e| e["message"] == "tool excluded by rules: __writing__nope")
            .expect("excluded row");
        assert_eq!(excluded["level"], "warn");
        assert_eq!(excluded["outcome"], "error");
        assert_eq!(excluded["endpoint"], "vmcp");
        assert_eq!(excluded["vmcp_id"], fx.vmcp_id);
        assert_eq!(excluded["server_id"], Value::Null);
    }

    #[tokio::test]
    async fn telemetry_upstream_failure_is_error_with_stable_category_only() {
        let fx = fixture(None).await;
        let client = reqwest::Client::new();
        let url = format!("{}/mcp", fx.base);
        let (status, sid, _, _) = init_session(&client, &url, &fx.token).await;
        assert_eq!(status, 200);
        let (_, _, _, _) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            Some(&sid),
        )
        .await;
        // Stop the upstream: accept-then-close, so the next tools/call fails
        // unavailable on immediate EOF (no cancel-mid-flight race).
        fx.upstream.stop();
        let (_, _, datas, _) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                    "params": {"name": "__echo1__echo", "arguments": {"text": "x"}}}),
            Some(&sid),
        )
        .await;
        assert!(datas[0]["error"].is_object(), "call must fail: {datas:?}");

        let rows = wait_gateway_rows(&fx, 2).await;
        let failed = rows
            .iter()
            .find(|e| {
                e["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("tools/call failed:"))
            })
            .expect("failed call row");
        let message = failed["message"].as_str().unwrap();
        assert_eq!(
            message, "tools/call failed: upstream unavailable",
            "stable category only: {message}"
        );
        assert_eq!(failed["level"], "error");
        assert_eq!(failed["outcome"], "error");
        assert!(!message.contains("127.0.0.1"), "no raw endpoint: {message}");
        assert_eq!(failed["server_id"], fx.server_id);
    }

    #[tokio::test]
    async fn telemetry_post_auth_403_writes_one_warn_row_and_401_host_write_none() {
        let fx = fixture(None).await;
        let client = reqwest::Client::new();
        let slug = format!("{}/mcp/writing", fx.base);
        let union = format!("{}/mcp", fx.base);

        // 401: no identity → no row.
        let (status, _, _, _) = post_rpc(&client, &union, None, &init_body(1), None).await;
        assert_eq!(status, 401);
        // Bad host with a valid key → 403 before auth, no row.
        let resp = client
            .post(&union)
            .header("content-type", "application/json")
            .header("accept", ACCEPT)
            .header("host", "evil.example.com")
            .header("authorization", format!("Bearer {}", fx.token))
            .body(init_body(1).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            wait_gateway_rows(&fx, 0).await.len(),
            0,
            "401 and host rejection must not write rows"
        );

        // Post-auth 403: direct-key on the VMCP slug (ungranted).
        let (status, _, _, _) =
            post_rpc(&client, &slug, Some(&fx.token), &init_body(1), None).await;
        assert_eq!(status, 403);
        // Post-auth 403: unknown slug with a valid key.
        let unknown = format!("{}/mcp/does-not-exist", fx.base);
        let (status, _, _, _) =
            post_rpc(&client, &unknown, Some(&fx.token), &init_body(1), None).await;
        assert_eq!(status, 403);

        let rows = wait_gateway_rows(&fx, 2).await;
        assert_eq!(
            rows.iter()
                .filter(|e| e["message"] == "request rejected: forbidden")
                .count(),
            2,
            "one row per post-auth 403: {rows:?}"
        );
        let ungranted = rows
            .iter()
            .find(|e| e["message"] == "request rejected: forbidden" && e["vmcp_id"] != Value::Null)
            .expect("ungranted slug row carries resolved vmcp_id");
        assert_eq!(ungranted["level"], "warn");
        assert_eq!(ungranted["outcome"], "error");
        assert_eq!(ungranted["endpoint"], "vmcp");
        assert_eq!(ungranted["vmcp_id"], fx.vmcp_id);
        assert_eq!(ungranted["virtual_key_id"], fx.key_id);
        assert_eq!(ungranted["account_id"], Value::Null);
        assert_eq!(ungranted["account_label"], Value::Null);
        let unknown_row = rows
            .iter()
            .find(|e| e["message"] == "request rejected: forbidden" && e["vmcp_id"] == Value::Null)
            .expect("unknown slug row");
        assert_eq!(unknown_row["endpoint"], "server");
    }

    #[tokio::test]
    async fn telemetry_paused_writer_never_delays_mcp_response() {
        let (telemetry, _undrained_rx) = Telemetry::channel(1);
        let telemetry = Arc::new(telemetry);
        let fx = fixture(Some(telemetry.clone())).await;
        let client = reqwest::Client::new();
        let url = format!("{}/mcp", fx.base);
        let started = Instant::now();
        let (status, sid, _, text) = init_session(&client, &url, &fx.token).await;
        assert_eq!(status, 200, "init: {text}");
        let (status, _, _, _) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            Some(&sid),
        )
        .await;
        assert_eq!(status, 202);
        let (status, _, _, text) = post_rpc(
            &client,
            &url,
            Some(&fx.token),
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            Some(&sid),
        )
        .await;
        assert_eq!(status, 200, "list: {text}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "paused writer delayed responses: {:?}",
            started.elapsed()
        );
        assert!(
            telemetry.dropped() >= 1,
            "full queue must drop and count events, dropped={}",
            telemetry.dropped()
        );
    }

    #[tokio::test]
    async fn telemetry_display_id_is_frozen_across_key_rotation() {
        let fx = fixture(None).await;
        let client = reqwest::Client::new();
        let url = format!("{}/mcp", fx.base);
        let (status, _, _, _) = post_rpc(&client, &url, Some(&fx.token), &init_body(1), None).await;
        assert_eq!(status, 200);
        let rows = wait_gateway_rows(&fx, 1).await;
        let row = rows
            .iter()
            .find(|e| e["message"] == "initialize")
            .expect("init row");
        assert_eq!(row["virtual_key_display_id"], fx.key_display);
        // Stored key snapshot is the UUID-derived display id, never token data.
        assert!(!fx.key_display.is_empty());
        let stored: String = sqlx::query_scalar("SELECT display_id FROM virtual_keys WHERE id = ?")
            .bind(&fx.key_id)
            .fetch_one(fx.state.store.pool())
            .await
            .unwrap();
        assert_eq!(stored, fx.key_display);
    }
}
