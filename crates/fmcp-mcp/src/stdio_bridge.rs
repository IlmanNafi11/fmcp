//! STDIO bridge (plan 03 T20): wire-level JSON-RPC proxy between a local
//! STDIO MCP client and an FMCP inbound Streamable HTTP endpoint.
//!
//! Flow: every newline-delimited JSON-RPC message read from stdin is POSTed
//! to `<url>/mcp[/<slug>]` with `Authorization: Bearer <key>`; the
//! `Mcp-Session-Id` returned by `initialize` is captured and sent on all
//! later POSTs and on the long-lived GET stream. Responses carried in POST
//! bodies (JSON or `text/event-stream` `data:` payloads) and every event of
//! the GET stream are written verbatim to stdout, one JSON message per line.
//! Server-initiated requests (sampling/elicitation/roots) arrive on the GET
//! stream and are forwarded to stdout; the client's answers are POSTed like
//! any other stdin message with their original ids — one client per session,
//! so no id remapping. EOF on stdin sends `DELETE` for the session (when one
//! exists) and returns.

use std::time::Duration;

use fmcp_core::error::FmcpError;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt};

/// Defaults for the bridge HTTP calls.
pub struct StdioBridge {
    url: String,
    key: String,
    /// SEC-01 CIDR allowlist for a non-loopback FMCP on a LAN
    /// (`--allow-cidrs`); empty keeps the resolver loopback/global-only.
    allow_cidrs: Vec<(std::net::IpAddr, u8)>,
}

const ACCEPT: &str = "application/json, text/event-stream";

impl StdioBridge {
    /// `base_url` is the FMCP origin (e.g. `http://127.0.0.1:8080`); `slug`
    /// selects the per-VMCP endpoint (`<base>/mcp/<slug>` vs `<base>/mcp`).
    pub fn new(base_url: &str, key: &str, slug: Option<&str>) -> Result<Self, FmcpError> {
        let base = base_url.trim_end_matches('/');
        if base.is_empty() {
            return Err(FmcpError::Config(
                "stdio bridge: --url must not be empty".into(),
            ));
        }
        if key.is_empty() {
            return Err(FmcpError::Config(
                "stdio bridge: --key must not be empty".into(),
            ));
        }
        let url = match slug {
            Some(s) if !s.is_empty() => format!("{base}/mcp/{s}"),
            _ => format!("{base}/mcp"),
        };
        Ok(Self {
            url,
            key: key.to_owned(),
            allow_cidrs: Vec::new(),
        })
    }

    /// SEC-01 escape hatch for containerized/LAN FMCP gateways: admit
    /// non-global dial targets inside these CIDRs. Mirrors the server's
    /// `FMCP_UPSTREAM_ALLOW_CIDRS`; loopback stays implicit either way.
    pub fn with_allow_cidrs(mut self, allow_cidrs: Vec<(std::net::IpAddr, u8)>) -> Self {
        self.allow_cidrs = allow_cidrs;
        self
    }

    /// The bridge's HTTP client: SEC-A5 guarded builder over this
    /// bridge's allowlist (empty by default — loopback only).
    fn guarded_client(&self) -> Result<reqwest::Client, FmcpError> {
        crate::connect::guarded_client_builder(&self.allow_cidrs)
            .build()
            .map_err(|e| FmcpError::Config(format!("stdio bridge: client build failed: {e}")))
    }

    /// Run the proxy until stdin EOF. Stdout is the MCP channel: diagnostics
    /// go to stderr only (via the caller's tracing), nothing else is written.
    pub async fn run(self) -> Result<(), FmcpError> {
        self.run_with_stdin(tokio::io::stdin()).await
    }

    /// `run` with the input stream supplied by the caller, so a test never
    /// blocks on the ambient terminal stdin. EOF ends the loop and sends
    /// `DELETE` for the session (when one exists).
    async fn run_with_stdin<R: AsyncRead + Unpin>(self, input: R) -> Result<(), FmcpError> {
        // SEC-A5: same guarded client as every production path — redirects
        // disabled (the bridge talks to FMCP directly; a redirect would
        // only leak the dial elsewhere) and the SEC-01 resolver applied,
        // so the bridge can never be pointed at a private/metadata
        // address behind an operator-supplied name. Loopback FMCP stays
        // reachable (resolver always permits loopback).
        // The resolver cannot gate IP-literal hosts (reqwest/hyper dial
        // those directly, bypassing the custom resolver), and this
        // bridge has exactly one fixed origin — so validate that origin
        // against the same policy here, before the first dial.
        fmcp_core::net::validate_endpoint_url(&self.url, &self.allow_cidrs).map_err(|reason| {
            FmcpError::Config(format!("stdio bridge: refusing target: {reason}"))
        })?;
        let client = self.guarded_client()?;
        let session: std::sync::Arc<tokio::sync::Mutex<Option<String>>> =
            std::sync::Arc::new(tokio::sync::Mutex::new(None));
        let stdout = std::sync::Arc::new(tokio::sync::Mutex::new(tokio::io::stdout()));

        let get_session = session.clone();
        let get_stdout = stdout.clone();
        let get_client = client.clone();
        let get_url = self.url.clone();
        let get_key = self.key.clone();
        let get_task = tokio::spawn(async move {
            run_get_stream(get_client, &get_url, &get_key, get_session, get_stdout).await
        });

        let mut lines = tokio::io::BufReader::new(input).lines();
        let mut result: Result<(), FmcpError> = Ok(());
        while let Ok(Some(line)) = lines.next_line().await {
            let line = line.trim_end();
            if line.is_empty() {
                continue;
            }
            if let Err(e) = self.post_message(&client, &session, &stdout, line).await {
                result = Err(e);
                break;
            }
            // The GET stream can only start once initialize has issued a
            // session id; it polls the shared cell.
        }
        get_task.abort();
        // Best-effort session teardown; a failure here must not mask an
        // earlier error, and must not fail a clean EOF shutdown.
        if result.is_ok()
            && let Some(sid) = session.lock().await.clone()
        {
            let _ = client
                .delete(&self.url)
                .header("authorization", format!("Bearer {}", self.key))
                .header("mcp-session-id", &sid)
                .timeout(Duration::from_secs(10))
                .send()
                .await;
        }
        if let Err(e) = &result {
            tracing::error!(error = %e, "stdio bridge stdin loop failed");
        }
        result
    }

