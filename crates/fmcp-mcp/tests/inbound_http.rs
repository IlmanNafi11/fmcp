//! Inbound MCP (plan 03 T17): Streamable HTTP union + per-slug, call
//! visibility (-32601), legacy SSE endpoint/message wire, SSE disconnect
//! cleanup (`sessions_active` → 0).
//!
//! Raw JSON-RPC over HTTP/SSE with `reqwest`; no UI. Upstreams are the
//! in-process echo fixture. The store is real (temp SQLite) because
//! `UpstreamManager` reads records through `ServerRepo` and grants/rules
//! live in `VirtualRepo` — same stack the server mounts.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use fmcp_auth::virtual_key::VirtualKeyAuth;
use fmcp_core::crypto::Crypto;
use fmcp_core::grants::{
    GrantMode as CoreMode, GrantTarget as CoreTarget, ResolvedGrant, ResolvedVmcpRule,
};
use fmcp_mcp::auth::{InMemoryBackend, OAuthFlow, PendingAuthRegistry};
use fmcp_mcp::fixture::spawn_echo_http;
use fmcp_mcp::fixture::test_support;
use fmcp_mcp::inbound::{
    InboundDeps, InboundHandler, ResolvedScope, SessionsActive, SlugScopeTarget, SseInbound,
    SseInboundDeps, streamable_service_reaping,
};
use fmcp_mcp::manager::{ServerRepo, UpstreamManager};
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};
use fmcp_store::r#virtual::{
    Grant, GrantMode, GrantTarget, NewKey, NewVmcp, RuleMode, VmcpToolRule,
};
use fmcp_store::{Account, AccountsRepo, NewAccount, Store};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const PROTO: &str = "2025-03-26";
const ACCEPT: &str = "application/json, text/event-stream";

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

/// Two echo upstreams + key granting only echo1 + VMCP `writing`
/// (include `echo` on echo1 only). Holds everything the tests need.
struct Fixture {
    _dir: tempfile::TempDir,
    _store: Store,
    manager: Arc<UpstreamManager<fmcp_store::McpServersRepo>>,
    vrepo: Arc<fmcp_store::VirtualRepo>,
    _echo1_id: String,
    _echo2_id: String,
    token: String,
    vmcp_id: String,
    ct: CancellationToken,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let crypto = Arc::new(Crypto::from_raw_key([7u8; 32]));
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    let pool = store.pool().clone();
    let registry = fmcp_store::McpServersRepo::new(pool.clone(), crypto.clone());
    let vrepo = Arc::new(fmcp_store::VirtualRepo::new(pool.clone()));

    let url1 = spawn_echo_http(CancellationToken::new(), None).await;
    let url2 = spawn_echo_http(CancellationToken::new(), None).await;
    let rec1 = record("id-echo1", "echo1", url1);
    let rec2 = record("id-echo2", "echo2", url2);
    registry.insert(&rec1).await.unwrap();
    registry.insert(&rec2).await.unwrap();

    let manager = Arc::new(test_support::upstream_manager(registry, crypto, oauth()));
    let ct = CancellationToken::new();
    manager.start_all(ct.clone()).await;
    wait_for_tools(&manager, &rec1.id).await;
    wait_for_tools(&manager, &rec2.id).await;

