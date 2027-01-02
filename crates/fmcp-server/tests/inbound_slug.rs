//! `/mcp/{slug}` routing (U2): one slug resolves through `endpoint_slugs`
//! to exactly one target, whose tools alone the endpoint serves.
//!
//! Real router on a real socket (virtual-key middleware, registry lookup,
//! grant check, scope narrowing) against real in-process upstreams: an
//! echo server over Streamable HTTP, over legacy SSE, and over STDIO.
//! A server slug and a VMCP slug are both driven, plus the failure paths
//! that must stay indistinguishable to a caller.

use std::sync::Arc;
use std::time::Duration;

use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_core::grants::escape_name;
use fmcp_mcp::fixture::{echo_stdio_bin, spawn_echo_http, spawn_echo_n_http, spawn_echo_sse};
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::r#virtual::{
    Grant, GrantMode, GrantTarget, NewKey, NewVmcp, RuleMode, VirtualRepo, VmcpToolRule,
};
use fmcp_store::{Account, NewAccount, Store};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const PROTO: &str = "2025-03-26";
const ACCEPT: &str = "application/json, text/event-stream";

struct Fx {
    _dir: tempfile::TempDir,
    base: String,
    state: fmcp_server::AppState,
    /// Key holding a direct grant on every server slug plus the VMCP grant.
    token_all: String,
    /// Key holding a direct grant on `http-echo` only.
    token_http: String,
}

async fn fixture() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto.clone())
        .store(store)
        .build()
        .unwrap();

    let ct = CancellationToken::new();
    let http_url = spawn_echo_http(ct.clone(), None).await;
    let sse_url = spawn_echo_sse(ct.clone()).await;
    let registry = state.mcp_servers_repo();
    let now = "2026-12-23T00:00:00Z".to_string();
    let servers = [
        (
            "srv-http",
            "http-echo",
            Transport::StreamableHttp,
            Some(http_url),
        ),
        ("srv-sse", "sse-echo", Transport::Sse, Some(sse_url)),
        (
            "srv-stdio",
            "stdio-echo",
            Transport::Stdio,
            Some(echo_stdio_bin()),
        ),
    ];
    for (id, slug, transport, endpoint) in servers {
        let stdio = transport == Transport::Stdio;
        registry
            .insert(&McpServerRecord {
                id: id.into(),
                slug: slug.into(),
                name: slug.into(),
                transport,
                url: if stdio { None } else { endpoint.clone() },
                command: if stdio { endpoint } else { None },
                args: vec![],
                env: Default::default(),
                auth_mode: AuthMode::None,
                auth_config: AuthConfig::default(),
                enabled: true,
                created_at: now.clone(),
                updated_at: now.clone(),
                verified_at: None,
            })
            .await
            .unwrap();
    }
    state.upstreams.start_all(ct.clone()).await;

    // Every server must have cached its tool before routing is asserted:
    // the slug view reads the layer-1 snapshot.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let all_ready = ["srv-http", "srv-sse", "srv-stdio"].iter().all(|id| {
            state
                .upstreams
                .tools(id)
                .is_some_and(|s| !s.tools.is_empty())
        });
        if all_ready {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "upstream tools never cached"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let vrepo = VirtualRepo::new(state.store.pool().clone());
    let http_primary = state
        .accounts_repo()
        .primary_for_server("srv-http")
        .await
        .unwrap()
        .unwrap()
        .id;
    let direct = |id: &str| Grant {
        target: GrantTarget::Server(id.into()),
        server_id: None,
        account_id: None,
        tool_pattern: None,
        mode: GrantMode::All,
    };
    let (key_all, token_all) = vrepo
        .create_key(&NewKey {
            name: "all".into(),
            expires_at: None,
        })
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
                server_id: "srv-http".into(),
                account_id: None,
                tool_pattern: "echo".into(),
                mode: RuleMode::Include,
            }],
        )
        .await
        .unwrap();
    vrepo
        .set_grants(
            &key_all.id,
            &[
                direct("srv-http"),
                direct("srv-sse"),
                direct("srv-stdio"),
                Grant {
                    target: GrantTarget::Vmcp(vmcp.id.clone()),
                    server_id: Some("srv-http".into()),
                    account_id: Some(http_primary),
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
            ],
        )
        .await
        .unwrap();

    let (key_http, token_http) = vrepo
        .create_key(&NewKey {
            name: "http-only".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    vrepo
        .set_grants(&key_http.id, &[direct("srv-http")])
        .await
        .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });

    Fx {
        _dir: dir,
        base: format!("http://{addr}"),
        state,
        token_all,
        token_http,
    }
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

fn init_body() -> Value {
    json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": PROTO, "capabilities": {},
            "clientInfo": {"name": "slug-test", "version": "0"}
        }
    })
}

