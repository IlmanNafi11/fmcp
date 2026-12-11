//! End-to-end acceptance (plan 03 T21, spec success criteria 1–2) through
//! the real `fmcp serve` binary: two in-process echo mock upstreams
//! registered via the admin REST API, a virtual key granted to only one of
//! them, and a raw JSON-RPC MCP client over Streamable HTTP.
//!
//! Asserts:
//! - union `tools/list` shows only the granted upstream's tools;
//! - a granted `tools/call` succeeds, a non-granted call → `-32601`;
//! - per-slug VMCP with an include subset shows only that subset.

use std::io::{BufRead, BufReader, Read, Write as IoWrite};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use assert_cmd::prelude::*;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";
const PROTO: &str = "2025-03-26";
const ACCEPT: &str = "application/json, text/event-stream";

fn fmcp() -> Command {
    Command::cargo_bin("fmcp").unwrap()
}

/// Running `fmcp serve` bound to an ephemeral port.
struct Serve {
    child: Child,
    addr: String,
}

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_serve(dir: &std::path::Path) -> Serve {
    let cfg_path = dir.join("fmcp.toml");
    std::fs::write(&cfg_path, "http_listen = \"127.0.0.1:0\"\n").unwrap();
    let mut child = fmcp()
        .env("FMCP_DATA_DIR", dir)
        .env("FMCP_ADMIN_EMAIL", EMAIL)
        .env("FMCP_ADMIN_PASSWORD", PASSWORD)
        .arg("serve")
        .arg("--config")
        .arg(&cfg_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            eprintln!("[serve stderr] {line}");
        }
    });
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(addr) = line.strip_prefix("listening on ") {
                let _ = tx.send(addr.trim().to_owned());
                return;
            }
        }
    });
    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(addr) => Serve { child, addr },
        Err(_) => {
            let _ = child.kill();
            panic!("serve did not print a listening line within 30s");
        }
    }
}

/// Minimal HTTP/1.1 client: `Connection: close`, so the body ends at EOF.
/// Returns (status, body, set-cookie).
fn request(
    addr: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
    cookie: Option<&str>,
) -> (u16, Value, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let payload = body.unwrap_or("");
    let mut headers = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n",
        payload.len()
    );
    if let Some(c) = cookie {
        headers.push_str(&format!("Cookie: {c}\r\n"));
    }
    headers.push_str("\r\n");
    write!(stream, "{headers}{payload}").unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let status: u16 = raw.split_whitespace().nth(1).unwrap().parse().unwrap();
    let cookie = raw
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("set-cookie:")
                .map(|_| l)
        })
        .and_then(|l| l.split(':').nth(1).map(|v| v.trim().to_owned()))
        .unwrap_or_default();
    let text = raw
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    let value = if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    };
    (status, value, cookie)
}

fn api_json(
    addr: &str,
    cookie: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let (status, value, _) = request(
        addr,
        method,
        path,
        body.as_ref().map(serde_json::Value::to_string).as_deref(),
        Some(cookie),
    );
    (status, value)
}

/// POST one JSON-RPC message to an MCP endpoint; returns
/// (status, session-id header, SSE data payloads, raw body).
async fn post_rpc(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    body: &Value,
    session: Option<&str>,
) -> (u16, Option<String>, Vec<Value>, String) {
    let mut req = client
        .post(url)
        .header("content-type", "application/json")
        .header("accept", ACCEPT)
        .header("authorization", format!("Bearer {token}"))
        .body(body.to_string());
    if let Some(s) = session {
        req = req.header("mcp-session-id", s);
    }
    let resp = req.send().await.expect("rpc POST must complete");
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
            "clientInfo": {"name": "acceptance-test", "version": "0"}
        }
    })
}

/// initialize → initialized → one request. Returns the response payloads.
async fn rpc(client: &reqwest::Client, url: &str, token: &str, req: &Value) -> Vec<Value> {
    let (status, sid, _, text) = post_rpc(client, url, token, &init_body(1), None).await;
    assert_eq!(status, 200, "initialize must succeed: {text}");
    let sid = sid.expect("initialize returns mcp-session-id");
    let (status, _, _, text) = post_rpc(
        client,
        url,
        token,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&sid),
    )
    .await;
    assert_eq!(status, 202, "initialized accepted: {text}");
    let (status, _, datas, text) = post_rpc(client, url, token, req, Some(&sid)).await;
    assert_eq!(status, 200, "request accepted: {datas:?} {text}");
    datas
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