    let (key, token) = vrepo
        .create_key(&NewKey {
            name: "inbound-test".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    vrepo
        .set_grants(
            &key.id,
            &[Grant {
                target: GrantTarget::Server(rec1.id.clone()),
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
            &[
                VmcpToolRule {
                    server_id: rec1.id.clone(),
                    account_id: None,
                    tool_pattern: "echo".into(),
                    mode: RuleMode::Include,
                },
                VmcpToolRule {
                    server_id: rec2.id.clone(),
                    account_id: None,
                    tool_pattern: "*".into(),
                    mode: RuleMode::Include,
                },
            ],
        )
        .await
        .unwrap();

    Fixture {
        _dir: dir,
        _store: store,
        manager,
        vrepo,
        _echo1_id: rec1.id,
        _echo2_id: rec2.id,
        token,
        vmcp_id: vmcp.id,
        ct,
    }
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

async fn wait_for_account_tools<R: ServerRepo>(manager: &UpstreamManager<R>, account_id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if manager
            .tools_for_account(account_id)
            .is_some_and(|s| !s.tools.is_empty())
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "account tools never cached"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// One multi-account server (`multi`, primary + secondary) plus one
/// single-account server (`other`), all backed by echo upstreams.
async fn multi_account_fixture() -> (Fixture, Account, Account) {
    let dir = tempfile::tempdir().unwrap();
    let crypto = Arc::new(Crypto::from_raw_key([7u8; 32]));
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    let pool = store.pool().clone();
    let registry = fmcp_store::McpServersRepo::new(pool.clone(), crypto.clone());
    let vrepo = Arc::new(fmcp_store::VirtualRepo::new(pool.clone()));

    let url_multi = spawn_echo_http(CancellationToken::new(), None).await;
    let url_other = spawn_echo_http(CancellationToken::new(), None).await;
    let rec_multi = record("id-multi", "multi", url_multi);
    let rec_other = record("id-other", "other", url_other);
    registry.insert(&rec_multi).await.unwrap();
    registry.insert(&rec_other).await.unwrap();

    let accounts = AccountsRepo::new(pool.clone(), crypto.clone());
    let primary = accounts
        .list_for_server(&rec_multi.id)
        .await
        .unwrap()
        .into_iter()
        .next()
        .expect("primary account auto-created");
    accounts
        .insert(&NewAccount {
            server_id: rec_multi.id.clone(),
            name: "Personal".into(),
            email: None,
            enabled: true,
            auth_config: AuthConfig::default(),
            env: BTreeMap::new(),
        })
        .await
        .unwrap();
    let secondary = accounts
        .list_for_server(&rec_multi.id)
        .await
        .unwrap()
        .into_iter()
        .find(|a| a.id != primary.id)
        .expect("secondary account created");

    let manager = Arc::new(test_support::upstream_manager(registry, crypto, oauth()));
    let ct = CancellationToken::new();
    manager.start_all(ct.clone()).await;
    wait_for_account_tools(&manager, &primary.id).await;
    wait_for_account_tools(&manager, &secondary.id).await;
    wait_for_tools(&manager, &rec_other.id).await;

    let (key, token) = vrepo
        .create_key(&NewKey {
            name: "multi-account-test".into(),
            expires_at: None,
        })
        .await
        .unwrap();

    let fx = Fixture {
        _dir: dir,
        _store: store,
        manager,
        vrepo,
        _echo1_id: rec_multi.id,
        _echo2_id: rec_other.id,
        token,
        vmcp_id: String::new(),
        ct,
    };
    let _ = key;
    (fx, primary, secondary)
}

async fn open_session(client: &reqwest::Client, url: &str) -> String {
    let (status, sid, _) = post_rpc(client, url, &init_body(1), None).await;
    assert_eq!(status, 200, "initialize must succeed");
    let sid = sid.expect("initialize returns mcp-session-id");
    let (status, _, _) = post_rpc(
        client,
        url,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 202, "initialized notification accepted");
    sid
}

async fn call_on(
    client: &reqwest::Client,
    url: &str,
    sid: &str,
    id: u64,
    name: &str,
) -> Vec<Value> {
    let (status, _, datas) = post_rpc(
        client,
        url,
        &json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": name, "arguments": {"text": "hi"}}}),
        Some(sid),
    )
    .await;
    assert_eq!(status, 200, "call accepted: {datas:?}");
    datas
}

async fn list_on(client: &reqwest::Client, url: &str, sid: &str, id: u64) -> Vec<String> {
    let (status, _, datas) = post_rpc(
        client,
        url,
        &json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {}}),
        Some(sid),
    )
    .await;
    assert_eq!(status, 200, "list accepted: {datas:?}");
    tool_names(&datas)
}

fn deps(fx: &Fixture, scope: ResolvedScope) -> InboundDeps<fmcp_store::McpServersRepo> {
    InboundDeps {
        upstreams: fx.manager.clone(),
        scope,
        sessions_active: None,
        gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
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

/// Resolve the scope the way `fmcp-server` will: union grants from the key,
/// or per-slug rules + the key's grants for that VMCP.
async fn scope_for(fx: &Fixture, slug: Option<&str>) -> ResolvedScope {
    let auth = VirtualKeyAuth::new(fx.vrepo.clone());
    let key = auth.authenticate_key(&fx.token).await.unwrap();
    match slug {
        None => ResolvedScope::Union {
            grants: core_grants(key.grants),
            rules: Vec::new(),
        },
        Some(s) => {
            let vmcp = fx
                .vrepo
                .get_vmcp_by_slug(s)
                .await
                .unwrap()
                .expect("vmcp exists");
            let rules = fx.vrepo.tools_for_vmcp(&vmcp.id).await.unwrap();
            let stamped = core_rules(&vmcp.id, &vmcp.slug, rules);
            ResolvedScope::Slug {
                target: SlugScopeTarget::Vmcp(vmcp.id.clone()),
                grants: core_grants(key.grants),
                rules: stamped,
            }
        }
    }
}

/// Bind the union streamable service on an ephemeral port.
async fn spawn_streamable(fx: &Fixture, scope: ResolvedScope) -> String {
    let d = Arc::new(deps(fx, scope));
    let service = streamable_service_reaping(
        move || Ok(InboundHandler::new((*d).clone())),
        Arc::new(|_| {}),
    );
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ct = fx.ct.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    format!("http://{addr}/mcp")
}

fn init_body(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "initialize",
        "params": {
            "protocolVersion": PROTO,
            "capabilities": {},
            "clientInfo": {"name": "inbound-test", "version": "0"}
        }
    })
}

/// POST a JSON-RPC message; returns (status, session-id header, SSE data lines).
async fn post_rpc(
    client: &reqwest::Client,
    url: &str,
    body: &Value,
    session: Option<&str>,
) -> (u16, Option<String>, Vec<Value>) {
    let mut req = client
        .post(url)
        .header("content-type", "application/json")
        .header("accept", ACCEPT)
        .body(body.to_string());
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
    (status, sid, datas)
}

/// Full streamable handshake: initialize → capture session → initialized
/// notification → one request. Returns (session_id, response for `req`).
async fn rpc(client: &reqwest::Client, url: &str, req: &Value) -> (String, Vec<Value>) {
    let (status, sid, _) = post_rpc(client, url, &init_body(1), None).await;
    assert_eq!(status, 200, "initialize must succeed");
    let sid = sid.expect("initialize returns mcp-session-id");
    let (status, _, _) = post_rpc(
        client,
        url,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 202, "initialized notification accepted");
    let (status, _, datas) = post_rpc(client, url, req, Some(&sid)).await;
    assert_eq!(status, 200, "request accepted: {datas:?}");
    (sid, datas)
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

#[tokio::test]
async fn union_lists_only_granted_tools() {
    let fx = fixture().await;
    let scope = scope_for(&fx, None).await;
    let url = spawn_streamable(&fx, scope).await;
    let client = reqwest::Client::new();

    let (_sid, datas) = rpc(
        &client,
        &url,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
    )
    .await;
    let names = tool_names(&datas);
    assert_eq!(
        names,
        vec!["__echo1__echo".to_string()],
        "union list: {datas:?}"
    );

    // Granted call succeeds end to end.
    let (_sid, datas) = rpc(
        &client,
        &url,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "__echo1__echo", "arguments": {"text": "hi"}}}),
    )
    .await;
    let text = datas[0]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert_eq!(text, "hi", "call result: {datas:?}");
}

#[tokio::test]
async fn per_slug_lists_vmcp_tools() {
    let fx = fixture().await;
    let primary_1: String = sqlx::query_scalar(
        "SELECT id FROM mcp_server_accounts WHERE server_id = ? AND is_primary = 1",
    )
    .bind(&fx._echo1_id)
    .fetch_one(fx._store.pool())
    .await
    .unwrap();
    let primary_2: String = sqlx::query_scalar(
        "SELECT id FROM mcp_server_accounts WHERE server_id = ? AND is_primary = 1",
    )
    .bind(&fx._echo2_id)
    .fetch_one(fx._store.pool())
    .await
    .unwrap();
    // Key needs a VMCP grant on both member accounts to see the VMCP view per-slug.
    fx.vrepo
        .set_grants(
            &fx.vrepo
                .list_keys()
                .await
                .unwrap()
                .into_iter()
                .find(|k| k.name == "inbound-test")
                .unwrap()
                .id,
            &[
                Grant {
                    target: GrantTarget::Vmcp(fx.vmcp_id.clone()),
                    server_id: Some(fx._echo1_id.clone()),
                    account_id: Some(primary_1),
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
                Grant {
                    target: GrantTarget::Vmcp(fx.vmcp_id.clone()),
                    server_id: Some(fx._echo2_id.clone()),
                    account_id: Some(primary_2),
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
            ],
        )
        .await
        .unwrap();
    let scope = scope_for(&fx, Some("writing")).await;
    let url = spawn_streamable(&fx, scope).await;
    let client = reqwest::Client::new();

    let (_sid, datas) = rpc(
        &client,
        &url,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
    )
    .await;
    let names = tool_names(&datas);
    assert_eq!(
        names,
        vec![
            "__writing__echo1__echo".to_string(),
            "__writing__echo2__echo".to_string()
        ],
        "per-slug list: {datas:?}"
    );
}

/// H1: a streamable session that calls a tool registers a layer-2 token
/// in the manager's session table; closing the session (DELETE, the same
/// funnel a transport error uses) must purge it. Before the fix the only
/// remover was `InboundHandler::close()`, which streamable never calls.
#[tokio::test]
async fn streamable_session_close_deregisters_its_layer2_sessions() {
    let fx = fixture().await;
    let scope = scope_for(&fx, None).await;
    let url = spawn_streamable(&fx, scope).await;
    let client = reqwest::Client::new();
    let sessions = || fx.manager.debug_session_count("id-echo1");

    let (sid, datas) = rpc(
        &client,
        &url,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "__echo1__echo", "arguments": {"text": "hi"}}}),
    )
    .await;
    assert_eq!(datas[0]["result"]["content"][0]["text"], "hi", "{datas:?}");
    assert_eq!(sessions(), 1, "the call opened one layer-2 session");

    let res = client
        .delete(&url)
        .header("mcp-session-id", &sid)
        .header("accept", ACCEPT)
        .send()
        .await
        .expect("DELETE session");
    assert_eq!(res.status(), 202, "rmcp answers 202 on close");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while sessions() != 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "layer-2 session survived the streamable close: {} left",
            sessions()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn call_unlisted_tool_is_method_not_found() {
    let fx = fixture().await;
    let scope = scope_for(&fx, None).await;
    let url = spawn_streamable(&fx, scope).await;
    let client = reqwest::Client::new();

    let (_sid, datas) = rpc(
        &client,
        &url,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "__echo2__echo", "arguments": {"text": "hi"}}}),
    )
    .await;
    assert_eq!(
        datas[0]["error"]["code"], -32601,
        "unlisted call must be method-not-found: {datas:?}"
    );
    assert!(datas[0]["error"].get("data").is_none_or(|d| d.is_null()));
}

