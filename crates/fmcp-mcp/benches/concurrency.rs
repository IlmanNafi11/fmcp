//! Concurrency harness benchmark (measured-only; CONSTRAINTS.md).
//!
//! Hand-rolled `main` (no criterion groups) driving 10/50/100
//! concurrent closed-loop clients against the mode-(a) inbound
//! stack (per-request union scope resolution, production
//! `mount.rs` shape) and reporting throughput plus per-op-kind
//! percentiles. Helpers are cloned from `inbound_e2e.rs` (the sync
//! criterion sibling) — bench targets cannot import each other and
//! a shared `tests/common` module is out of bounds by design, so
//! the duplication is deliberate; keep the two files in sync. The
//! medium seed mirrors `inbound_e2e.rs` / the `visible_tools`
//! matcher bench exactly (normative): 6 upstreams × 40 tools,
//! VMCP `bench-vmcp` rules + grants as seeded below.
//!
//! Per task: handshake, then one untimed warm-up list + call (so
//! the per-session view cache is warm before the clock starts —
//! a global warm-up would leave every task's first list cold),
//! then a timed closed-loop 1:1 list/call alternation until the
//! shared deadline. Errors are counted, never unwrapped, in the
//! loop; a >1% rate over *attempts* (successes + errors) prints a
//! stderr WARNING and continues (the number is the finding), so a run
//! whose handshakes all fail still warns instead of reporting a clean
//! empty sample. Duration via `FMCP_BENCH_SECS`
//! (default 10). Loopback honesty: rows recorded before 2026-12-21
//! carry the ~40 ms delayed-ACK transport noise of a Nagle-enabled
//! listener, as in `inbound_e2e.rs`; since then listeners set
//! TCP_NODELAY and the numbers measure the forwarding path.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use axum::serve::ListenerExt;
use fmcp_auth::virtual_key::VirtualKeyAuth;
use fmcp_core::crypto::Crypto;
use fmcp_core::grants::{
    GrantMode as CoreMode, GrantTarget as CoreTarget, ResolvedGrant, ResolvedVmcpRule,
};
use fmcp_mcp::auth::{InMemoryBackend, OAuthFlow, PendingAuthRegistry};
use fmcp_mcp::fixture::{spawn_echo_n_http, test_support};
use fmcp_mcp::inbound::{InboundDeps, InboundHandler, ResolvedScope, streamable_service_reaping};
use fmcp_mcp::manager::{ServerRepo, UpstreamManager};
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};
use fmcp_store::Store;
use fmcp_store::r#virtual::{
    Grant, GrantMode, GrantTarget, NewKey, NewVmcp, RuleMode, VmcpToolRule,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const PROTO: &str = "2025-03-26";
const ACCEPT: &str = "application/json, text/event-stream";
// Exposed name escapes `_` → `_u_` (grants.rs `escape_name`).
const MEDIUM_ALLOWED: &str = "__svc-0__get_u_0";
/// Medium shape exposes 120 names (mirror of `inbound_e2e.rs`):
/// svc-0/svc-1 fully plus svc-2 via its scoped `get_*` grant, deduped
/// with the VMCP view. Pinned by the preflight assert in `main`.
const MEDIUM_EXPOSED: usize = 120;

// --- Helpers cloned from inbound_e2e.rs (keep in sync) ---

fn record(id: &str, slug: &str, url: String) -> McpServerRecord {
    McpServerRecord {
        id: id.into(),
        slug: slug.into(),
        name: slug.into(),
        transport: Transport::StreamableHttp,
        url: Some(url),
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        auth_mode: AuthMode::None,
        auth_config: AuthConfig::default(),
        enabled: true,
        created_at: "2026-12-09T00:00:00Z".into(),
        updated_at: "2026-12-09T00:00:00Z".into(),
        verified_at: None,
    }
}

fn oauth() -> Arc<OAuthFlow> {
    Arc::new(test_support::oauth_flow(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        None,
    ))
}