    async fn post_message(
        &self,
        client: &reqwest::Client,
        session: &std::sync::Arc<tokio::sync::Mutex<Option<String>>>,
        stdout: &std::sync::Arc<tokio::sync::Mutex<tokio::io::Stdout>>,
        line: &str,
    ) -> Result<(), FmcpError> {
        let sid = session.lock().await.clone();
        let mut req = client
            .post(&self.url)
            .header("authorization", format!("Bearer {}", self.key))
            .header("accept", ACCEPT)
            .header("content-type", "application/json")
            .body(line.to_owned());
        if let Some(s) = &sid {
            req = req.header("mcp-session-id", s);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| FmcpError::Internal(format!("stdio bridge POST failed: {e}")))?;
        if let Some(s) = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            *session.lock().await = Some(s.to_owned());
        }
        let status = resp.status();
        let ctype = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        if !status.is_success() && !status.is_redirection() {
            let text = resp.text().await.unwrap_or_default();
            return Err(FmcpError::Internal(format!(
                "stdio bridge POST returned HTTP {status}: {text}"
            )));
        }
        if ctype.contains("text/event-stream") {
            // Streamable HTTP answers requests with an SSE body that may
            // stay open while a server-initiated request awaits the
            // client's answer (which arrives on stdin): forwarding must not
            // block the stdin loop, so stream it on its own task. The task
            // ends when the body closes; errors are logged, not fatal —
            // the GET stream carries the same session traffic.
            let out = stdout.clone();
            tokio::spawn(async move {
                if let Err(e) = forward_sse_stream(resp, &out).await {
                    tracing::warn!(error = %e, "stdio bridge POST stream ended with error");
                }
            });
            Ok(())
        } else {
            let text = resp
                .text()
                .await
                .map_err(|e| FmcpError::Internal(format!("stdio bridge read body failed: {e}")))?;
            if text.trim().is_empty() {
                Ok(())
            } else {
                write_line(stdout, text.trim()).await
            }
        }
    }
}

/// Forward the `data:` payloads of a streaming SSE response to stdout as
/// complete events arrive; a trailing partial event is flushed as-is.
async fn forward_sse_stream(
    resp: reqwest::Response,
    stdout: &std::sync::Arc<tokio::sync::Mutex<tokio::io::Stdout>>,
) -> Result<(), FmcpError> {
    use futures_util::StreamExt;
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                buf.push_str(&String::from_utf8_lossy(&bytes));
                let complete: Vec<String> = {
                    let mut done = Vec::new();
                    let mut rest = buf.as_str();
                    while let Some(pos) = rest.find("\n\n") {
                        done.push(rest[..pos].to_owned());
                        rest = &rest[pos + 2..];
                    }
                    buf = rest.to_owned();
                    done
                };
                for event in &complete {
                    for payload in sse_data_payloads(event) {
                        write_line(stdout, &payload).await?;
                    }
                }
            }
            Err(e) => {
                return Err(FmcpError::Internal(format!(
                    "stdio bridge stream read failed: {e}"
                )));
            }
        }
    }
    for payload in sse_data_payloads(&buf) {
        write_line(stdout, &payload).await?;
    }
    Ok(())
}

async fn write_line(
    stdout: &std::sync::Arc<tokio::sync::Mutex<tokio::io::Stdout>>,
    line: &str,
) -> Result<(), FmcpError> {
    // stdout is the MCP channel: the trace goes to stderr, never stdout.
    tracing::trace!(line = %line, "stdio bridge forwarding to stdout");
    let mut out = stdout.lock().await;
    out.write_all(line.as_bytes())
        .await
        .map_err(|e| FmcpError::Internal(format!("stdio bridge stdout write failed: {e}")))?;
    out.write_all(b"\n")
        .await
        .map_err(|e| FmcpError::Internal(format!("stdio bridge stdout write failed: {e}")))?;
    out.flush()
        .await
        .map_err(|e| FmcpError::Internal(format!("stdio bridge stdout flush failed: {e}")))?;
    Ok(())
}