/// Read SSE events until one satisfies `pred` (or timeout).
async fn next_event(
    stream: &mut (impl futures_util::StreamExt<Item = reqwest::Result<bytes::Bytes>> + Unpin),
    buf: &mut String,
    pred: impl Fn(&str, &str) -> bool,
) -> Option<(String, String)> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        for (ev, data) in parse_events(buf) {
            if pred(&ev, &data) {
                return Some((ev, data));
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "SSE event never arrived; buffer={buf:?}"
        );
        match tokio::time::timeout(Duration::from_millis(500), stream.next()).await {
            Ok(Some(Ok(chunk))) => buf.push_str(&String::from_utf8_lossy(&chunk)),
            Ok(Some(Err(e))) => panic!("SSE stream error: {e}"),
            Ok(None) => return None,
            Err(_) => {}
        }
    }
}

fn parse_events(buf: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut ev = String::new();
    let mut data = String::new();
    for line in buf.lines() {
        if let Some(v) = line.strip_prefix("event:") {
            ev = v.trim().to_owned();
        } else if let Some(v) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(v.trim());
        } else if line.is_empty() && (!ev.is_empty() || !data.is_empty()) {
            out.push((std::mem::take(&mut ev), std::mem::take(&mut data)));
        }
    }
    out
}