async fn wait_for_tools<R: ServerRepo>(manager: &UpstreamManager<R>, server_id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if manager
            .tools(server_id)
            .is_some_and(|s| !s.tools.is_empty())
        {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "tools never cached");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn core_grants(grants: Vec<fmcp_store::r#virtual::Grant>) -> Vec<ResolvedGrant> {
    grants
        .into_iter()
        .map(|g| ResolvedGrant {
            target: match g.target {
                GrantTarget::Server(id) => CoreTarget::Server(id),
                GrantTarget::Vmcp(id) => CoreTarget::Vmcp(id),
            },
            server_id: g.server_id,
            account_id: None,
            tool_pattern: g.tool_pattern,
            mode: match g.mode {
                GrantMode::All => CoreMode::All,
                GrantMode::Include => CoreMode::Include,
                GrantMode::Exclude => CoreMode::Exclude,
            },
        })
        .collect()
}

fn core_rules(
    vmcp_id: &str,
    vmcp_slug: &str,
    rules: Vec<fmcp_store::r#virtual::VmcpToolRule>,
) -> Vec<ResolvedVmcpRule> {
    rules
        .into_iter()
        .map(|r| ResolvedVmcpRule {
            vmcp_id: vmcp_id.to_owned(),
            vmcp_slug: vmcp_slug.to_owned(),
            server_id: r.server_id,
            account_id: None,
            tool_pattern: Some(r.tool_pattern),
            mode: match r.mode {
                RuleMode::Include => CoreMode::Include,
                RuleMode::Exclude => CoreMode::Exclude,
            },
        })
        .collect()
}

/// Production `mount.rs` `union_rules` shape (NOT the test's
/// slug-None shortcut, which drops rules): authenticate, convert
/// grants, then per distinct granted VMCP read its rules from
/// SQLite.
async fn resolve_union_scope(
    vrepo: &fmcp_store::VirtualRepo,
    auth: &VirtualKeyAuth,
    token: &str,
) -> ResolvedScope {
    let key = auth.authenticate_key(token).await.expect("bench key");
    let mut rules = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for g in &key.grants {
        if let GrantTarget::Vmcp(vmcp_id) = &g.target {
            if seen.contains(vmcp_id) {
                continue;
            }
            seen.push(vmcp_id.clone());
            if let Some(vmcp) = vrepo.get_vmcp(vmcp_id).await.expect("get_vmcp") {
                let vmcp_rules = vrepo.tools_for_vmcp(vmcp_id).await.expect("tools_for_vmcp");
                rules.extend(core_rules(&vmcp.id, &vmcp.slug, vmcp_rules));
            }
        }
    }
    ResolvedScope::Union {
        grants: core_grants(key.grants),
        rules,
    }
}

struct BenchFixture {
    _dir: tempfile::TempDir,
    _store: Store,
    manager: Arc<UpstreamManager<fmcp_store::McpServersRepo>>,
    vrepo: Arc<fmcp_store::VirtualRepo>,
    auth: Arc<VirtualKeyAuth>,
    token: String,
    ct: CancellationToken,
}

fn tool_names_for_medium() -> Vec<String> {
    (0..40)
        .map(|i| match i % 4 {
            0 => format!("get_{i}"),
            1 => format!("list_{i}"),
            2 => format!("admin_reset_{i}"),
            _ => format!("create_{i}"),
        })
        .collect()
}

/// Medium seed only (normative mirror of `inbound_e2e.rs`).
async fn bench_fixture() -> BenchFixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let crypto = Arc::new(Crypto::from_raw_key([7u8; 32]));
    let store = Store::open(&dir.path().join("fmcp.sqlite"))
        .await
        .expect("store");
    let pool = store.pool().clone();
    let registry = fmcp_store::McpServersRepo::new(pool.clone(), crypto.clone());
    let vrepo = Arc::new(fmcp_store::VirtualRepo::new(pool.clone()));

    let ct = CancellationToken::new();
    let mut server_ids: Vec<String> = Vec::new();
    for n in 0..6 {
        let url = spawn_echo_n_http(ct.clone(), tool_names_for_medium()).await;
        let rec = record(&format!("id-svc-{n}"), &format!("svc-{n}"), url);
        registry.insert(&rec).await.expect("insert svc");
        server_ids.push(rec.id);
    }

    let manager = Arc::new(test_support::upstream_manager(registry, crypto, oauth()));
    manager.start_all(ct.clone()).await;
    for id in &server_ids {
        wait_for_tools(&manager, id).await;
    }

    let (key, token) = vrepo
        .create_key(&NewKey {
            name: "bench-key".into(),
            expires_at: None,
        })
        .await
        .expect("create_key");

    let vmcp = vrepo
        .create_vmcp(
            &NewVmcp {
                slug: "bench-vmcp".into(),
                name: "Bench VMCP".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .expect("create_vmcp");
    // Store has no `All` rule mode; include-all is `*` Include.
    vrepo
        .set_vmcp_tools(
            &vmcp.id,
            &[
                VmcpToolRule {
                    server_id: server_ids[0].clone(),
                    account_id: None,
                    tool_pattern: "*".into(),
                    mode: RuleMode::Include,
                },
                VmcpToolRule {
                    server_id: server_ids[1].clone(),
                    account_id: None,
                    tool_pattern: "*".into(),
                    mode: RuleMode::Include,
                },
                VmcpToolRule {
                    server_id: server_ids[1].clone(),
                    account_id: None,
                    tool_pattern: "admin_*".into(),
                    mode: RuleMode::Exclude,
                },
                VmcpToolRule {
                    server_id: server_ids[2].clone(),
                    account_id: None,
                    tool_pattern: "*".into(),
                    mode: RuleMode::Include,
                },
            ],
        )
        .await
        .expect("set_vmcp_tools");
    vrepo
        .set_grants(
            &key.id,
            &[
                Grant {
                    target: GrantTarget::Server(server_ids[0].clone()),
                    server_id: None,
                    account_id: None,
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
                Grant {
                    target: GrantTarget::Server(server_ids[1].clone()),
                    server_id: None,
                    account_id: None,
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
                Grant {
                    target: GrantTarget::Server(server_ids[2].clone()),
                    server_id: Some(server_ids[2].clone()),
                    account_id: None,
                    tool_pattern: Some("get_*".into()),
                    mode: GrantMode::Include,
                },
                Grant {
                    target: GrantTarget::Vmcp(vmcp.id.clone()),
                    server_id: None,
                    account_id: None,
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
                Grant {
                    target: GrantTarget::Vmcp(vmcp.id.clone()),
                    server_id: None,
                    account_id: None,
                    tool_pattern: Some("admin_*".into()),
                    mode: GrantMode::Exclude,
                },
            ],
        )
        .await
        .expect("set_grants medium");

    let auth = Arc::new(VirtualKeyAuth::new(vrepo.clone()));
    BenchFixture {
        _dir: dir,
        _store: store,
        manager,
        vrepo,
        auth,
        token,
        ct,
    }
}

fn deps_for(fx: &BenchFixture, scope: ResolvedScope) -> InboundDeps<fmcp_store::McpServersRepo> {
    InboundDeps {
        upstreams: fx.manager.clone(),
        scope,
        sessions_active: None,
        gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
    }
}

#[derive(Clone)]
struct ScopeState {
    vrepo: Arc<fmcp_store::VirtualRepo>,
    auth: Arc<VirtualKeyAuth>,
}

/// Mode (a) middleware: thin `mount.rs` `union_middleware` minus
/// `SessionOwnerKey`/`OwnerBinder` (see `inbound_e2e.rs` header). A
/// missing or malformed header panics instead of falling back to a
/// bench-local token (production answers 401 there).
async fn union_scope_middleware(
    State(state): State<ScopeState>,
    mut req: Request,
    next: Next,
) -> Response {
    let token = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_owned)
        .expect("bench client always sends Authorization");
    let scope = resolve_union_scope(&state.vrepo, &state.auth, &token).await;
    req.extensions_mut().insert(scope);
    next.run(req).await
}

/// Bind the mode-(a) union streamable service on an ephemeral
/// port (per-request scope middleware over an empty deps scope).
async fn spawn_inbound_mode_a(fx: &BenchFixture) -> String {
    let deps = Arc::new(deps_for(
        fx,
        ResolvedScope::Union {
            grants: Vec::new(),
            rules: Vec::new(),
        },
    ));
    let service = streamable_service_reaping(
        move || Ok(InboundHandler::new((*deps).clone())),
        Arc::new(|_| {}),
    );
    let state = ScopeState {
        vrepo: fx.vrepo.clone(),
        auth: fx.auth.clone(),
    };
    let router = axum::Router::new().nest_service("/mcp", service).layer(
        axum::middleware::from_fn_with_state(state, union_scope_middleware),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    // Match production main.rs: TCP_NODELAY on accepted connections, so
    // the measured trip is the forwarding path, not a Nagle stall.
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    let ct = fx.ct.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    format!("http://{addr}/mcp")
}

fn bench_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(64)
        // A wedged loopback connection must fail its task in seconds,
        // not hang the closed loop past the shared deadline forever.
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .build()
        .expect("bench client")
}

fn init_body(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "initialize",
        "params": {
            "protocolVersion": PROTO,
            "capabilities": {},
            "clientInfo": {"name": "concurrency-bench", "version": "0"}
        }
    })
}

fn list_body(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {}})
}

