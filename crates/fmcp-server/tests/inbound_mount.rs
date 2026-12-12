//! Inbound mount E2E (plan 03 T17): full `fmcp-server` router on a real
//! socket — virtual-key middleware (401 without/with bad token), union
//! streamable `tools/list` filtered by grants, per-slug 403 without a
//! VMCP grant, legacy SSE endpoint flow.

use std::sync::Arc;
use std::time::Duration;

use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::fixture::spawn_echo_http;
use fmcp_server::{AppStateBuilder, router};
use fmcp_store::Store;
use fmcp_store::r#virtual::{
    Grant, GrantMode, GrantTarget, NewKey, NewVmcp, RuleMode, VirtualRepo, VmcpToolRule,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const PROTO: &str = "2025-03-26";
const ACCEPT: &str = "application/json, text/event-stream";

#[allow(dead_code)]
struct Fx {
    _dir: tempfile::TempDir,
    base: String,
    token: String,
    token_vmcp: String,
    state: fmcp_server::AppState,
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

    let url = spawn_echo_http(CancellationToken::new(), None).await;
    let registry = state.mcp_servers_repo();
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
    registry.insert(&rec).await.unwrap();
    let ct = CancellationToken::new();
    state.upstreams.start_all(ct.clone()).await;
    // Wait for tool cache.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if state
            .upstreams
            .tools(&rec.id)
            .is_some_and(|s| !s.tools.is_empty())
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "tools never cached");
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
                tool_pattern: None,
                mode: GrantMode::All,
            }],
        )
        .await
        .unwrap();

    let vmcp = vrepo
        .create_vmcp(&NewVmcp {
            slug: "writing".into(),
            name: "Writing".into(),
            description: None,
        })
        .await
        .unwrap();
    vrepo
        .set_vmcp_tools(
            &vmcp.id,
            &[VmcpToolRule {
                server_id: rec.id.clone(),
                tool_pattern: "echo".into(),
                mode: RuleMode::Include,
            }],
        )
        .await
        .unwrap();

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
                server_id: None,
                tool_pattern: None,
                mode: GrantMode::All,
            }],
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

    Fx {
        _dir: dir,
        base: format!("http://{addr}"),
        token,
        token_vmcp,
        state,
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

fn init_body(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "initialize",
        "params": {
            "protocolVersion": PROTO, "capabilities": {},
            "clientInfo": {"name": "mount-test", "version": "0"}
        }
    })
}

#[tokio::test]
async fn union_requires_key_and_filters_tools() {
    let fx = fixture().await;
    let client = reqwest::Client::new();
    let url = format!("{}/mcp", fx.base);

    // No token → 401 invalid_api_key.
    let (status, _, _, text) = post_rpc(&client, &url, None, &init_body(1), None).await;
    assert_eq!(status, 401, "no token: {text}");
    assert!(text.contains("invalid_api_key"), "body: {text}");

    // Bad token → 401.
    let (status, _, _, _) = post_rpc(&client, &url, Some("fmk_bogus"), &init_body(1), None).await;
    assert_eq!(status, 401);

    // Valid token → initialize + tools/list shows only the granted tool.
    let (status, sid, datas, _) =
        post_rpc(&client, &url, Some(&fx.token), &init_body(1), None).await;
    assert_eq!(status, 200, "init: {datas:?}");
    let sid = sid.expect("session id");
    assert!(
        datas[0]["result"]["serverInfo"]["name"] == "fmcp",
        "{datas:?}"
    );
    let (status, _, _, _) = post_rpc(
        &client,
        &url,
        Some(&fx.token),
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 202);
    let (_, _, datas, _) = post_rpc(
        &client,
        &url,
        Some(&fx.token),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        Some(&sid),
    )
    .await;
    let names: Vec<&str> = datas[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(names, vec!["__echo1__echo"], "union list: {datas:?}");

    // Granted call works through the mount.
    let (_, _, datas, _) = post_rpc(
        &client,
        &url,
        Some(&fx.token),
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "__echo1__echo", "arguments": {"text": "yo"}}}),
        Some(&sid),
    )
    .await;
    assert_eq!(datas[0]["result"]["content"][0]["text"], "yo", "{datas:?}");
}