#[tokio::test]
async fn sse_endpoint_event_then_message_works() {
    let fx = fixture().await;
    let scope = scope_for(&fx, None).await;
    let counter = SessionsActive::new();
    let inbound = SseInbound::new(
        SseInboundDeps {
            upstreams: fx.manager.clone(),
            scope,
            sessions_active: counter.clone(),
            gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
        },
        "/mcp",
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ct = fx.ct.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, inbound.router())
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{base}/mcp/sse"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let mut stream = Box::pin(resp.bytes_stream());
    let mut buf = String::new();
    let (_ev, endpoint) = next_event(&mut stream, &mut buf, |ev, _| ev == "endpoint")
        .await
        .expect("endpoint event");
    let endpoint = endpoint.trim().to_owned();
    assert!(
        endpoint.starts_with("/mcp/messages"),
        "endpoint: {endpoint}"
    );

    let post_url = format!("{base}{endpoint}");
    let r = client
        .post(&post_url)
        .header("content-type", "application/json")
        .body(init_body(1).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 202, "initialize POST accepted");

    let (_ev, data) = next_event(&mut stream, &mut buf, |ev, data| {
        ev == "message" && data.contains("\"initialize\"") || data.contains("protocolVersion")
    })
    .await
    .expect("initialize result on stream");
    let v: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(v["id"], 1);
    assert!(
        v["result"]["protocolVersion"].is_string(),
        "init result: {v}"
    );

    // Session shows active while connected.
    assert_eq!(counter.load(), 1, "one SSE session active");
    drop(stream);
    drop(client);

    // Disconnect closes the session promptly.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        if counter.load() == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "sessions_active never returned to 0"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// M2: a session ended by the server (not by the client hanging up)
/// must release the response body and the watcher task, not just the
/// session row. The watcher holds its own sender clone, so without the
/// abort the body never terminates and one task plus one response leak
/// per ended session.
#[tokio::test]
async fn sse_session_ended_server_side_leaves_nothing_behind() {
    let fx = fixture().await;
    let scope = scope_for(&fx, None).await;
    let counter = SessionsActive::new();
    let inbound = SseInbound::new(
        SseInboundDeps {
            upstreams: fx.manager.clone(),
            scope,
            sessions_active: counter.clone(),
            gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
        },
        "/mcp",
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ct = fx.ct.clone();
    // The router shares the inbound's state, so the test keeps the
    // handle and ends the session from the server side.
    let router = inbound.router();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{base}/mcp/sse"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let mut stream = Box::pin(resp.bytes_stream());
    let mut buf = String::new();
    let (_ev, endpoint) = next_event(&mut stream, &mut buf, |ev, _| ev == "endpoint")
        .await
        .expect("endpoint event");
    let session_id = endpoint
        .trim()
        .rsplit_once("sessionId=")
        .map(|(_, id)| id.to_owned())
        .unwrap_or_else(|| panic!("endpoint carries no sessionId: {endpoint}"));
    assert_eq!(counter.load(), 1, "one SSE session active");

    assert!(
        inbound.end_session(&session_id).await,
        "the server-side end must find the live session"
    );

    // The counter returns to 0: the transport loop ended and the
    // handler closed its relay.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while counter.load() != 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "sessions_active never returned to 0 after a server-side end"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // ... and the body terminates: the watcher no longer holds a
    // sender, so axum ends the response instead of keep-aliving it.
    let ended = tokio::time::timeout(
        Duration::from_secs(2),
        futures_util::StreamExt::next(&mut stream),
    )
    .await;
    assert!(
        matches!(ended, Ok(None)),
        "SSE body stayed open after a server-side end: {ended:?}"
    );
    // The POST path finds no session row either.
    let post = client
        .post(format!("{base}/mcp/messages?sessionId={session_id}"))
        .header("content-type", "application/json")
        .body(init_body(2).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(post.status().as_u16(), 404, "ended session must be gone");
}

#[tokio::test]
async fn owner_binding_roundtrip_and_unbind_cleanup() {
    // /ship test gap: the session-owner map must not leak bindings —
    // bind → owner visible → unbind → gone, and unbinding an unknown
    // session is a no-op (idempotent cleanup on session end).
    let fx = fixture().await;
    let scope = scope_for(&fx, None).await;
    let counter = SessionsActive::new();
    let inbound = SseInbound::new(
        SseInboundDeps {
            upstreams: fx.manager.clone(),
            scope,
            sessions_active: counter,
            gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
        },
        "/mcp",
    );

    assert_eq!(inbound.session_owner("sess-1").await, None);
    inbound.bind_session_owner("sess-1", "key-a").await;
    assert_eq!(
        inbound.session_owner("sess-1").await.as_deref(),
        Some("key-a")
    );
    // Re-bind replaces the owner (session id reuse stays single-owned).
    inbound.bind_session_owner("sess-1", "key-b").await;
    assert_eq!(
        inbound.session_owner("sess-1").await.as_deref(),
        Some("key-b")
    );
    inbound.unbind_session_owner("sess-1").await;
    assert_eq!(inbound.session_owner("sess-1").await, None);
    // Idempotent: second unbind and unknown-session unbind are no-ops.
    inbound.unbind_session_owner("sess-1").await;
    inbound.unbind_session_owner("never-existed").await;
    assert_eq!(inbound.session_owner("never-existed").await, None);
}

#[tokio::test]
async fn sse_disconnect_closes_session() {
    let fx = fixture().await;
    let scope = scope_for(&fx, None).await;
    let counter = SessionsActive::new();
    let inbound = SseInbound::new(
        SseInboundDeps {
            upstreams: fx.manager.clone(),
            scope,
            sessions_active: counter.clone(),
            gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
        },
        "/mcp",
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ct = fx.ct.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, inbound.router())
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{base}/mcp/sse"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let mut stream = Box::pin(resp.bytes_stream());
    let mut buf = String::new();
    let _ = next_event(&mut stream, &mut buf, |ev, _| ev == "endpoint")
        .await
        .expect("endpoint event");
    assert_eq!(counter.load(), 1);

    drop(stream);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        if counter.load() == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "sessions_active never returned to 0 after disconnect"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Repo whose `get` always fails: `visible()` must surface the DB error
/// (fail-closed), never degrade to an empty tool list.
struct FailingRepo;

impl ServerRepo for FailingRepo {
    async fn get(&self, _id: &str) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
        Err(fmcp_core::error::FmcpError::Config("db is down".into()))
    }

    async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
        Ok(vec![])
    }

    async fn secrets(
        &self,
        _rec: &McpServerRecord,
    ) -> Result<fmcp_mcp::connect::AuthSecrets, fmcp_core::error::FmcpError> {
        Ok(fmcp_mcp::connect::AuthSecrets::default())
    }
}

#[tokio::test]
async fn tools_list_db_error_fails_closed_not_empty() {
    // Manager over a failing repo + a scope granting one server: the
    // record lookup inside `visible()` errors, so tools/list must come
    // back as a JSON-RPC internal error — NOT a successful empty list
    // (which would silently hide every tool from the client).
    let manager = Arc::new(test_support::upstream_manager(
        FailingRepo,
        Arc::new(Crypto::from_raw_key([7u8; 32])),
        oauth(),
    ));
    let scope = ResolvedScope::Union {
        grants: vec![ResolvedGrant {
            target: CoreTarget::Server("id-echo1".into()),
            server_id: None,
            account_id: None,
            tool_pattern: None,
            mode: CoreMode::All,
        }],
        rules: Vec::new(),
    };
    let deps = InboundDeps {
        upstreams: manager.clone(),
        scope,
        sessions_active: None,
        gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
    };
    let d = Arc::new(deps);
    let service = streamable_service_reaping(
        move || Ok(InboundHandler::new((*d).clone())),
        Arc::new(|_| {}),
    );
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ct = CancellationToken::new();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    let url = format!("http://{addr}/mcp");
    let client = reqwest::Client::new();

    let (_sid, datas) = rpc(
        &client,
        &url,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
    )
    .await;
    assert_eq!(datas.len(), 1, "one JSON-RPC response expected: {datas:?}");
    let err = &datas[0]["error"];
    assert_eq!(
        err["code"], -32603,
        "internal error, not empty list: {datas:?}"
    );
    // The raw DB detail must not leak to the client.
    let msg = err["message"].as_str().unwrap_or_default();
    assert!(!msg.contains("db is down"), "DB detail leaked: {msg}");
    assert!(
        datas[0].get("result").is_none(),
        "no result field on a failed tools/list: {datas:?}"
    );
}

fn account_grant(server_id: &str, account_id: &str) -> ResolvedGrant {
    ResolvedGrant {
        target: CoreTarget::Server(server_id.to_owned()),
        server_id: None,
        account_id: Some(account_id.to_owned()),
        tool_pattern: None,
        mode: CoreMode::All,
    }
}

fn call_text(datas: &[Value]) -> &str {
    datas[0]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
}

#[tokio::test]
async fn account_grant_lists_and_calls_only_its_account() {
    let (fx, primary, secondary) = multi_account_fixture().await;
    let primary_name = format!("__multi__{}__echo", primary.handle);
    let secondary_name = format!("__multi__{}__echo", secondary.handle);
    let scope = ResolvedScope::Union {
        grants: vec![account_grant(&fx._echo1_id, &primary.id)],
        rules: Vec::new(),
    };
    let url = spawn_streamable(&fx, scope).await;
    let client = reqwest::Client::new();
    let sid = open_session(&client, &url).await;

    let names = list_on(&client, &url, &sid, 2).await;
    assert_eq!(
        names,
        vec![primary_name.clone()],
        "only granted account listed"
    );

    let datas = call_on(&client, &url, &sid, 3, &primary_name).await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.manager.debug_session_count(&fx._echo1_id), 1);

    let datas = call_on(&client, &url, &sid, 4, &secondary_name).await;
    assert_eq!(
        datas[0]["error"]["code"], -32601,
        "ungranted account must not be callable: {datas:?}"
    );

    let datas = call_on(&client, &url, &sid, 5, "__multi__echo").await;
    assert_eq!(
        call_text(&datas),
        "hi",
        "legacy alias calls granted primary"
    );
    assert_eq!(
        fx.manager.debug_session_count(&fx._echo1_id),
        1,
        "alias must reuse the primary account session"
    );

    // Granting only the secondary account hides the primary: the legacy
    // alias (which targets the primary) is not callable.
    let scope = ResolvedScope::Union {
        grants: vec![account_grant(&fx._echo1_id, &secondary.id)],
        rules: Vec::new(),
    };
    let url = spawn_streamable(&fx, scope).await;
    let sid = open_session(&client, &url).await;
    let names = list_on(&client, &url, &sid, 6).await;
    assert_eq!(names, vec![secondary_name.clone()]);
    let datas = call_on(&client, &url, &sid, 7, "__multi__echo").await;
    assert_eq!(datas[0]["error"]["code"], -32601, "{datas:?}");
    let datas = call_on(&client, &url, &sid, 8, &secondary_name).await;
    assert_eq!(call_text(&datas), "hi");
}

#[tokio::test]
async fn both_accounts_list_canonical_names_and_alias_routes_primary() {
    let (fx, primary, secondary) = multi_account_fixture().await;
    let primary_name = format!("__multi__{}__echo", primary.handle);
    let secondary_name = format!("__multi__{}__echo", secondary.handle);
    let scope = ResolvedScope::Union {
        grants: vec![
            account_grant(&fx._echo1_id, &primary.id),
            account_grant(&fx._echo1_id, &secondary.id),
        ],
        rules: Vec::new(),
    };
    let url = spawn_streamable(&fx, scope).await;
    let client = reqwest::Client::new();
    let sid = open_session(&client, &url).await;

    let mut names = list_on(&client, &url, &sid, 2).await;
    names.sort();
    let mut expected = vec![primary_name.clone(), secondary_name.clone()];
    expected.sort();
    assert_eq!(names, expected);
    assert!(!names.iter().any(|n| n == "__multi__echo"));

    // Alias opens the primary account's layer-2 session.
    let datas = call_on(&client, &url, &sid, 3, "__multi__echo").await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.manager.debug_session_count(&fx._echo1_id), 1);

    // Calling the secondary canonical name must open a second session;
    // if the alias had routed to the secondary it would have reused one.
    let datas = call_on(&client, &url, &sid, 4, &secondary_name).await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.manager.debug_session_count(&fx._echo1_id), 2);

    // Calling the primary canonical name reuses the alias's session.
    let datas = call_on(&client, &url, &sid, 5, &primary_name).await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.manager.debug_session_count(&fx._echo1_id), 2);
}