fn call_body(id: u64, name: &str, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": {"text": text}}})
}

/// POST a JSON-RPC message; returns (status, session-id header,
/// SSE data lines). Unlike the criterion sibling this returns
/// `Err` on transport failure instead of panicking — the load
/// loop counts errors, it does not abort on them.
async fn post_rpc(
    client: &reqwest::Client,
    token: &str,
    url: &str,
    body: &Value,
    session: Option<&str>,
) -> Result<(u16, Option<String>, Vec<Value>), reqwest::Error> {
    let mut req = client
        .post(url)
        .header("content-type", "application/json")
        .header("accept", ACCEPT)
        .header("authorization", format!("Bearer {token}"))
        .body(body.to_string());
    if let Some(s) = session {
        req = req.header("mcp-session-id", s);
    }
    let resp = req.send().await?;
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
    Ok((status, sid, datas))
}

/// Full streamable handshake (setup, untimed). `Err` propagates
/// so the caller can count it instead of panicking mid-task.
async fn handshake(
    client: &reqwest::Client,
    token: &str,
    url: &str,
) -> Result<String, HandshakeFailed> {
    let (status, sid, _) = post_rpc(client, token, url, &init_body(1), None).await?;
    if status != 200 {
        return Err(HandshakeFailed);
    }
    let sid = sid.ok_or(HandshakeFailed)?;
    let (status, _, _) = post_rpc(
        client,
        token,
        url,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await?;
    if status != 202 {
        return Err(HandshakeFailed);
    }
    Ok(sid)
}

/// Load tasks only count handshake failures; the detail is not
/// inspected, so the error carries no payload.
struct HandshakeFailed;

impl From<reqwest::Error> for HandshakeFailed {
    fn from(_: reqwest::Error) -> Self {
        Self
    }
}

fn tool_names(datas: &[Value]) -> Vec<String> {
    let mut names = Vec::new();
    for d in datas {
        if let Some(tools) = d["result"]["tools"].as_array() {
            for t in tools {
                if let Some(n) = t["name"].as_str() {
                    names.push(n.to_owned());
                }
            }
        }
    }
    names
}

fn call_result_text(datas: &[Value]) -> Option<&str> {
    datas
        .iter()
        .find_map(|d| d["result"]["content"][0]["text"].as_str())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpKind {
    List,
    Call,
}

/// Same formula as `proxy_overhead`'s paired pass:
/// `idx = ((p/100) * (len-1)).round()`, clamped.
fn percentile(sorted: &[Duration], pct: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let idx = ((pct / 100.0) * (sorted.len() as f64 - 1.0)).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn secs_from_env() -> u64 {
    std::env::var("FMCP_BENCH_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|s| (1..=300).contains(s))
        .unwrap_or(10)
}

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let secs = secs_from_env();
    let fx = bench_fixture().await;
    let url = spawn_inbound_mode_a(&fx).await;
    let client = bench_client();

    // Preflight (untimed): the medium seed must expose the full
    // 120-name view before any level runs — a seed that lost the
    // VMCP would otherwise measure a degenerate view green. This
    // mirrors `inbound_e2e.rs`'s pre-flight pin.
    let sid = match handshake(&client, &fx.token, &url).await {
        Ok(sid) => sid,
        Err(_) => panic!("concurrency preflight handshake failed"),
    };
    let (_, _, datas) = match post_rpc(&client, &fx.token, &url, &list_body(2), Some(&sid)).await {
        Ok(triple) => triple,
        Err(_) => panic!("concurrency preflight list failed"),
    };
    assert_eq!(
        tool_names(&datas).len(),
        MEDIUM_EXPOSED,
        "concurrency preflight: medium seed must expose {MEDIUM_EXPOSED} names"
    );

    for &level in &[10usize, 50, 100] {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut handles = Vec::with_capacity(level);
        for _ in 0..level {
            let client = client.clone();
            let url = url.clone();
            let token = fx.token.clone();
            handles.push(tokio::spawn(async move {
                let mut latencies: Vec<(OpKind, Duration)> = Vec::new();
                let mut errors: u64 = 0;
                let sid = match handshake(&client, &token, &url).await {
                    Ok(sid) => sid,
                    Err(_) => return (latencies, 1),
                };
                // Untimed per-task warm-up: one list + one call so
                // this session's view cache is warm before the clock.
                // Warm-up outcomes never enter the timed error rate:
                // failures here are not attempts, and counting them
                // would spuriously warn on a run whose timed loop is
                // clean (the loop re-checks the same paths and will
                // count real failures itself).
                match post_rpc(&client, &token, &url, &list_body(2), Some(&sid)).await {
                    Ok((200, _, datas)) if tool_names(&datas).len() == MEDIUM_EXPOSED => {}
                    _ => {}
                }
                match post_rpc(
                    &client,
                    &token,
                    &url,
                    &call_body(3, MEDIUM_ALLOWED, "bench"),
                    Some(&sid),
                )
                .await
                {
                    Ok((200, _, datas)) if call_result_text(&datas) == Some("bench") => {}
                    _ => {}
                }
                let mut id: u64 = 4;
                let mut call_turn = false;
                while Instant::now() < deadline {
                    let (kind, body) = if call_turn {
                        (OpKind::Call, call_body(id, MEDIUM_ALLOWED, "bench"))
                    } else {
                        (OpKind::List, list_body(id))
                    };
                    call_turn = !call_turn;
                    id += 1;
                    let started = Instant::now();
                    match post_rpc(&client, &token, &url, &body, Some(&sid)).await {
                        Ok((200, _, datas)) => {
                            // Capture the clock before parsing so client-side
                            // JSON walking never lands inside the latency.
                            let elapsed = started.elapsed();
                            let ok = match kind {
                                OpKind::List => tool_names(&datas).len() == MEDIUM_EXPOSED,
                                OpKind::Call => call_result_text(&datas) == Some("bench"),
                            };
                            if ok {
                                latencies.push((kind, elapsed));
                            } else {
                                errors += 1;
                            }
                        }
                        _ => errors += 1,
                    }
                }
                (latencies, errors)
            }));
        }

        let mut list: Vec<Duration> = Vec::new();
        let mut call: Vec<Duration> = Vec::new();
        let mut errors: u64 = 0;
        for h in handles {
            let (latencies, task_errors) = h.await.expect("load task");
            errors += task_errors;
            for (kind, d) in latencies {
                match kind {
                    OpKind::List => list.push(d),
                    OpKind::Call => call.push(d),
                }
            }
        }
        list.sort();
        call.sort();
        let ops = (list.len() + call.len()) as u64;
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        // An empty sample set (every op of that kind errored) prints
        // `n/a`, never `0.000ms` — `percentile`'s ZERO fallback would
        // otherwise read as a plausible measurement.
        let fmt_pct = |v: &[Duration], p: f64| -> String {
            if v.is_empty() {
                "n/a".to_string()
            } else {
                format!("{:.3}", ms(percentile(v, p)))
            }
        };
        println!(
            "level={level} secs={secs} ops={} errors={errors} \
             list_p50={}ms list_p95={}ms list_p99={}ms \
             call_p50={}ms call_p95={}ms call_p99={}ms",
            ops,
            fmt_pct(&list, 50.0),
            fmt_pct(&list, 95.0),
            fmt_pct(&list, 99.0),
            fmt_pct(&call, 50.0),
            fmt_pct(&call, 95.0),
            fmt_pct(&call, 99.0),
        );
        // Denominator is attempts, not successes: gating on `ops > 0`
        // let a run that failed every handshake print `ops=0` and exit
        // 0 without a warning.
        let attempts = ops + errors;
        if attempts > 0 && (errors as f64 / attempts as f64) > 0.01 {
            eprintln!(
                "WARNING: error rate {:.2}% exceeds 1% at level={level} \
                 (errors={errors} ops={ops} attempts={attempts})",
                errors as f64 * 100.0 / attempts as f64
            );
        }
    }

    fx.ct.cancel();
    drop(fx);
}
