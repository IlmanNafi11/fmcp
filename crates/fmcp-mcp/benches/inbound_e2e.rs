//! Inbound e2e benchmark (measured-only; CONSTRAINTS.md).
//!
//! Full inbound Streamable HTTP path over real SQLite + virtual-key
//! auth: scope resolution, fingerprint view cache, matcher, and the
//! layer-2 call to an in-process echo upstream. Union route only —
//! the per-slug route is a different cost shape (deferred).
//!
//! Helpers are adapted from `tests/inbound_http.rs` (same stack the
//! server mounts). Mirrored from production `mount.rs`
//! (`union_middleware` + `union_rules`): virtual-key authentication
//! (`VirtualKeyAuth::authenticate_key`), store→core grant conversion,
//! and per-VMCP `union_rules` SQLite reads stamped as a per-request
//! `ResolvedScope` extension. The Host allowlist check is NOT
//! re-implemented: the bench binds loopback and sends a loopback
//! `Host`, so it is pass-through by construction. Omitted:
//! `SessionOwnerKey` stamping and `OwnerBinder` binding/checking —
//! single-key bench, owner check is pass-through by construction, and
//! those steps guard multi-key session ownership, not per-request
//! cost. `sessions_active` is omitted too (`None`): its atomic inc/dec
//! is negligible against a 43 ms loopback iteration. Drift from
//! `mount.rs` shows up as a `scope_resolution` number change. The
//! middleware fails loudly on a missing or malformed `Authorization`
//! header (production answers 401 there): a client bug must surface as
//! a failure, never as the happy path measured through a bench-local
//! token fallback.
//!
//! Matrix (12 criterion groups):
//! - mode (a) per-request scope resolution × {small, medium} ×
//!   {list_cache_hit, list_cache_miss, call_allowed, call_denied
//!   (medium) / call_unknown (small), scope_resolution}
//! - mode (b) initialize-time static scope × medium ×
//!   {list_cache_hit, call_allowed} (differential pair isolating
//!   middleware cost)
//!
//! Medium seed mirrors the `visible_tools` matcher bench's medium
//! shape exactly (normative): 6 upstreams × 40 tools, VMCP
//! `bench-vmcp` rules `*` include on svc-0/svc-2, `*` + `admin_*`
//! exclude on svc-1; grants direct `All` on svc-0/svc-1, scoped
//! `get_*` on svc-2, VMCP `All` + `Exclude admin_*`.
//!
//! Loopback honesty: rows recorded before 2026-12-21 carry the rmcp
//! transport noise of a Nagle-enabled listener (~40 ms delayed-ACK
//! stall on loopback); since then every listener sets TCP_NODELAY and
//! absolute numbers measure the forwarding path. Hit/miss ordering
//! remains noise-dominated; no wall-clock ordering assertion is made.
//!
//! Criterion config: sample_size(20), warm_up_time(1 s),
//! measurement_time(5 s) per group — HTTP loopback iterations are
//! slow (12 groups × ~11 s ≈ 2 min total).

use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use axum::serve::ListenerExt;
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use fmcp_auth::virtual_key::VirtualKeyAuth;
use fmcp_core::crypto::Crypto;
use fmcp_core::grants::{
    GrantMode as CoreMode, GrantTarget as CoreTarget, ResolvedGrant, ResolvedVmcpRule,
};
use fmcp_mcp::auth::{InMemoryBackend, OAuthFlow, PendingAuthRegistry};
use fmcp_mcp::fixture::{spawn_echo_http, spawn_echo_n_http, test_support};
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scale {
    Small,
    Medium,
}

// --- Helpers adapted from tests/inbound_http.rs (verbatim where noted) ---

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

/// Production `mount.rs` `union_rules` shape (NOT the test's slug-None
/// shortcut, which drops rules): authenticate, convert grants, then
/// per distinct granted VMCP read its rules from SQLite.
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