/// Extract the `data:` payloads of an SSE body (multi-line data joined with
/// `\n`, per SSE rules). Blank/comment lines are skipped.
fn sse_data_payloads(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in body.lines() {
        if line.is_empty() {
            if !current.is_empty() {
                out.push(current.join("\n"));
                current.clear();
            }
        } else if let Some(d) = line.strip_prefix("data:") {
            current.push(d.strip_prefix(' ').unwrap_or(d));
        }
    }
    if !current.is_empty() {
        out.push(current.join("\n"));
    }
    out
}

/// Long-lived GET stream: waits for a session id, then opens the streamable
/// GET and forwards every SSE `data:` payload to stdout. Runs until aborted
/// by `run` (stdin EOF) or the response body ends/errors, in which case it
/// logs and exits — the stdin loop still drives POSTs meanwhile.
async fn run_get_stream(
    client: reqwest::Client,
    url: &str,
    key: &str,
    session: std::sync::Arc<tokio::sync::Mutex<Option<String>>>,
    stdout: std::sync::Arc<tokio::sync::Mutex<tokio::io::Stdout>>,
) {
    use futures_util::StreamExt;

    let sid = loop {
        if let Some(s) = session.lock().await.clone() {
            break s;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let resp = match client
        .get(url)
        .header("authorization", format!("Bearer {key}"))
        .header("accept", "text/event-stream")
        .header("mcp-session-id", &sid)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "stdio bridge GET stream open failed");
            return;
        }
    };
    if !resp.status().is_success() {
        tracing::warn!(status = %resp.status(), "stdio bridge GET stream refused");
        return;
    }
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                buf.push_str(&String::from_utf8_lossy(&bytes));
                let complete: Vec<String> = {
                    let mut done = Vec::new();
                    let mut rest = buf.as_str();
                    while let Some(pos) = rest.find("\n\n") {
                        done.push(rest[..pos].to_owned());
                        rest = &rest[pos + 2..];
                    }
                    buf = rest.to_owned();
                    done
                };
                for event in &complete {
                    for payload in sse_data_payloads(event) {
                        if write_line(&stdout, &payload).await.is_err() {
                            return;
                        }
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "stdio bridge GET stream read failed");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StdioBridge;
    use super::sse_data_payloads;

    #[test]
    fn extracts_data_payloads() {
        let body = "event: message\ndata: {\"a\":1}\n\ndata: {\"b\":2}\ndata: part2\n\n: comment\n";
        assert_eq!(
            sse_data_payloads(body),
            vec!["{\"a\":1}".to_owned(), "{\"b\":2}\npart2".to_owned()]
        );
    }

    /// SEC-A5 wiring (G9): the bridge's own client reaches a loopback
    /// FMCP (initialize handshake against the echo fixture), and a LAN
    /// target is refused by the resolver until `--allow-cidrs` admits it.
    #[tokio::test]
    async fn bridge_client_reaches_loopback_and_gates_lan() {
        let ct = tokio_util::sync::CancellationToken::new();
        let echo_url = crate::fixture::spawn_echo_http(ct.clone(), None).await;
        // Fixture URL is {base}/mcp; the bridge takes the origin.
        let origin = echo_url.strip_suffix("/mcp").unwrap().to_owned();
        let bridge = StdioBridge::new(&origin, "fmk_test", None).unwrap();
        let client = bridge.guarded_client().unwrap();

        let resp = client
            .post(bridge.url.clone())
            .header("authorization", "Bearer fmk_test")
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"bridge-test","version":"0"}}}"#)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .expect("loopback initialize must be reachable");
        assert!(
            resp.status().is_success(),
            "initialize status: {}",
            resp.status()
        );
        ct.cancel();

        // LAN target without allowlist: run() refuses the fixed origin
        // before any dial. (reqwest/hyper bypass the custom resolver
        // for IP literals, so the bridge validates its one origin
        // against the policy up front — this is that gate.)
        let lan = StdioBridge::new("http://10.255.255.1:8080", "fmk_test", None).unwrap();
        let err = lan
            .run_with_stdin(tokio::io::empty())
            .await
            .expect_err("LAN origin without allowlist must be refused pre-dial");
        let msg = err.to_string();
        assert!(
            msg.contains("refusing target"),
            "refusal must come from pre-dial validation, got: {msg}"
        );

        // With the LAN CIDR allowlisted the origin passes validation;
        // an empty input stream is immediate EOF, so the loop exits
        // cleanly without reading the test process's real stdin — which
        // under a terminal never reaches EOF and would hang the suite.
        let lan_ok = StdioBridge::new("http://10.255.255.1:8080", "fmk_test", None)
            .unwrap()
            .with_allow_cidrs(vec![("10.0.0.0".parse().unwrap(), 8)]);
        lan_ok
            .run_with_stdin(tokio::io::empty())
            .await
            .expect("allowlisted LAN origin must pass pre-dial validation");
    }
}