/// Initialize and list tools on one slug endpoint; returns the tool names.
async fn list_tools(client: &reqwest::Client, base: &str, slug: &str, token: &str) -> Vec<String> {
    let url = format!("{base}/mcp/{slug}");
    let (status, sid, _, text) = post_rpc(client, &url, Some(token), &init_body(), None).await;
    assert_eq!(status, 200, "{slug} initialize: {text}");
    let sid = sid.expect("session id");
    let _ = post_rpc(
        client,
        &url,
        Some(token),
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    let (status, _, datas, text) = post_rpc(
        client,
        &url,
        Some(token),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 200, "{slug} tools/list: {text}");
    datas[0]["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("{slug} tools array missing: {text}"))
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn server_slug_serves_only_that_server_for_every_upstream_transport() {
    let fx = fixture().await;
    let client = reqwest::Client::new();
    for (slug, tool) in [
        ("http-echo", "__http-echo__echo"),
        ("sse-echo", "__sse-echo__echo"),
        ("stdio-echo", "__stdio-echo__echo"),
    ] {
        let names = list_tools(&client, &fx.base, slug, &fx.token_all).await;
        assert_eq!(
            names,
            vec![tool.to_string()],
            "{slug} must serve only its own tool, got {names:?}"
        );
    }
    // The union endpoint still serves every granted tool.
    let url = format!("{}/mcp", fx.base);
    let (status, sid, _, _) =
        post_rpc(&client, &url, Some(&fx.token_all), &init_body(), None).await;
    assert_eq!(status, 200);
    let sid = sid.expect("session id");
    let _ = post_rpc(
        &client,
        &url,
        Some(&fx.token_all),
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    let (_, _, datas, _) = post_rpc(
        &client,
        &url,
        Some(&fx.token_all),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        Some(&sid),
    )
    .await;
    let mut names: Vec<String> = datas[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            "__http-echo__echo".to_string(),
            "__sse-echo__echo".to_string(),
            "__stdio-echo__echo".to_string(),
            "__writing__http-echo__echo".to_string(),
        ],
        "union view must stay unchanged"
    );
}

#[tokio::test]
async fn vmcp_slug_serves_only_the_vmcp_view() {
    let fx = fixture().await;
    let client = reqwest::Client::new();
    let names = list_tools(&client, &fx.base, "writing", &fx.token_all).await;
    assert_eq!(
        names,
        vec!["__writing__http-echo__echo".to_string()],
        "vmcp slug must serve the composed view only"
    );
}

async fn union_tools(fx: &Fx, client: &reqwest::Client) -> Vec<String> {
    let url = format!("{}/mcp", fx.base);
    let (status, sid, _, _) = post_rpc(client, &url, Some(&fx.token_all), &init_body(), None).await;
    assert_eq!(status, 200);
    let sid = sid.expect("session id");
    let _ = post_rpc(
        client,
        &url,
        Some(&fx.token_all),
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    let (_, _, datas, _) = post_rpc(
        client,
        &url,
        Some(&fx.token_all),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        Some(&sid),
    )
    .await;
    let mut names: Vec<String> = datas[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    names.sort();
    names
}

/// Disabled VMCP (contracts §15, ADR-006): `/mcp/{slug}` answers the same
/// generic 403 as an unknown slug, `/mcp` union omits its tools and keeps
/// the other granted targets, and the slug stays owned while disabled.
/// Re-enabling restores both endpoints without re-granting.
#[tokio::test]
async fn disabled_vmcp_is_forbidden_on_slug_and_omitted_from_union() {
    let fx = fixture().await;
    let client = reqwest::Client::new();
    let vrepo = VirtualRepo::new(fx.state.store.pool().clone());
    let vmcp = vrepo
        .get_vmcp_by_slug("writing")
        .await
        .unwrap()
        .expect("fixture VMCP exists");

    // Baseline: enabled VMCP serves its slug and appears in the union.
    assert_eq!(
        list_tools(&client, &fx.base, "writing", &fx.token_all).await,
        vec!["__writing__http-echo__echo".to_string()]
    );
    assert!(
        union_tools(&fx, &client)
            .await
            .contains(&"__writing__http-echo__echo".to_string())
    );

    vrepo.set_vmcp_enabled(&vmcp.id, false).await.unwrap();

    let disabled = post_rpc(
        &client,
        &format!("{}/mcp/writing", fx.base),
        Some(&fx.token_all),
        &init_body(),
        None,
    )
    .await;
    let unknown = post_rpc(
        &client,
        &format!("{}/mcp/no-such-slug", fx.base),
        Some(&fx.token_all),
        &init_body(),
        None,
    )
    .await;
    assert_eq!(disabled.0, 403, "disabled slug: {}", disabled.3);
    assert_eq!(
        disabled.3, unknown.3,
        "disabled and unknown slug must be byte-identical"
    );
    let names = union_tools(&fx, &client).await;
    assert_eq!(
        names,
        vec![
            "__http-echo__echo".to_string(),
            "__sse-echo__echo".to_string(),
            "__stdio-echo__echo".to_string(),
        ],
        "union keeps the other granted targets and omits the disabled VMCP"
    );
    // The slug stays owned by the disabled VMCP while it is disabled.
    let registry = fmcp_store::SlugRegistryRepo::new(fx.state.store.pool().clone());
    assert!(registry.is_claimed("writing").await.unwrap());
    let owner = registry
        .resolve_slug("writing")
        .await
        .unwrap()
        .expect("slug still resolves while disabled");
    assert_eq!(owner.kind, fmcp_store::TargetKind::Vmcp);
    assert_eq!(owner.id, vmcp.id);

    vrepo.set_vmcp_enabled(&vmcp.id, true).await.unwrap();
    assert_eq!(
        list_tools(&client, &fx.base, "writing", &fx.token_all).await,
        vec!["__writing__http-echo__echo".to_string()],
        "re-enable restores the slug without re-granting"
    );
    assert!(
        union_tools(&fx, &client)
            .await
            .contains(&"__writing__http-echo__echo".to_string()),
        "re-enable restores union membership"
    );
}

#[tokio::test]
async fn unknown_and_ungranted_slug_are_the_same_forbidden() {
    let fx = fixture().await;
    let client = reqwest::Client::new();

    let unknown = post_rpc(
        &client,
        &format!("{}/mcp/no-such-slug", fx.base),
        Some(&fx.token_all),
        &init_body(),
        None,
    )
    .await;
    assert_eq!(unknown.0, 403, "unknown slug: {}", unknown.3);

    // `http-only` holds no grant on sse-echo, although the server exists.
    let ungranted = post_rpc(
        &client,
        &format!("{}/mcp/sse-echo", fx.base),
        Some(&fx.token_http),
        &init_body(),
        None,
    )
    .await;
    assert_eq!(ungranted.0, 403, "ungranted slug: {}", ungranted.3);
    assert_eq!(
        unknown.3, ungranted.3,
        "the two failures must be byte-identical"
    );

    // The holder of the VMCP grant alone cannot enter a server slug: its
    // `token_http` sibling proves a direct grant works on the same server.
    let direct = post_rpc(
        &client,
        &format!("{}/mcp/http-echo", fx.base),
        Some(&fx.token_http),
        &init_body(),
        None,
    )
    .await;
    assert_eq!(direct.0, 200, "a direct server grant opens the slug");

    let missing_key = post_rpc(
        &client,
        &format!("{}/mcp/http-echo", fx.base),
        None,
        &init_body(),
        None,
    )
    .await;
    assert_eq!(missing_key.0, 401, "anonymous slug request is 401");
}

#[tokio::test]
async fn deleting_the_target_stops_serving_its_slug() {
    let fx = fixture().await;
    let client = reqwest::Client::new();
    // Live before the delete (proves the assertion is about the delete).
    let before = list_tools(&client, &fx.base, "sse-echo", &fx.token_all).await;
    assert_eq!(before, vec!["__sse-echo__echo".to_string()]);

    fx.state.mcp_servers_repo().delete("srv-sse").await.unwrap();

    let after = post_rpc(
        &client,
        &format!("{}/mcp/sse-echo", fx.base),
        Some(&fx.token_all),
        &init_body(),
        None,
    )
    .await;
    assert_eq!(after.0, 403, "a deleted target's slug is gone: {}", after.3);

    // The word is reusable: a VMCP may now take it.
    let vrepo = VirtualRepo::new(fx.state.store.pool().clone());
    vrepo
        .create_vmcp(
            &NewVmcp {
                slug: "sse-echo".into(),
                name: "Reused".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .expect("released slug must be claimable");
}

/// Multi-account gateway fixture: one api_key-shaped server `canva` with
/// two accounts (primary + secondary), one single-account server `other`,
/// and two VMCPs:
/// - `studio` attaches primary (include `list_*`), secondary (include
///   `export_*`) and other (include `list_*`), so each account has its own
///   rule and two servers share the raw tool `list_designs`;
/// - `alltools` attaches both canva accounts with `*` so key-grant
///   narrowing is tested independently of the VMCP rules.
struct MultiFx {
    _dir: tempfile::TempDir,
    base: String,
    state: fmcp_server::AppState,
    vrepo: VirtualRepo,
    primary: Account,
    secondary: Account,
    other: Account,
    studio_id: String,
    alltools_id: String,
}

async fn wait_for_account_tools(state: &fmcp_server::AppState, account_id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if state
            .upstreams
            .tools_for_account(account_id)
            .is_some_and(|s| !s.tools.is_empty())
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "account {account_id} tools never cached"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn multi_account_fixture() -> MultiFx {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store)
        .build()
        .unwrap();
    let ct = CancellationToken::new();
    let canva_url = spawn_echo_n_http(
        ct.clone(),
        vec!["list_designs".to_string(), "export_design".to_string()],
    )
    .await;
    let other_url = spawn_echo_n_http(ct.clone(), vec!["list_designs".to_string()]).await;
    let now = "2026-12-23T00:00:00Z".to_string();
    let registry = state.mcp_servers_repo();
    for (id, slug, name, url) in [
        ("srv-canva", "canva", "Canva", canva_url),
        ("srv-other", "other", "Other", other_url),
    ] {
        registry
            .insert(&McpServerRecord {
                id: id.into(),
                slug: slug.into(),
                name: name.into(),
                transport: Transport::StreamableHttp,
                url: Some(url),
                command: None,
                args: vec![],
                env: Default::default(),
                auth_mode: AuthMode::None,
                auth_config: AuthConfig::default(),
                enabled: true,
                created_at: now.clone(),
                updated_at: now.clone(),
                verified_at: None,
            })
            .await
            .unwrap();
    }
    let accounts = state.accounts_repo();
    let primary = accounts
        .primary_for_server("srv-canva")
        .await
        .unwrap()
        .expect("canva primary account");
    let secondary = accounts
        .insert(&NewAccount {
            server_id: "srv-canva".into(),
            name: "Personal".into(),
            email: None,
            enabled: true,
            auth_config: AuthConfig::default(),
            env: Default::default(),
        })
        .await
        .unwrap();
    let other = accounts
        .primary_for_server("srv-other")
        .await
        .unwrap()
        .expect("other primary account");
    state.upstreams.start_all(ct.clone()).await;
    wait_for_account_tools(&state, &primary.id).await;
    wait_for_account_tools(&state, &secondary.id).await;
    wait_for_account_tools(&state, &other.id).await;

    let vrepo = VirtualRepo::new(state.store.pool().clone());
    let studio = vrepo
        .create_vmcp(
            &NewVmcp {
                slug: "studio".into(),
                name: "Studio".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();
    vrepo
        .set_vmcp_tools(
            &studio.id,
            &[
                VmcpToolRule {
                    server_id: "srv-canva".into(),
                    account_id: Some(primary.id.clone()),
                    tool_pattern: "list_*".into(),
                    mode: RuleMode::Include,
                },
                VmcpToolRule {
                    server_id: "srv-canva".into(),
                    account_id: Some(secondary.id.clone()),
                    tool_pattern: "export_*".into(),
                    mode: RuleMode::Include,
                },
                VmcpToolRule {
                    server_id: "srv-other".into(),
                    account_id: Some(other.id.clone()),
                    tool_pattern: "list_*".into(),
                    mode: RuleMode::Include,
                },
            ],
        )
        .await
        .unwrap();
    let alltools = vrepo
        .create_vmcp(
            &NewVmcp {
                slug: "alltools".into(),
                name: "All Tools".into(),
                description: None,
                enabled: true,
            },
            None,
        )
        .await
        .unwrap();
    vrepo
        .set_vmcp_tools(
            &alltools.id,
            &[
                VmcpToolRule {
                    server_id: "srv-canva".into(),
                    account_id: Some(primary.id.clone()),
                    tool_pattern: "*".into(),
                    mode: RuleMode::Include,
                },
                VmcpToolRule {
                    server_id: "srv-canva".into(),
                    account_id: Some(secondary.id.clone()),
                    tool_pattern: "*".into(),
                    mode: RuleMode::Include,
                },
            ],
        )
        .await
        .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    MultiFx {
        _dir: dir,
        base: format!("http://{addr}"),
        state,
        vrepo,
        primary,
        secondary,
        other,
        studio_id: studio.id,
        alltools_id: alltools.id,
    }
}

fn server_account_grant(
    server_id: &str,
    account_id: &str,
    pattern: Option<&str>,
    mode: GrantMode,
) -> Grant {
    Grant {
        target: GrantTarget::Server(server_id.into()),
        server_id: Some(server_id.into()),
        account_id: Some(account_id.into()),
        tool_pattern: pattern.map(str::to_owned),
        mode,
    }
}

fn vmcp_account_grant(
    vmcp_id: &str,
    server_id: &str,
    account_id: &str,
    pattern: Option<&str>,
    mode: GrantMode,
) -> Grant {
    Grant {
        target: GrantTarget::Vmcp(vmcp_id.into()),
        server_id: Some(server_id.into()),
        account_id: Some(account_id.into()),
        tool_pattern: pattern.map(str::to_owned),
        mode,
    }
}

async fn key_token(fx: &MultiFx, name: &str, grants: &[Grant]) -> String {
    let (key, token) = fx
        .vrepo
        .create_key(&NewKey {
            name: name.into(),
            expires_at: None,
        })
        .await
        .unwrap();
    fx.vrepo.set_grants(&key.id, grants).await.unwrap();
    token
}

async fn route_session(client: &reqwest::Client, url: &str, token: &str) -> String {
    let (status, sid, _, text) = post_rpc(client, url, Some(token), &init_body(), None).await;
    assert_eq!(status, 200, "initialize: {text}");
    let sid = sid.expect("session id");
    let (status, _, _, text) = post_rpc(
        client,
        url,
        Some(token),
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 202, "initialized notification: {text}");
    sid
}

async fn route_list(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    sid: &str,
    id: u64,
) -> Vec<String> {
    let (status, _, datas, text) = post_rpc(
        client,
        url,
        Some(token),
        &json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {}}),
        Some(sid),
    )
    .await;
    assert_eq!(status, 200, "tools/list: {text}");
    let mut names: Vec<String> = datas[0]["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools array missing: {text}"))
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    names.sort();
    names
}

async fn route_call(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    sid: &str,
    id: u64,
    name: &str,
) -> Vec<Value> {
    let (status, _, datas, text) = post_rpc(
        client,
        url,
        Some(token),
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": name, "arguments": {"text": "hi"}}
        }),
        Some(sid),
    )
    .await;
    assert_eq!(status, 200, "tools/call {name}: {text}");
    datas
}

fn call_text(datas: &[Value]) -> &str {
    datas[0]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
}

#[tokio::test]
async fn direct_server_slug_lists_only_granted_account_and_alias_routes_primary() {
    let fx = multi_account_fixture().await;
    let client = reqwest::Client::new();
    let url = format!("{}/mcp/canva", fx.base);
    let primary_list = format!(
        "__canva__{}__{}",
        fx.primary.handle,
        escape_name("list_designs")
    );
    let primary_export = format!(
        "__canva__{}__{}",
        fx.primary.handle,
        escape_name("export_design")
    );
    let secondary_list = format!(
        "__canva__{}__{}",
        fx.secondary.handle,
        escape_name("list_designs")
    );
    let secondary_export = format!(
        "__canva__{}__{}",
        fx.secondary.handle,
        escape_name("export_design")
    );

    let token_a = key_token(
        &fx,
        "direct-a",
        &[server_account_grant(
            "srv-canva",
            &fx.primary.id,
            None,
            GrantMode::All,
        )],
    )
    .await;
    let sid = route_session(&client, &url, &token_a).await;
    let mut expected_a = vec![primary_list.clone(), primary_export.clone()];
    expected_a.sort();
    assert_eq!(
        route_list(&client, &url, &token_a, &sid, 2).await,
        expected_a
    );

    let denied = route_call(&client, &url, &token_a, &sid, 3, &secondary_list).await;
    assert_eq!(denied[0]["error"]["code"], -32601, "{denied:?}");

    // Legacy direct alias targets the primary account and opens/reuses its
    // layer-2 session.
    let datas = route_call(&client, &url, &token_a, &sid, 4, "__canva__list_u_designs").await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.state.upstreams.debug_session_count("srv-canva"), 1);
    let datas = route_call(&client, &url, &token_a, &sid, 5, &primary_list).await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.state.upstreams.debug_session_count("srv-canva"), 1);

    let token_b = key_token(
        &fx,
        "direct-b",
        &[server_account_grant(
            "srv-canva",
            &fx.secondary.id,
            None,
            GrantMode::All,
        )],
    )
    .await;
    let sid = route_session(&client, &url, &token_b).await;
    let mut expected_b = vec![secondary_list.clone(), secondary_export.clone()];
    expected_b.sort();
    assert_eq!(
        route_list(&client, &url, &token_b, &sid, 6).await,
        expected_b
    );
    let denied = route_call(&client, &url, &token_b, &sid, 7, "__canva__list_u_designs").await;
    assert_eq!(
        denied[0]["error"]["code"], -32601,
        "alias targets primary, which is ungranted: {denied:?}"
    );
    let denied = route_call(&client, &url, &token_b, &sid, 8, &primary_list).await;
    assert_eq!(denied[0]["error"]["code"], -32601, "{denied:?}");
    let datas = route_call(&client, &url, &token_b, &sid, 9, &secondary_list).await;
    assert_eq!(call_text(&datas), "hi");

    // An exclude-only grant for the primary account grants only that
    // account (minus the excluded tool); the sibling account never appears.
    let token_exclude = key_token(
        &fx,
        "direct-exclude",
        &[server_account_grant(
            "srv-canva",
            &fx.primary.id,
            Some("export_*"),
            GrantMode::Exclude,
        )],
    )
    .await;
    let sid = route_session(&client, &url, &token_exclude).await;
    assert_eq!(
        route_list(&client, &url, &token_exclude, &sid, 10).await,
        vec![primary_list.clone()]
    );
}

#[tokio::test]
async fn vmcp_slug_composes_per_account_rules_and_grants() {
    let fx = multi_account_fixture().await;
    let client = reqwest::Client::new();
    let url = format!("{}/mcp/studio", fx.base);
    let primary_tool = format!(
        "__studio__canva__{}__{}",
        fx.primary.handle,
        escape_name("list_designs")
    );
    let secondary_tool = format!(
        "__studio__canva__{}__{}",
        fx.secondary.handle,
        escape_name("export_design")
    );
    let other_tool = format!("__studio__other__{}", escape_name("list_designs"));

    let token_both = key_token(
        &fx,
        "vmcp-both",
        &[
            vmcp_account_grant(
                &fx.studio_id,
                "srv-canva",
                &fx.primary.id,
                None,
                GrantMode::All,
            ),
            vmcp_account_grant(
                &fx.studio_id,
                "srv-canva",
                &fx.secondary.id,
                None,
                GrantMode::All,
            ),
            vmcp_account_grant(
                &fx.studio_id,
                "srv-other",
                &fx.other.id,
                None,
                GrantMode::All,
            ),
        ],
    )
    .await;
    let sid = route_session(&client, &url, &token_both).await;
    let mut expected = vec![
        primary_tool.clone(),
        secondary_tool.clone(),
        other_tool.clone(),
    ];
    expected.sort();
    assert_eq!(
        route_list(&client, &url, &token_both, &sid, 2).await,
        expected,
        "each account contributes only its own VMCP rule"
    );

    // Legacy VMCP alias calls the first attached server's primary account.
    let datas = route_call(
        &client,
        &url,
        &token_both,
        &sid,
        3,
        "__studio__list_u_designs",
    )
    .await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.state.upstreams.debug_session_count("srv-canva"), 1);
    assert_eq!(fx.state.upstreams.debug_session_count("srv-other"), 0);

    // Same raw tool on serverA and serverB lists distinct names and both
    // are callable.
    let datas = route_call(&client, &url, &token_both, &sid, 4, &other_tool).await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.state.upstreams.debug_session_count("srv-other"), 1);
    let datas = route_call(&client, &url, &token_both, &sid, 5, &secondary_tool).await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(fx.state.upstreams.debug_session_count("srv-canva"), 2);
    let datas = route_call(&client, &url, &token_both, &sid, 6, &primary_tool).await;
    assert_eq!(call_text(&datas), "hi");
    assert_eq!(
        fx.state.upstreams.debug_session_count("srv-canva"),
        2,
        "primary canonical call reuses the alias's primary session"
    );

    // Only the primary account is granted: secondary and other disappear.
    let token_a = key_token(
        &fx,
        "vmcp-a",
        &[vmcp_account_grant(
            &fx.studio_id,
            "srv-canva",
            &fx.primary.id,
            None,
            GrantMode::All,
        )],
    )
    .await;
    let sid = route_session(&client, &url, &token_a).await;
    assert_eq!(
        route_list(&client, &url, &token_a, &sid, 7).await,
        vec![primary_tool.clone()]
    );
    let denied = route_call(&client, &url, &token_a, &sid, 8, &secondary_tool).await;
    assert_eq!(denied[0]["error"]["code"], -32601, "{denied:?}");

    // Only the secondary account is granted: the primary alias is not
    // callable and only the secondary's rule tool appears.
    let token_b = key_token(
        &fx,
        "vmcp-b",
        &[vmcp_account_grant(
            &fx.studio_id,
            "srv-canva",
            &fx.secondary.id,
            None,
            GrantMode::All,
        )],
    )
    .await;
    let sid = route_session(&client, &url, &token_b).await;
    assert_eq!(
        route_list(&client, &url, &token_b, &sid, 9).await,
        vec![secondary_tool.clone()]
    );
    let denied = route_call(
        &client,
        &url,
        &token_b,
        &sid,
        10,
        "__studio__list_u_designs",
    )
    .await;
    assert_eq!(denied[0]["error"]["code"], -32601, "{denied:?}");

    // Exclude-only VMCP grant for primary never widens to the secondary.
    let token_exclude = key_token(
        &fx,
        "vmcp-exclude",
        &[vmcp_account_grant(
            &fx.studio_id,
            "srv-canva",
            &fx.primary.id,
            Some("export_*"),
            GrantMode::Exclude,
        )],
    )
    .await;
    let sid = route_session(&client, &url, &token_exclude).await;
    assert_eq!(
        route_list(&client, &url, &token_exclude, &sid, 11).await,
        vec![primary_tool.clone()]
    );

    // Key grant narrows both account and tool inside a VMCP whose rules
    // allow `*` for both accounts.
    let all_url = format!("{}/mcp/alltools", fx.base);
    let narrow_tool = format!(
        "__alltools__canva__{}__{}",
        fx.primary.handle,
        escape_name("list_designs")
    );
    let hidden_export = format!(
        "__alltools__canva__{}__{}",
        fx.primary.handle,
        escape_name("export_design")
    );
    let hidden_secondary = format!(
        "__alltools__canva__{}__{}",
        fx.secondary.handle,
        escape_name("export_design")
    );
    let token_narrow = key_token(
        &fx,
        "vmcp-narrow",
        &[vmcp_account_grant(
            &fx.alltools_id,
            "srv-canva",
            &fx.primary.id,
            Some("list_*"),
            GrantMode::Include,
        )],
    )
    .await;
    let sid = route_session(&client, &all_url, &token_narrow).await;
    assert_eq!(
        route_list(&client, &all_url, &token_narrow, &sid, 12).await,
        vec![narrow_tool.clone()]
    );
    for (id, name) in [(13, &hidden_export), (14, &hidden_secondary)] {
        let denied = route_call(&client, &all_url, &token_narrow, &sid, id, name).await;
        assert_eq!(denied[0]["error"]["code"], -32601, "{denied:?}");
    }
    let datas = route_call(&client, &all_url, &token_narrow, &sid, 15, &narrow_tool).await;
    assert_eq!(call_text(&datas), "hi");

    // Union `/mcp` lists both direct accounts and every granted VMCP
    // account with canonical names.
    let union_url = format!("{}/mcp", fx.base);
    let token_union = key_token(
        &fx,
        "union-both",
        &[
            server_account_grant("srv-canva", &fx.primary.id, None, GrantMode::All),
            server_account_grant("srv-canva", &fx.secondary.id, None, GrantMode::All),
            vmcp_account_grant(
                &fx.studio_id,
                "srv-canva",
                &fx.primary.id,
                None,
                GrantMode::All,
            ),
            vmcp_account_grant(
                &fx.studio_id,
                "srv-canva",
                &fx.secondary.id,
                None,
                GrantMode::All,
            ),
            vmcp_account_grant(
                &fx.studio_id,
                "srv-other",
                &fx.other.id,
                None,
                GrantMode::All,
            ),
        ],
    )
    .await;
    let sid = route_session(&client, &union_url, &token_union).await;
    let mut expected_union = vec![
        format!(
            "__canva__{}__{}",
            fx.primary.handle,
            escape_name("list_designs")
        ),
        format!(
            "__canva__{}__{}",
            fx.primary.handle,
            escape_name("export_design")
        ),
        format!(
            "__canva__{}__{}",
            fx.secondary.handle,
            escape_name("list_designs")
        ),
        format!(
            "__canva__{}__{}",
            fx.secondary.handle,
            escape_name("export_design")
        ),
        primary_tool,
        secondary_tool,
        other_tool,
    ];
    expected_union.sort();
    assert_eq!(
        route_list(&client, &union_url, &token_union, &sid, 16).await,
        expected_union
    );
}
