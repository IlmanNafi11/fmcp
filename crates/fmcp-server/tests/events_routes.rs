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
        "INSERT INTO events (at, level, kind, server_id, vmcp_id, endpoint, \
         virtual_key_id, virtual_key_display_id, duration_ms, outcome, message) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&at)
    .bind(row.level)
    .bind(row.kind)
    .bind(row.server)
    .bind(row.vmcp)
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