async fn bench_fixture(scale: Scale) -> BenchFixture {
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

    match scale {
        Scale::Small => {
            let url = spawn_echo_http(ct.clone(), None).await;
            let rec = record("id-svc-small", "svc-small", url);
            registry.insert(&rec).await.expect("insert svc-small");
            server_ids.push(rec.id);
        }
        Scale::Medium => {
            for n in 0..6 {
                let url = spawn_echo_n_http(ct.clone(), tool_names_for_medium()).await;
                let rec = record(&format!("id-svc-{n}"), &format!("svc-{n}"), url);
                registry.insert(&rec).await.expect("insert svc");
                server_ids.push(rec.id);
            }
        }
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

    match scale {
        Scale::Small => {
            vrepo
                .set_grants(
                    &key.id,
                    &[Grant {
                        target: GrantTarget::Server(server_ids[0].clone()),
                        server_id: None,
                        account_id: None,
                        tool_pattern: None,
                        mode: GrantMode::All,
                    }],
                )
                .await
                .expect("set_grants small");
        }
        Scale::Medium => {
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
        }
    }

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
/// `SessionOwnerKey`/`OwnerBinder` (header lists both). Resolves the
/// scope per request and stamps it into extensions. A missing or
/// malformed header panics instead of falling back to a bench-local
/// token: production answers 401 there, so silence would time the
/// happy path for a broken client.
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

/// Bind the union streamable service on an ephemeral port.
/// `mode_b_scope = Some(..)` → static initialize-time scope, no
/// per-request layer; `None` → mode (a) middleware + empty deps scope.
async fn spawn_inbound(fx: &BenchFixture, mode_b_scope: Option<ResolvedScope>) -> String {
    let mode_a = mode_b_scope.is_none();
    let scope = mode_b_scope.unwrap_or_else(|| ResolvedScope::Union {
        grants: Vec::new(),
        rules: Vec::new(),
    });
    let d = Arc::new(deps_for(fx, scope));
    let service = streamable_service_reaping(
        move || Ok(InboundHandler::new((*d).clone())),
        Arc::new(|_| {}),
    );
    let state = ScopeState {
        vrepo: fx.vrepo.clone(),
        auth: fx.auth.clone(),
    };
    let router = if mode_a {
        axum::Router::new().nest_service("/mcp", service).layer(
            axum::middleware::from_fn_with_state(state, union_scope_middleware),
        )
    } else {
        axum::Router::new().nest_service("/mcp", service)
    };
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
        // A wedged loopback connection must fail the bench in seconds,
        // not hang the manual job until the platform default timeout.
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
            "clientInfo": {"name": "inbound-bench", "version": "0"}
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

/// POST a JSON-RPC message; returns (status, session-id header, SSE data lines).
async fn post_rpc(
    client: &reqwest::Client,
    token: &str,
    url: &str,
    body: &Value,
    session: Option<&str>,
) -> (u16, Option<String>, Vec<Value>) {
    let mut req = client
        .post(url)
        .header("content-type", "application/json")
        .header("accept", ACCEPT)
        .header("authorization", format!("Bearer {token}"))
        .body(body.to_string());
    if let Some(s) = session {
        req = req.header("mcp-session-id", s);
    }
    let resp = req.send().await.expect("post_rpc send");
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
    (status, sid, datas)
}

/// Full streamable handshake (setup, untimed): initialize → session →
/// initialized notification. Returns the session id.
async fn handshake(client: &reqwest::Client, token: &str, url: &str) -> String {
    let (status, sid, _) = post_rpc(client, token, url, &init_body(1), None).await;
    assert_eq!(status, 200, "initialize must succeed");
    let sid = sid.expect("initialize returns mcp-session-id");
    let (status, _, _) = post_rpc(
        client,
        token,
        url,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 202, "initialized notification accepted");
    sid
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

fn has_error_code(datas: &[Value], code: i64) -> bool {
    datas
        .iter()
        .any(|d| d["error"]["code"].as_i64() == Some(code))
}

fn call_result_text(datas: &[Value]) -> Option<&str> {
    datas
        .iter()
        .find_map(|d| d["result"]["content"][0]["text"].as_str())
}

// Exposed names escape `_` → `_u_` (grants.rs `escape_name`): slugs
// without `_` stay literal; tool names `get_0` → `get_u_0`,
// `admin_reset_0` → `admin_u_reset_u_0`.
const MEDIUM_ALLOWED: &str = "__svc-0__get_u_0";
// `get_0` really exists upstream on svc-3, and no grant or VMCP rule
// targets svc-3 — so `-32601` proves the grant filter denied a tool
// that is there. A name absent from every upstream returns the same
// code with the filter broken (tautological assert).
const MEDIUM_DENIED: &str = "__svc-3__get_u_0";
/// Medium shape exposes 120 names: svc-0 and svc-1 fully (40 + 40) and
/// svc-2 through its scoped `get_*` grant (10) — 90 direct — plus the
/// VMCP view, which dedupes onto the same three slugs (40 + 40 + 40).
const MEDIUM_EXPOSED: usize = 120;
const SMALL_ALLOWED: &str = "__svc-small__echo";
/// Small shape: one upstream (`svc-small`) serving `echo` under an `All`
/// grant, exposed directly and again through the VMCP view — but the
/// fixture dedupes onto the same slug, so exactly one name is exposed.
const SMALL_EXPOSED: usize = 1;
// The small upstream serves exactly one tool (`echo`) under an `All`
// grant, so no existing-but-denied probe exists at this scale: this
// name measures the upstream-miss `-32601` path, NOT a grant denial
// (the medium pair above is the grant-denied probe). Named
// `call_unknown`, not `call_denied`, so the group label stays honest.
const SMALL_UNKNOWN: &str = "__svc-small__nonexistent";

fn inbound_e2e(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("bench runtime");

    let small_fx = runtime.block_on(bench_fixture(Scale::Small));
    let medium_fx = runtime.block_on(bench_fixture(Scale::Medium));
    let client = bench_client();

    let mode_a_small_url = runtime.block_on(spawn_inbound(&small_fx, None));
    let mode_a_medium_url = runtime.block_on(spawn_inbound(&medium_fx, None));
    let mode_b_scope = runtime.block_on(resolve_union_scope(
        &medium_fx.vrepo,
        &medium_fx.auth,
        &medium_fx.token,
    ));
    let mode_b_medium_url = runtime.block_on(spawn_inbound(&medium_fx, Some(mode_b_scope)));

    // Fail fast on a mis-seeded fixture before any timing: one warm
    // list per URL must expose tools, and the allowed/denied probes
    // must behave. (Per-iteration asserts below keep this honest.)
    {
        let sid = runtime.block_on(handshake(&client, &medium_fx.token, &mode_a_medium_url));
        let (_, _, datas) = runtime.block_on(post_rpc(
            &client,
            &medium_fx.token,
            &mode_a_medium_url,
            &list_body(2),
            Some(&sid),
        ));
        assert_eq!(
            tool_names(&datas).len(),
            MEDIUM_EXPOSED,
            "medium mode_a list exposes the full 120-name shape (a dropped \
             VMCP view or grant would still time green): {datas:?}"
        );
        let (_, _, datas) = runtime.block_on(post_rpc(
            &client,
            &medium_fx.token,
            &mode_a_medium_url,
            &call_body(3, MEDIUM_ALLOWED, "bench"),
            Some(&sid),
        ));
        assert_eq!(
            call_result_text(&datas),
            Some("bench"),
            "medium allowed call echoes: {datas:?}"
        );
        let (_, _, datas) = runtime.block_on(post_rpc(
            &client,
            &medium_fx.token,
            &mode_a_medium_url,
            &call_body(4, MEDIUM_DENIED, "bench"),
            Some(&sid),
        ));
        assert!(
            has_error_code(&datas, -32601),
            "medium denied call is -32601: {datas:?}"
        );
        // Pin the other two URLs' views too: mode_b's scope comes from
        // `resolve_union_scope`, so a scope that dropped VMCP rules
        // would expose the 90-name direct-only view and the mode_a/
        // mode_b differential would silently measure different views.
        let sid = runtime.block_on(handshake(&client, &small_fx.token, &mode_a_small_url));
        let (_, _, datas) = runtime.block_on(post_rpc(
            &client,
            &small_fx.token,
            &mode_a_small_url,
            &list_body(5),
            Some(&sid),
        ));
        assert_eq!(
            tool_names(&datas).len(),
            SMALL_EXPOSED,
            "small mode_a list exposes exactly {SMALL_EXPOSED} name: {datas:?}"
        );
        let sid = runtime.block_on(handshake(&client, &medium_fx.token, &mode_b_medium_url));
        let (_, _, datas) = runtime.block_on(post_rpc(
            &client,
            &medium_fx.token,
            &mode_b_medium_url,
            &list_body(6),
            Some(&sid),
        ));
        assert_eq!(
            tool_names(&datas).len(),
            MEDIUM_EXPOSED,
            "medium mode_b list exposes the full {MEDIUM_EXPOSED}-name shape \
             (a dropped VMCP rule would expose only the 90-name direct view): {datas:?}"
        );
    }

    let mut group = c.benchmark_group("inbound_e2e");
    group.sample_size(20);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(5));

    // --- mode_a/small ---
    group.bench_function("mode_a/small/list_cache_hit", |b| {
        let sid = runtime.block_on(handshake(&client, &small_fx.token, &mode_a_small_url));
        // Warm once so the first timed list is a fingerprint hit.
        let _ = runtime.block_on(post_rpc(
            &client,
            &small_fx.token,
            &mode_a_small_url,
            &list_body(2),
            Some(&sid),
        ));
        b.iter_batched(
            || (),
            |()| {
                let datas = runtime.block_on(async {
                    let (status, _, datas) = post_rpc(
                        &client,
                        &small_fx.token,
                        &mode_a_small_url,
                        &list_body(3),
                        Some(&sid),
                    )
                    .await;
                    assert_eq!(status, 200, "list_cache_hit status: {datas:?}");
                    datas
                });
                assert_eq!(
                    tool_names(&datas).len(),
                    SMALL_EXPOSED,
                    "hit list exposes the small view"
                );
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("mode_a/small/list_cache_miss", |b| {
        b.iter_batched(
            || runtime.block_on(handshake(&client, &small_fx.token, &mode_a_small_url)),
            |sid| {
                let datas = runtime.block_on(async {
                    let (status, _, datas) = post_rpc(
                        &client,
                        &small_fx.token,
                        &mode_a_small_url,
                        &list_body(3),
                        Some(&sid),
                    )
                    .await;
                    assert_eq!(status, 200, "list_cache_miss status: {datas:?}");
                    datas
                });
                assert_eq!(
                    tool_names(&datas).len(),
                    SMALL_EXPOSED,
                    "miss list exposes the small view"
                );
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("mode_a/small/call_allowed", |b| {
        let sid = runtime.block_on(handshake(&client, &small_fx.token, &mode_a_small_url));
        b.iter_batched(
            || (),
            |()| {
                let datas = runtime.block_on(async {
                    let (_, _, datas) = post_rpc(
                        &client,
                        &small_fx.token,
                        &mode_a_small_url,
                        &call_body(4, SMALL_ALLOWED, "bench"),
                        Some(&sid),
                    )
                    .await;
                    datas
                });
                assert_eq!(call_result_text(&datas), Some("bench"), "small call echoes");
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("mode_a/small/call_unknown", |b| {
        let sid = runtime.block_on(handshake(&client, &small_fx.token, &mode_a_small_url));
        b.iter_batched(
            || (),
            |()| {
                let datas = runtime.block_on(async {
                    let (_, _, datas) = post_rpc(
                        &client,
                        &small_fx.token,
                        &mode_a_small_url,
                        &call_body(5, SMALL_UNKNOWN, "bench"),
                        Some(&sid),
                    )
                    .await;
                    datas
                });
                assert!(
                    has_error_code(&datas, -32601),
                    "unknown tool is -32601: {datas:?}"
                );
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("mode_a/small/scope_resolution", |b| {
        b.iter_batched(
            || (),
            |()| {
                let scope = runtime.block_on(resolve_union_scope(
                    &small_fx.vrepo,
                    &small_fx.auth,
                    &small_fx.token,
                ));
                black_box(scope)
            },
            BatchSize::SmallInput,
        );
    });

    // --- mode_a/medium ---
    group.bench_function("mode_a/medium/list_cache_hit", |b| {
        let sid = runtime.block_on(handshake(&client, &medium_fx.token, &mode_a_medium_url));
        let _ = runtime.block_on(post_rpc(
            &client,
            &medium_fx.token,
            &mode_a_medium_url,
            &list_body(2),
            Some(&sid),
        ));
        b.iter_batched(
            || (),
            |()| {
                let datas = runtime.block_on(async {
                    let (status, _, datas) = post_rpc(
                        &client,
                        &medium_fx.token,
                        &mode_a_medium_url,
                        &list_body(3),
                        Some(&sid),
                    )
                    .await;
                    assert_eq!(status, 200, "list_cache_hit status: {datas:?}");
                    datas
                });
                assert_eq!(
                    tool_names(&datas).len(),
                    MEDIUM_EXPOSED,
                    "hit list exposes the full medium view"
                );
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("mode_a/medium/list_cache_miss", |b| {
        b.iter_batched(
            || runtime.block_on(handshake(&client, &medium_fx.token, &mode_a_medium_url)),
            |sid| {
                let datas = runtime.block_on(async {
                    let (status, _, datas) = post_rpc(
                        &client,
                        &medium_fx.token,
                        &mode_a_medium_url,
                        &list_body(3),
                        Some(&sid),
                    )
                    .await;
                    assert_eq!(status, 200, "list_cache_miss status: {datas:?}");
                    datas
                });
                assert_eq!(
                    tool_names(&datas).len(),
                    MEDIUM_EXPOSED,
                    "miss list exposes the full medium view"
                );
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("mode_a/medium/call_allowed", |b| {
        let sid = runtime.block_on(handshake(&client, &medium_fx.token, &mode_a_medium_url));
        b.iter_batched(
            || (),
            |()| {
                let datas = runtime.block_on(async {
                    let (_, _, datas) = post_rpc(
                        &client,
                        &medium_fx.token,
                        &mode_a_medium_url,
                        &call_body(4, MEDIUM_ALLOWED, "bench"),
                        Some(&sid),
                    )
                    .await;
                    datas
                });
                assert_eq!(
                    call_result_text(&datas),
                    Some("bench"),
                    "medium call echoes"
                );
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("mode_a/medium/call_denied", |b| {
        let sid = runtime.block_on(handshake(&client, &medium_fx.token, &mode_a_medium_url));
        b.iter_batched(
            || (),
            |()| {
                let datas = runtime.block_on(async {
                    let (_, _, datas) = post_rpc(
                        &client,
                        &medium_fx.token,
                        &mode_a_medium_url,
                        &call_body(5, MEDIUM_DENIED, "bench"),
                        Some(&sid),
                    )
                    .await;
                    datas
                });
                assert!(
                    has_error_code(&datas, -32601),
                    "denied is -32601: {datas:?}"
                );
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("mode_a/medium/scope_resolution", |b| {
        b.iter_batched(
            || (),
            |()| {
                let scope = runtime.block_on(resolve_union_scope(
                    &medium_fx.vrepo,
                    &medium_fx.auth,
                    &medium_fx.token,
                ));
                black_box(scope)
            },
            BatchSize::SmallInput,
        );
    });

    // --- mode_b/medium (differential pair) ---
    group.bench_function("mode_b/medium/list_cache_hit", |b| {
        let sid = runtime.block_on(handshake(&client, &medium_fx.token, &mode_b_medium_url));
        let _ = runtime.block_on(post_rpc(
            &client,
            &medium_fx.token,
            &mode_b_medium_url,
            &list_body(2),
            Some(&sid),
        ));
        b.iter_batched(
            || (),
            |()| {
                let datas = runtime.block_on(async {
                    let (status, _, datas) = post_rpc(
                        &client,
                        &medium_fx.token,
                        &mode_b_medium_url,
                        &list_body(3),
                        Some(&sid),
                    )
                    .await;
                    assert_eq!(status, 200, "mode_b list_cache_hit status: {datas:?}");
                    datas
                });
                assert_eq!(
                    tool_names(&datas).len(),
                    MEDIUM_EXPOSED,
                    "mode_b hit list exposes the full medium view"
                );
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("mode_b/medium/call_allowed", |b| {
        let sid = runtime.block_on(handshake(&client, &medium_fx.token, &mode_b_medium_url));
        b.iter_batched(
            || (),
            |()| {
                let datas = runtime.block_on(async {
                    let (_, _, datas) = post_rpc(
                        &client,
                        &medium_fx.token,
                        &mode_b_medium_url,
                        &call_body(4, MEDIUM_ALLOWED, "bench"),
                        Some(&sid),
                    )
                    .await;
                    datas
                });
                assert_eq!(
                    call_result_text(&datas),
                    Some("bench"),
                    "mode_b call echoes"
                );
                black_box(datas)
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();

    // Manual pass (plan step 4.6): criterion group means are not
    // reachable programmatically without parsing
    // estimates238.json, so time 20 iterations per scenario here and
    // print one line. It is *informational*: the hit/miss difference
    // is far below run-to-run spread (pre-2026-12-21 it measured
    // 45.124 ms hit vs 43.210 ms miss under the ~40 ms Nagle stall,
    // with the handshake excluded from both), so a wall-clock
    // ordering assert is a coin flip. The
    // asserted tripwire is structural instead — both paths must
    // expose the full 120-name medium view, which fails loudly if the
    // fresh-session path is silently degenerate (empty or partial
    // view) and the numbers describe nothing.
    let n = 20u64;
    let warm_sid = runtime.block_on(handshake(&client, &medium_fx.token, &mode_a_medium_url));
    let _ = runtime.block_on(post_rpc(
        &client,
        &medium_fx.token,
        &mode_a_medium_url,
        &list_body(2),
        Some(&warm_sid),
    ));
    // Capture each iteration's elapsed before the assert parses the
    // 120 names, mirroring the miss loop below — timing the assert
    // would bias hit upward against miss.
    let mut hit_total = Duration::ZERO;
    for i in 0..n {
        let started = std::time::Instant::now();
        let datas = runtime.block_on(async {
            let (_, _, datas) = post_rpc(
                &client,
                &medium_fx.token,
                &mode_a_medium_url,
                &list_body(100 + i),
                Some(&warm_sid),
            )
            .await;
            datas
        });
        hit_total += started.elapsed();
        assert_eq!(
            tool_names(&datas).len(),
            MEDIUM_EXPOSED,
            "ordering hit list exposes the full medium view"
        );
    }
    let hit_ms = hit_total.as_secs_f64() * 1000.0 / n as f64;

    // The fresh handshake per iteration is the *untimed* setup,
    // mirroring the criterion `list_cache_miss` `iter_batched` setup,
    // so both numbers describe a single timed `tools/list`.
    let mut miss_total = Duration::ZERO;
    for i in 0..n {
        let sid = runtime.block_on(handshake(&client, &medium_fx.token, &mode_a_medium_url));
        let started = std::time::Instant::now();
        let datas = runtime.block_on(async {
            let (_, _, datas) = post_rpc(
                &client,
                &medium_fx.token,
                &mode_a_medium_url,
                &list_body(200 + i),
                Some(&sid),
            )
            .await;
            datas
        });
        miss_total += started.elapsed();
        assert_eq!(
            tool_names(&datas).len(),
            MEDIUM_EXPOSED,
            "ordering miss list exposes the full medium view"
        );
    }
    let miss_ms = miss_total.as_secs_f64() * 1000.0 / n as f64;

    let t2 = std::time::Instant::now();
    for _ in 0..n {
        let scope = runtime.block_on(resolve_union_scope(
            &medium_fx.vrepo,
            &medium_fx.auth,
            &medium_fx.token,
        ));
        black_box(scope);
    }
    let scope_ms = t2.elapsed().as_secs_f64() * 1000.0 / n as f64;

    eprintln!(
        "[inbound_e2e] mode_a/medium list_cache_hit={hit_ms:.3}ms list_cache_miss={miss_ms:.3}ms scope_resolution={scope_ms:.3}ms (informational: hit/miss ordering is noise-dominated, see the comment above)"
    );
}

criterion_group! {
    name = benches;
    config = Criterion::default();
    targets = inbound_e2e
}
criterion_main!(benches);
