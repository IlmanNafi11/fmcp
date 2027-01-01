//! Integration tests for `GET /api/dashboard/summary` (contracts §24).
//!
//! Drives the real router against a real SQLite store and real in-process
//! echo-N upstreams. Assertions cover the empty install, the four cards on a
//! mixed fixture, agreement with the three list endpoints, UTC-day exclusion
//! of lifecycle and other-day rows, nearest-rank p95 and the expiring window.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header::COOKIE};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use time::{Duration as TimeDuration, OffsetDateTime};
use tower::ServiceExt;

use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::auth::{InMemoryBackend, PendingAuthRegistry};
use fmcp_mcp::fixture::{spawn_echo_n_http, test_support};
use fmcp_server::{AppState, AppStateBuilder, router};
use fmcp_store::Store;
use fmcp_store::r#virtual::{NewKey, NewVmcp, RuleMode, VirtualRepo, VmcpToolRule};
use tokio_util::sync::CancellationToken;

#[path = "support/query_log.rs"]
mod query_log;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";

struct Fx {
    _dir: tempfile::TempDir,
    state: AppState,
    admin: axum::Router,
    cookie: String,
}

impl Fx {
    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        let resp = self
            .admin
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(uri)
                    .header("host", "127.0.0.1")
                    .header(COOKIE, &self.cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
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

    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        let resp = self
            .admin
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("host", "127.0.0.1")
                    .header(COOKIE, &self.cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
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
}

async fn test_state() -> Fx {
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
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    let upstreams = Arc::new(test_support::upstream_manager(repo, crypto.clone(), oauth));
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .upstreams(upstreams)
        .build()
        .unwrap();
    let admin = router(state.clone());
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
    assert_eq!(resp.status(), StatusCode::OK, "login must succeed");
    let set_cookie = resp
        .headers()
        .get("set-cookie")
        .expect("login sets fmcp_session")
        .to_str()
        .unwrap()
        .to_owned();
    let cookie = set_cookie.split(';').next().unwrap().to_owned();
    Fx {
        _dir: dir,
        state,
        admin,
        cookie,
    }
}

/// Create an MCP server pointing at an in-process echo-N upstream and wait
/// until its snapshot is cached.
async fn add_echo_server(fx: &Fx, ct: &CancellationToken, slug: &str, names: &[&str]) -> String {
    let url = spawn_echo_n_http(
        ct.clone(),
        names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>(),
    )
    .await;
    let (status, created) = fx
        .post(
            "/api/mcp-servers",
            json!({
                "slug": slug,
                "name": slug,
                "transport": "streamable_http",
                "url": url,
                "enabled": true,
                "auth_mode": "none",
                "auth": {}
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_owned();
    for _ in 0..100 {
        let (status, body) = fx.get(&format!("/api/mcp-servers/{id}/tools")).await;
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

async fn add_disabled_server(fx: &Fx, slug: &str) -> String {
    let (status, created) = fx
        .post(
            "/api/mcp-servers",
            json!({
                "slug": slug,
                "name": slug,
                "transport": "streamable_http",
                "url": "http://127.0.0.1:1/unused",
                "enabled": false,
                "auth_mode": "none",
                "auth": {}
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    created["id"].as_str().unwrap().to_owned()
}

fn rfc3339(at: OffsetDateTime) -> String {
    at.format(&Rfc3339).unwrap()
}

/// Build `n` gateway rows for today's batch: durations 1..=n, the first
/// `errors` of them failing.
fn gateway_events_today(n: i64, errors: i64) -> Vec<fmcp_core::events::NewEvent> {
    let ctx = fmcp_core::events::GatewayContext {
        endpoint: fmcp_core::events::EndpointKind::Union,
        server_id: Some("srv-dash".into()),
        vmcp_id: None,
        key_id: "key-dash".into(),
        key_display_id: "fmk_…d999".into(),
    };
    (1..=n)
        .map(|i| {
            let outcome = if i <= errors {
                fmcp_core::events::EventOutcome::Error
            } else {
                fmcp_core::events::EventOutcome::Ok
            };
            fmcp_core::events::NewEvent::gateway(
                &ctx,
                fmcp_core::events::EventLevel::Info,
                i,
                outcome,
                format!("tools/call demo-{i} completed"),
            )
        })
        .collect()
}

#[tokio::test]
async fn unauthenticated_dashboard_summary_is_401() {
    let _serial = query_log::serial().await;
    let fx = test_state().await;
    let resp = fx
        .admin
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/dashboard/summary")
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn empty_install_returns_zero_cards_and_null_p95() {
    let _serial = query_log::serial().await;
    let fx = test_state().await;
    let (status, body) = fx.get("/api/dashboard/summary").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(
        body,
        json!({
            "servers": {"total": 0, "healthy": 0, "degraded": 0},
            "virtual_mcp": {"total": 0, "tools": 0, "upstreams": 0},
            "virtual_keys": {"total": 0, "expiring_this_week": 0},
            "requests_today": {"total": 0, "p95_ms": null, "errors": 0, "error_rate": 0.0}
        })
    );
}

#[tokio::test]
async fn dashboard_cards_agree_with_list_endpoints_and_today_metrics() {
    let _serial = query_log::serial().await;
    let fx = test_state().await;
    let ct = CancellationToken::new();

    // Servers: 1 connected echo (healthy), 1 disabled (degraded).
    let echo_id = add_echo_server(
        &fx,
        &ct,
        "echo-one",
        &["list_designs", "get_design", "export"],
    )
    .await;
    let offline_id = add_disabled_server(&fx, "offline-one").await;

    // Virtual MCPs: 1 enabled attached to the echo (include `list_*` →
    // exposes 1 of 3 tools; the offline server has no snapshot so it adds
    // an attached upstream but exposes 0), 1 disabled VMCP attached to the
    // echo (contributes 0 tools/upstreams).
    let vrepo = VirtualRepo::new(fx.state.store.pool().clone());
    let enabled = vrepo
        .create_vmcp(
            &NewVmcp {
                slug: "design".into(),
                name: "Design".into(),
                description: None,
                enabled: true,
            },
            Some(&[
                VmcpToolRule {
                    server_id: echo_id.clone(),
                    account_id: None,
                    tool_pattern: "list_*".into(),
                    mode: RuleMode::Include,
                },
                VmcpToolRule {
                    server_id: offline_id.clone(),
                    account_id: None,
                    tool_pattern: "*".into(),
                    mode: RuleMode::Include,
                },
            ]),
        )
        .await
        .unwrap();
    let _disabled = vrepo
        .create_vmcp(
            &NewVmcp {
                slug: "paused".into(),
                name: "Paused".into(),
                description: None,
                enabled: false,
            },
            Some(&[VmcpToolRule {
                server_id: echo_id.clone(),
                account_id: None,
                tool_pattern: "*".into(),
                mode: RuleMode::Include,
            }]),
        )
        .await
        .unwrap();

    // Virtual keys: 1 active expiring in 3 days, 1 active in 10 days (never
    // this week), 1 never-expiring, 1 expired, 1 revoked.
    let now = OffsetDateTime::now_utc();
    let in_days = |days: i64| rfc3339(now + TimeDuration::days(days));
    vrepo
        .create_key(&NewKey {
            name: "expiring".into(),
            expires_at: Some(in_days(3)),
        })
        .await
        .unwrap();
    vrepo
        .create_key(&NewKey {
            name: "later".into(),
            expires_at: Some(in_days(10)),
        })
        .await
        .unwrap();
    vrepo
        .create_key(&NewKey {
            name: "never".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    vrepo
        .create_key(&NewKey {
            name: "expired".into(),
            expires_at: Some(in_days(-1)),
        })
        .await
        .unwrap();
    let (revoked, _) = vrepo
        .create_key(&NewKey {
            name: "revoked".into(),
            expires_at: Some(in_days(2)),
        })
        .await
        .unwrap();
    vrepo.revoke_key(&revoked.id).await.unwrap();

    // Requests today: 20 gateway rows (durations 1..=20 → nearest-rank p95
    // = 19), 2 errors; plus a lifecycle row, yesterday and tomorrow rows.
    let today_events = gateway_events_today(20, 2);
    fx.state
        .events
        .append_gateway_batch(&today_events)
        .await
        .unwrap();
    let lifecycle = fmcp_core::events::NewEvent::lifecycle(
        fmcp_core::events::EventLevel::Error,
        Some("srv-dash".into()),
        "lifecycle row must not count".into(),
        None,
    );
    fx.state.events.append(&lifecycle).await.unwrap();
    // Yesterday/tomorrow gateway rows planted with explicit `at`.
    let now_utc = OffsetDateTime::now_utc();
    for (at, msg) in [
        (rfc3339(now_utc - TimeDuration::days(1)), "yesterday"),
        (rfc3339(now_utc + TimeDuration::days(1)), "tomorrow"),
    ] {
        sqlx::query(
            "INSERT INTO events (at, level, kind, endpoint, virtual_key_id, \
             virtual_key_display_id, duration_ms, outcome, message) \
             VALUES (?, 'info', 'gateway', 'union', 'key-dash', 'fmk_…d999', 500, 'error', ?)",
        )
        .bind(at)
        .bind(msg)
        .execute(fx.state.store.pool())
        .await
        .unwrap();
    }

    let (status, body) = fx.get("/api/dashboard/summary").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    // Servers agree with the list endpoint.
    let (_, servers_list) = fx.get("/api/mcp-servers").await;
    let servers_total = servers_list.as_array().unwrap().len();
    let servers_healthy = servers_list
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["status"]["status"] == "connected")
        .count();
    assert_eq!(servers_total, 2);
    assert_eq!(
        body["servers"],
        json!({"total": servers_total, "healthy": servers_healthy, "degraded": servers_total - servers_healthy})
    );
    assert_eq!(body["servers"]["healthy"], 1, "echo connected");
    assert_eq!(
        body["servers"]["degraded"], 1,
        "disabled server is degraded"
    );

    // Virtual MCP agrees with the list endpoint.
    let (_, vmcp_list) = fx.get("/api/virtual-mcp").await;
    let vmcp_arr = vmcp_list.as_array().unwrap();
    assert_eq!(vmcp_arr.len(), 2);
    let enabled_row = vmcp_arr.iter().find(|v| v["id"] == enabled.id).unwrap();
    assert_eq!(
        enabled_row["tools_exposed"], 1,
        "include list_* exposes one tool"
    );
    assert_eq!(enabled_row["server_count"], 2, "echo + offline attached");
    assert_eq!(
        body["virtual_mcp"],
        json!({"total": 2, "tools": 1, "upstreams": 2}),
        "disabled VMCP contributes 0 tools/upstreams"
    );

    // Virtual keys agree with the list endpoint.
    let (_, keys_list) = fx.get("/api/virtual-keys").await;
    let keys_total = keys_list.as_array().unwrap().len();
    assert_eq!(keys_total, 5);
    assert_eq!(
        body["virtual_keys"],
        json!({"total": keys_total, "expiring_this_week": 1}),
        "only the Active key expiring in 3 days counts"
    );

    // Requests today: gateway rows in the current UTC day only.
    assert_eq!(
        body["requests_today"]["total"], 20,
        "lifecycle/yesterday/tomorrow excluded"
    );
    assert_eq!(body["requests_today"]["p95_ms"], 19);
    assert_eq!(body["requests_today"]["errors"], 2);
    let rate = body["requests_today"]["error_rate"].as_f64().unwrap();
    assert!(
        (rate - 0.1).abs() < 1e-9,
        "error_rate 2/20 = 0.1, got {rate}"
    );
}

/// (H3) The polled summary reads the day's metrics with bounded SQL, not one
/// row buffer per gateway request. (M6) the log envelope's key labels are one
/// newest-row-per-key query, not a scan of every keyed row.
#[tokio::test]
async fn polled_reads_issue_bounded_event_queries() {
    let _serial = query_log::exclusive().await;
    let fx = test_state().await;
    let day = fmcp_store::events::current_utc_day();
    let rows = gateway_events_today(20, 2);
    fx.state.events.append_gateway_batch(&rows).await.unwrap();
    // Two keys, oldest row labelled aaaa, newest row labelled cccc.
    for (hour, key, label) in [
        ("01", "key-1", "fmk_…aaaa"),
        ("02", "key-2", "fmk_…bbbb"),
        ("03", "key-1", "fmk_…cccc"),
    ] {
        sqlx::query(
            "INSERT INTO events (at, level, kind, endpoint, virtual_key_id, \
             virtual_key_display_id, duration_ms, outcome, message) \
             VALUES (?, 'info', 'gateway', 'union', ?, ?, 5, 'ok', ?)",
        )
        .bind(format!("{day}T{hour}:00:00Z"))
        .bind(key)
        .bind(label)
        .bind(format!("keyed-{hour}"))
        .execute(fx.state.store.pool())
        .await
        .unwrap();
    }

    // Summary: two aggregate/scalar queries over `events`, no row fetch.
    // Drain first: the seeding statements log asynchronously on worker threads.
    query_log::log().settled_count("").await;
    query_log::log().clear();
    let (status, body) = fx.get("/api/dashboard/summary").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["requests_today"]["total"], 23);
    assert_eq!(body["requests_today"]["errors"], 2);
    assert_eq!(body["requests_today"]["p95_ms"], 19);
    let summary_queries = query_log::log().settled_count("FROM events").await;
    assert!(
        summary_queries <= 2,
        "summary must not scan the day's event rows, ran {summary_queries}: {:?}",
        query_log::log().sql()
    );
    let summary_rows = query_log::log()
        .entries()
        .iter()
        .filter(|(sql, _)| sql.contains("FROM events"))
        .map(|(_, rows)| *rows)
        .max()
        .unwrap_or(0);
    assert!(
        summary_rows <= 1,
        "summary read {summary_rows} event rows at once; it must aggregate in SQL: {:?}",
        query_log::log().sql()
    );

    // Log envelope: one newest-row label query per label facet (key + account).
    query_log::log().settled_count("").await;
    query_log::log().clear();
    let (status, body) = fx.get("/api/events").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let keys: Vec<(&str, &str)> = body["facets"]["virtual_key"]
        .as_array()
        .expect("virtual_key facet array")
        .iter()
        .map(|f| (f["id"].as_str().unwrap(), f["display_id"].as_str().unwrap()))
        .collect();
    assert_eq!(
        keys,
        vec![
            ("key-1", "fmk_…cccc"),
            ("key-2", "fmk_…bbbb"),
            ("key-dash", "fmk_…d999"),
        ],
        "key-1 keeps its newest row's label, not the older one"
    );
    let label_queries = query_log::log().settled_count("MAX(id)").await;
    assert_eq!(
        label_queries,
        2,
        "each label facet must read its newest snapshots in one query: {:?}",
        query_log::log().sql()
    );
}

/// (N3) The polled dashboard costs a constant number of statements however
/// many VMCPs and member servers exist: rules and servers are read once, not
/// per VMCP.
#[tokio::test]
async fn summary_costs_constant_statements_per_vmcp_count() {
    let _serial = query_log::exclusive().await;
    let fx = test_state().await;
    let mut rules = Vec::new();
    for slug in ["m-one", "m-two", "m-three", "m-four", "m-five"] {
        let id = add_disabled_server(&fx, slug).await;
        rules.push(json!({ "server_id": id, "tool_pattern": "*", "mode": "include" }));
    }

    let (status, body) = fx
        .post(
            "/api/virtual-mcp",
            json!({ "slug": "vmcp-0", "name": "0", "tools": rules }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");

    query_log::log().settled_count("").await;
    query_log::log().clear();
    let (status, body) = fx.get("/api/dashboard/summary").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let one_vmcp = query_log::log().settled_count("SELECT").await;

    for i in 1..20 {
        let (status, body) = fx
            .post(
                "/api/virtual-mcp",
                json!({
                    "slug": format!("vmcp-{i}"),
                    "name": format!("{i}"),
                    "tools": rules
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "body: {body}");
    }

    query_log::log().settled_count("").await;
    query_log::log().clear();
    let (status, body) = fx.get("/api/dashboard/summary").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["virtual_mcp"]["total"], 20);
    let twenty_vmcps = query_log::log().settled_count("SELECT").await;

    assert_eq!(
        twenty_vmcps,
        one_vmcp,
        "20 VMCPs x 5 members must cost the same as 1 x 5: {:?}",
        query_log::log().sql()
    );
    assert!(
        one_vmcp <= 10,
        "GET /api/dashboard/summary ran {one_vmcp} statements: {:?}",
        query_log::log().sql()
    );
}

/// O5/N1+N2 measured: on the audit's representative 20 VMCPs x 5 members
/// shape, the polled summary issues a query count independent of VMCP
/// count. Before the N1/N3 fix the shape was `4 + 2E + sum(S)`, i.e. 144
/// statements for 20 enabled VMCPs with 5 members each; the fixed path
/// reads VMCPs, rules and servers in three indexed reads and then works
/// from memory.
///
/// The number is printed so the audit's O5 claim cites a command, not an
/// argument: `cargo test -p fmcp-server --test dashboard_routes
/// dashboard_query_count_is_constant -- --nocapture`.
#[tokio::test]
async fn dashboard_query_count_is_constant_in_vmcp_count() {
    let _serial = query_log::exclusive().await;
    let fx = test_state().await;

    // 5 disabled member servers: enabled=false keeps the supervisor from
    // dialling `127.0.0.1:1`, and `breakdown` only needs the record.
    let mut member_ids = Vec::new();
    for n in 0..5 {
        member_ids.push(add_disabled_server(&fx, &format!("member-{n}")).await);
    }

    // 20 enabled VMCPs, each attached to all 5 members.
    let vrepo = VirtualRepo::new(fx.state.store.pool().clone());
    for n in 0..20 {
        let rules: Vec<VmcpToolRule> = member_ids
            .iter()
            .map(|id| VmcpToolRule {
                server_id: id.clone(),
                account_id: None,
                tool_pattern: "*".into(),
                mode: RuleMode::Include,
            })
            .collect();
        vrepo
            .create_vmcp(
                &NewVmcp {
                    slug: format!("vmcp-{n}"),
                    name: format!("VMCP {n}"),
                    description: None,
                    enabled: true,
                },
                Some(&rules),
            )
            .await
            .unwrap();
    }

    // Seeding is done; drain the worker-thread events before counting.
    query_log::log().settled_count("").await;
    query_log::log().clear();

    let (status, body) = fx.get("/api/dashboard/summary").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["virtual_mcp"]["total"], 20);
    assert_eq!(body["virtual_mcp"]["upstreams"], 5);

    let total = query_log::log().settled_count("").await;
    println!("dashboard/summary on 20 VMCPs x 5 members: {total} statements");
    // 4 reads (servers, vmcp list, rules, keys) + today's event aggregate
    // and a handful of supervisor/status reads. The bound is what matters:
    // it must not grow with VMCP count, which the pre-fix `4 + 2E + sum(S)`
    // (= 144) would.
    assert!(
        total <= 20,
        "summary ran {total} statements on 20 VMCPs x 5 members; the pre-fix \
         shape was 4 + 2E + sum(S) = 144: {:?}",
        query_log::log().sql()
    );
}