/// DNS-rebinding guard (RUSTSEC-2026-0189 mitigation): a valid key with a
/// foreign `Host` (rebound public name) is rejected 403 before auth; the
/// loopback Host from the real listener still initializes.
#[tokio::test]
async fn foreign_host_is_rejected_before_auth() {
    let fx = fixture().await;
    let client = reqwest::Client::new();
    let url = format!("{}/mcp", fx.base);

    let resp = client
        .post(&url)
        .header("content-type", "application/json")
        .header("accept", ACCEPT)
        .header("host", "evil.example.com")
        .header("authorization", format!("Bearer {}", fx.token))
        .body(init_body(1).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403, "foreign Host must 403");
    let text = resp.text().await.unwrap_or_default();
    assert!(text.contains("forbidden"), "body: {text}");

    // Per-slug surface carries the same guard.
    let resp = client
        .post(format!("{}/mcp/writing", fx.base))
        .header("content-type", "application/json")
        .header("accept", ACCEPT)
        .header("host", "evil.example.com:8080")
        .header("authorization", format!("Bearer {}", fx.token_vmcp))
        .body(init_body(1).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403, "foreign Host on slug must 403");

    // Loopback listener Host (127.0.0.1:port, sent by reqwest by default)
    // still initializes: covered by union test, re-asserted here cheaply.
    let (status, _, datas, _) = post_rpc(&client, &url, Some(&fx.token), &init_body(1), None).await;
    assert_eq!(status, 200, "loopback Host init: {datas:?}");
}