#[tokio::test]
async fn vmcp_serves_same_raw_tool_from_two_servers_and_alias_hits_first() {
    let fx = fixture().await;
    let rules = core_rules(
        &fx.vmcp_id,
        "writing",
        vec![
            VmcpToolRule {
                server_id: "id-echo1".into(),
                account_id: None,
                tool_pattern: "echo".into(),
                mode: RuleMode::Include,
            },
            VmcpToolRule {
                server_id: "id-echo2".into(),
                account_id: None,
                tool_pattern: "echo".into(),
                mode: RuleMode::Include,
            },
        ],
    );
    let scope = ResolvedScope::Slug {
        target: SlugScopeTarget::Vmcp(fx.vmcp_id.clone()),
        grants: vec![ResolvedGrant {
            target: CoreTarget::Vmcp(fx.vmcp_id.clone()),
            server_id: None,
            account_id: None,
            tool_pattern: None,
            mode: CoreMode::All,
        }],
        rules,
    };
    let url = spawn_streamable(&fx, scope).await;
    let client = reqwest::Client::new();
    let sid = open_session(&client, &url).await;

    let mut names = list_on(&client, &url, &sid, 2).await;
    names.sort();
    assert_eq!(
        names,
        vec![
            "__writing__echo1__echo".to_owned(),
            "__writing__echo2__echo".to_owned()
        ]
    );

    let datas = call_on(&client, &url, &sid, 3, "__writing__echo").await;
    assert_eq!(
        call_text(&datas),
        "hi",
        "legacy VMCP alias calls first server"
    );
    assert_eq!(fx.manager.debug_session_count("id-echo1"), 1);
    assert_eq!(fx.manager.debug_session_count("id-echo2"), 0);

    let datas = call_on(&client, &url, &sid, 4, "__writing__echo2__echo").await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.manager.debug_session_count("id-echo1"), 1);
    assert_eq!(fx.manager.debug_session_count("id-echo2"), 1);

    let datas = call_on(&client, &url, &sid, 5, "__writing__echo1__echo").await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.manager.debug_session_count("id-echo1"), 1);
}

