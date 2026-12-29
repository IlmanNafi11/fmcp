//! `EchoN` fixture (multi-tool echo upstream for the bench suite).
//!
//! The benches consume it but are measured-only (CONSTRAINTS.md): they
//! never run in CI, so they cannot be the only coverage for a `src/`
//! fixture. This file owns the permanent coverage for
//! `EchoN::{list_tools,call_tool}` and `spawn_echo_n_http`.

use fmcp_mcp::fixture::spawn_echo_n_http;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const PROTO: &str = "2025-03-26";
const ACCEPT: &str = "application/json, text/event-stream";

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

#[tokio::test]
async fn echo_n_lists_its_names_echoes_text_and_rejects_unknown_tools() {
    let ct = CancellationToken::new();
    let url = spawn_echo_n_http(
        ct.clone(),
        vec!["get_0".to_owned(), "admin_reset_2".to_owned()],
    )
    .await;
    let client = reqwest::Client::new();

    let (status, sid, _) = post_rpc(
        &client,
        &url,
        &json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": PROTO,
                "capabilities": {},
                "clientInfo": {"name": "echo-n-fixture-test", "version": "0"}
            }
        }),
        None,
    )
    .await;
    assert_eq!(status, 200, "initialize succeeds");
    let sid = sid.expect("initialize returns mcp-session-id");
    let (status, _, _) = post_rpc(
        &client,
        &url,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 202, "initialized notification accepted");

    let (status, _, datas) = post_rpc(
        &client,
        &url,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 200, "tools/list succeeds");
    assert_eq!(
        tool_names(&datas),
        ["get_0", "admin_reset_2"],
        "seeded names are listed verbatim, in seed order"
    );

    let (_, _, datas) = post_rpc(
        &client,
        &url,
        &json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "get_0", "arguments": {"text": "echo-me"}}
        }),
        Some(&sid),
    )
    .await;
    assert_eq!(
        call_result_text(&datas),
        Some("echo-me"),
        "a seeded tool echoes its text argument: {datas:?}"
    );

    let (_, _, datas) = post_rpc(
        &client,
        &url,
        &json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": {"name": "missing_tool", "arguments": {"text": "x"}}
        }),
        Some(&sid),
    )
    .await;
    assert!(
        datas
            .iter()
            .any(|d| d["error"]["code"].as_i64() == Some(-32601)),
        "an unknown tool is method_not_found: {datas:?}"
    );

    ct.cancel();
}