#[tokio::test]
async fn per_slug_requires_vmcp_grant() {
    let fx = fixture().await;
    let client = reqwest::Client::new();
    let url = format!("{}/mcp/writing", fx.base);

    // Direct-server key has no VMCP grant → 403.
    let (status, _, _, _) = post_rpc(&client, &url, Some(&fx.token), &init_body(1), None).await;
    assert_eq!(status, 403, "ungranted slug must 403");

    // VMCP-granted key → initialize + list shows the VMCP view.
    let (status, sid, _, _) =
        post_rpc(&client, &url, Some(&fx.token_vmcp), &init_body(1), None).await;
    assert_eq!(status, 200);
    let sid = sid.expect("session id");
    let _ = post_rpc(
        &client,
        &url,
        Some(&fx.token_vmcp),
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    let (_, _, datas, _) = post_rpc(
        &client,
        &url,
        Some(&fx.token_vmcp),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        Some(&sid),
    )
    .await;
    let names: Vec<&str> = datas[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(names, vec!["__writing__echo"], "slug list: {datas:?}");
}

#[tokio::test]
async fn sse_union_endpoint_flow() {
    let fx = fixture().await;
    let client = reqwest::Client::new();
    let sse_url = format!("{}/mcp/sse", fx.base);

    // Unauthenticated SSE GET → 401.
    let resp = client
        .get(&sse_url)
        .header("accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);

    let resp = client
        .get(&sse_url)
        .header("accept", "text/event-stream")
        .header("authorization", format!("Bearer {}", fx.token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let mut stream = Box::pin(resp.bytes_stream());
    let mut buf = String::new();
    let endpoint = read_until(&mut stream, &mut buf, "endpoint").await;
    let endpoint = endpoint.trim().to_owned();
    assert!(
        endpoint.starts_with("/mcp/messages"),
        "endpoint: {endpoint}"
    );

    let r = client
        .post(format!("{}{endpoint}", fx.base))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", fx.token))
        .body(init_body(1).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 202, "init POST");
    let data = read_until(&mut stream, &mut buf, "protocolVersion").await;
    let v: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(v["id"], 1);
}

/// Session-owner enforcement (ship regression): a session created by one
/// virtual key must not be usable by another key that learns its id.
/// Covers both transports fail-closed:
/// - streamable: key B + key A's `mcp-session-id` → 403; key A → works;
///   a fabricated session id (no recorded owner) → 403.
/// - legacy SSE: POST to key A's session with key B → 403.
#[tokio::test]
async fn session_owner_binding_rejects_other_keys_on_both_transports() {
    let fx = fixture().await;
    let client = reqwest::Client::new();
    let url = format!("{}/mcp", fx.base);

    // Key A (fx.token, direct grant) initializes a streamable session.
    let (status, sid, _, _) = post_rpc(&client, &url, Some(&fx.token), &init_body(1), None).await;
    assert_eq!(status, 200, "owner initialize must succeed");
    let sid = sid.expect("session id");

    // Key B (fx.token_vmcp, also a valid key) presenting A's session id → 403.
    let (status, _, _, text) = post_rpc(
        &client,
        &url,
        Some(&fx.token_vmcp),
        &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/list", "params": {}}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 403, "foreign key must not ride the session: {text}");

    // Fabricated session id (no recorded owner anywhere) → fail-closed 403,
    // even for the would-be owner key.
    let (status, _, _, _) = post_rpc(
        &client,
        &url,
        Some(&fx.token),
        &json!({"jsonrpc": "2.0", "id": 10, "method": "tools/list", "params": {}}),
        Some("fabricated-session-id"),
    )
    .await;
    assert_eq!(status, 403, "unowned session id must fail closed");

    // The owner key itself keeps working on its session.
    let (status, _, _, _) = post_rpc(
        &client,
        &url,
        Some(&fx.token),
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 202, "owner initialized notification");
    let (status, _, datas, _) = post_rpc(
        &client,
        &url,
        Some(&fx.token),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 200, "owner must keep using its session");
    assert!(
        datas[0]["result"]["tools"].is_array(),
        "owner tools/list: {datas:?}"
    );

    // Legacy SSE: open with key A, post with key B → 403.
    let sse_url = format!("{}/mcp/sse", fx.base);
    let resp = client
        .get(&sse_url)
        .header("accept", "text/event-stream")
        .header("authorization", format!("Bearer {}", fx.token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let mut stream = Box::pin(resp.bytes_stream());
    let mut buf = String::new();
    let endpoint = read_until(&mut stream, &mut buf, "endpoint")
        .await
        .trim()
        .to_owned();

    let foreign = client
        .post(format!("{}{endpoint}", fx.base))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", fx.token_vmcp))
        .body(init_body(1).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(
        foreign.status().as_u16(),
        403,
        "SSE POST by foreign key must 403"
    );

    let own = client
        .post(format!("{}{endpoint}", fx.base))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", fx.token))
        .body(init_body(1).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(
        own.status().as_u16(),
        202,
        "SSE POST by owner must be accepted"
    );
}

async fn read_until(
    stream: &mut (impl futures_util::StreamExt<Item = reqwest::Result<bytes::Bytes>> + Unpin),
    buf: &mut String,
    needle: &str,
) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        // Return the first `data:` payload whose event block mentions
        // `needle` (either the event name or the payload itself).
        let mut event = String::new();
        for line in buf.lines() {
            if let Some(e) = line.strip_prefix("event:") {
                event = e.trim().to_owned();
            } else if let Some(d) = line.strip_prefix("data:") {
                let d = d.trim();
                if event == needle || d.contains(needle) {
                    return d.to_owned();
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "never saw {needle}; buf={buf:?}"
        );
        match tokio::time::timeout(Duration::from_millis(500), stream.next()).await {
            Ok(Some(Ok(chunk))) => buf.push_str(&String::from_utf8_lossy(&chunk)),
            Ok(Some(Err(e))) => panic!("stream error: {e}"),
            Ok(None) => panic!("stream ended"),
            Err(_) => {}
        }
    }
}