#[tokio::test]
async fn server_slug_scope_serves_only_its_server_and_accounts() {
    let (fx, primary, secondary) = multi_account_fixture().await;
    let primary_name = format!("__multi__{}__echo", primary.handle);
    let secondary_name = format!("__multi__{}__echo", secondary.handle);
    let scope = ResolvedScope::Slug {
        target: SlugScopeTarget::Server(fx._echo1_id.clone()),
        grants: vec![
            account_grant(&fx._echo1_id, &primary.id),
            account_grant(&fx._echo1_id, &secondary.id),
            ResolvedGrant {
                target: CoreTarget::Server(fx._echo2_id.clone()),
                server_id: None,
                account_id: None,
                tool_pattern: None,
                mode: CoreMode::All,
            },
        ],
        rules: Vec::new(),
    };
    let url = spawn_streamable(&fx, scope).await;
    let client = reqwest::Client::new();
    let sid = open_session(&client, &url).await;

    let mut names = list_on(&client, &url, &sid, 2).await;
    names.sort();
    let mut expected = vec![primary_name.clone(), secondary_name.clone()];
    expected.sort();
    assert_eq!(names, expected, "only this server's accounts listed");
    assert!(!names.iter().any(|n| n.contains("other")));

    let datas = call_on(&client, &url, &sid, 3, &secondary_name).await;
    assert_eq!(call_text(&datas), "hi");
    let datas = call_on(&client, &url, &sid, 4, "__other__echo").await;
    assert_eq!(
        datas[0]["error"]["code"], -32601,
        "other server tool must not be callable on this slug: {datas:?}"
    );
}