/// Full stack through the real binary: two echo upstreams (slugs `mock-github`,
/// `mock-notion`) registered via REST, a key granted to `mock-github` only, and a
/// VMCP `writing` including `echo` on `mock-github`. Returns
/// (tempdir, serve, upstream ct kept alive by caller).
async fn stack() -> (tempfile::TempDir, Serve, String, String) {
    let ct = CancellationToken::new();
    let github_url = fmcp_mcp::fixture::spawn_echo_http(ct.clone(), None).await;
    let notion_url = fmcp_mcp::fixture::spawn_echo_http(ct.clone(), None).await;
    let dir = tempfile::tempdir().unwrap();
    let serve = spawn_serve(dir.path());
    let base = format!("http://{}", serve.addr);

    let (status, _, set_cookie) = request(
        &serve.addr,
        "POST",
        "/api/login",
        Some(&json!({"email": EMAIL, "password": PASSWORD}).to_string()),
        None,
    );
    assert_eq!(status, 200, "login must succeed");
    let cookie = set_cookie
        .split(';')
        .next()
        .expect("session cookie")
        .trim()
        .to_owned();

    let create_server = |slug: &str, url: String| {
        let (status, created) = api_json(
            &serve.addr,
            &cookie,
            "POST",
            "/api/mcp-servers",
            Some(json!({
                "slug": slug,
                "name": slug,
                "transport": "streamable_http",
                "url": url,
                "enabled": true,
                "auth_mode": "none"
            })),
        );
        assert_eq!(status, 201, "create server {slug}: {created}");
        created["id"].as_str().expect("server id").to_owned()
    };
    let github_id = create_server("mock-github", github_url);
    let _notion_id = create_server("mock-notion", notion_url);

    let (status, key) = api_json(
        &serve.addr,
        &cookie,
        "POST",
        "/api/virtual-keys",
        Some(json!({ "name": "acceptance" })),
    );
    assert_eq!(status, 201, "create key: {key}");
    let token = key["token"].as_str().expect("token").to_owned();
    let key_id = key["id"].as_str().expect("key id").to_owned();

    let (status, _) = api_json(
        &serve.addr,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [
                { "target_kind": "server", "target_id": github_id, "mode": "all" }
            ]
        })),
    );
    assert_eq!(status, 200, "set grants");

    let (status, vmcp) = api_json(
        &serve.addr,
        &cookie,
        "POST",
        "/api/virtual-mcp",
        Some(json!({ "slug": "writing", "name": "Writing" })),
    );
    assert_eq!(status, 201, "create vmcp: {vmcp}");
    let vmcp_id = vmcp["id"].as_str().expect("vmcp id").to_owned();

    let (status, _) = api_json(
        &serve.addr,
        &cookie,
        "PUT",
        &format!("/api/virtual-mcp/{vmcp_id}/tools"),
        Some(json!({
            "tools": [
                { "server_id": github_id, "tool_pattern": "echo", "mode": "include" }
            ]
        })),
    );
    assert_eq!(status, 200, "set vmcp tools");

    let (status, _) = api_json(
        &serve.addr,
        &cookie,
        "PUT",
        &format!("/api/virtual-keys/{key_id}/grants"),
        Some(json!({
            "grants": [
                { "target_kind": "server", "target_id": github_id, "mode": "all" },
                { "target_kind": "vmcp", "target_id": vmcp_id, "mode": "all" }
            ]
        })),
    );
    assert_eq!(status, 200, "set grants incl vmcp");

    (dir, serve, base, token)
}

#[tokio::test]
async fn acceptance_v1_union_and_per_slug_scope() {
    let (_dir, _serve, base, token) = stack().await;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();

    // --- union `/mcp`: only the granted upstream's tool is listed. -------
    let union_url = format!("{base}/mcp");
    // Supervisor discovery is async; poll tools/list until the granted tool
    // appears (bounded), then assert the exact visible set.
    let deadline = Instant::now() + Duration::from_secs(20);
    let names = loop {
        let datas = rpc(
            &client,
            &union_url,
            &token,
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        )
        .await;
        let names = tool_names(&datas);
        if names.contains(&"__mock-github__echo".to_string()) {
            break names;
        }
        assert!(Instant::now() < deadline, "granted tool never listed");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(
        names,
        vec![
            "__mock-github__echo".to_string(),
            "__writing__echo".to_string()
        ],
        "union lists only granted server + granted VMCP views"
    );

    // --- granted call succeeds. -------------------------------------------
    let datas = rpc(
        &client,
        &union_url,
        &token,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "__mock-github__echo", "arguments": {"text": "hi"}}}),
    )
    .await;
    assert_eq!(
        datas[0]["result"]["content"][0]["text"], "hi",
        "granted call: {datas:?}"
    );

    // --- non-granted call → JSON-RPC -32601 (method not found). -----------
    let datas = rpc(
        &client,
        &union_url,
        &token,
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "__mock-notion__echo", "arguments": {"text": "hi"}}}),
    )
    .await;
    assert_eq!(
        datas[0]["error"]["code"], -32601,
        "non-granted call must be method-not-found: {datas:?}"
    );

    // --- per-slug VMCP: include subset only. ------------------------------
    let slug_url = format!("{base}/mcp/writing");
    let datas = rpc(
        &client,
        &slug_url,
        &token,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
    )
    .await;
    let names = tool_names(&datas);
    assert_eq!(
        names,
        vec!["__writing__echo".to_string()],
        "per-slug lists only the VMCP include subset: {datas:?}"
    );

    // Per-slug call to a tool outside the VMCP → -32601.
    let datas = rpc(
        &client,
        &slug_url,
        &token,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "__mock-notion__echo", "arguments": {"text": "hi"}}}),
    )
    .await;
    assert_eq!(
        datas[0]["error"]["code"], -32601,
        "per-slug non-included call: {datas:?}"
    );
}
