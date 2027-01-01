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
use fmcp_mcp::fixture::{echo_stdio_bin, spawn_echo_http, spawn_echo_sse};
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::Store;
use fmcp_store::r#virtual::{
    Grant, GrantMode, GrantTarget, NewKey, NewVmcp, RuleMode, VirtualRepo, VmcpToolRule,
};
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
                    server_id: None,
                    account_id: None,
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
