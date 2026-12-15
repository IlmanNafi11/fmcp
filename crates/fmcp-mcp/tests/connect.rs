//! Connectors (plan 02 task 3): three transports each list and call tools
//! against in-process upstreams; STDIO child death maps to
//! `UpstreamError::Unavailable` within 2 s; `RelayHandle` exposes the
//! server-initiated methods relay needs.
//!
//! JSON-own types: `rmcp` types never leave `fmcp-mcp`.

use std::time::Duration;

use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    tool, tool_router,
    transport::sse_server::{SseServer, SseServerConfig},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use fmcp_mcp::connect::runtime::RuntimeService;
use fmcp_mcp::connect::{AuthSecrets, Connector};

/// Host-only service kept alive for the scope of a test that connects
/// non-STDIO transports (runtime is ignored there) — tests must name
/// a runtime explicitly since the no-runtime `connect` shortcut was
/// removed.
fn host_only() -> RuntimeService {
    RuntimeService::host_only()
}

/// `Connector::connect_with` with a fresh relay, no shared client, and
/// an explicit host-only runtime — the migrated form of the removed
/// `Connector::connect` shortcut for HTTP/SSE tests.
async fn connect_host_only(
    rec: &McpServerRecord,
    secrets: &AuthSecrets,
    ct: CancellationToken,
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<fmcp_mcp::connect::UpstreamConnection, fmcp_mcp::error::UpstreamError> {
    let svc = host_only();
    Connector::connect_with(
        rec,
        secrets,
        ct,
        fmcp_mcp::connect::RelayClient::new(),
        None,
        allow_cidrs,
        Some(&svc),
    )
    .await
}
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};

/// Echo upstream used for streamable HTTP and SSE tests.
#[derive(Clone)]
pub struct Echo {
    tool_router: ToolRouter<Self>,
    /// Set when `hang` is entered, so the mid-call death test kills
    /// deterministically instead of sleeping a grace period.
    hang_entered: std::sync::Arc<tokio::sync::Notify>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EchoArgs {
    /// text echoed back
    pub text: String,
}

#[tool_router]
impl Echo {
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
            hang_entered: std::sync::Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// Shared handle so a test can await `hang` entry on the instance
    /// the service factory clones.
    pub fn hang_signal(&self) -> std::sync::Arc<tokio::sync::Notify> {
        self.hang_entered.clone()
    }

    #[tool(description = "echoes the text argument back")]
    fn echo(&self, Parameters(args): Parameters<EchoArgs>) -> String {
        args.text
    }

    #[tool(description = "returns an image content block")]
    fn echo_image(&self, Parameters(args): Parameters<EchoArgs>) -> rmcp::model::Content {
        let _ = &args;
        rmcp::model::Content::image("aGVsbG8=", "image/png")
    }

    /// Never replies on its own; the mid-call death test kills the
    /// server while this sleeps, after `hang_entered` fires. Backstop
    /// sleep only.
    #[tool(description = "hangs until cancelled (mid-call death test)")]
    async fn hang(&self) -> String {
        self.hang_entered.notify_waiters();
        tokio::time::sleep(Duration::from_secs(3600)).await;
        "unreachable".to_string()
    }
}

impl Default for Echo {
    fn default() -> Self {
        Self::new()
    }
}

#[rmcp::tool_handler(router = self.tool_router)]
impl rmcp::ServerHandler for Echo {
    fn get_info(&self) -> rmcp::model::ServerInfo {
        rmcp::model::ServerInfo {
            capabilities: rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
            ..Default::default()
        }
    }
}

fn record(transport: Transport, url: String) -> McpServerRecord {
    McpServerRecord {
        id: "srv-1".into(),
        slug: "echo".into(),
        name: "Echo".into(),
        transport,
        url: Some(url),
        command: None,
        args: vec![],
        env: Default::default(),
        auth_mode: AuthMode::None,
        auth_config: AuthConfig::default(),
        enabled: true,
        created_at: String::new(),
        updated_at: String::new(),
        verified_at: None,
    }
}

/// Bind an in-process Streamable HTTP echo upstream on an ephemeral port.
async fn spawn_streamable_upstream(ct: CancellationToken) -> String {
    let service: StreamableHttpService<Echo, LocalSessionManager> = StreamableHttpService::new(
        || Ok(Echo::new()),
        Default::default(),
        StreamableHttpServerConfig {
            stateful_mode: true,
            sse_keep_alive: Some(Duration::from_secs(15)),
        },
    );
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    format!("http://{addr}/mcp")
}

/// Bind an in-process SSE echo upstream on an ephemeral port.
async fn spawn_sse_upstream(ct: CancellationToken) -> String {
    let (sse, router) = SseServer::new(SseServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        sse_path: "/sse".into(),
        post_path: "/message".into(),
        ct: ct.clone(),
        sse_keep_alive: Some(Duration::from_secs(15)),
    });
    let listener = tokio::net::TcpListener::bind(sse.config.bind)
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    let _ct = sse.with_service(Echo::new);
    format!("http://{addr}/sse")
}

#[tokio::test]
async fn streamable_http_lists_and_calls() {
    let ct = CancellationToken::new();
    let url = spawn_streamable_upstream(ct.clone()).await;

    let rec = record(Transport::StreamableHttp, url);
    let conn = connect_host_only(&rec, &AuthSecrets::default(), CancellationToken::new(), &[])
        .await
        .expect("connect streamable http");

    let tools = conn.list_tools().await.expect("list tools");
    assert!(tools.iter().any(|t| t.name == "echo"), "tools: {tools:?}");

    let mut args = serde_json::Map::new();
    args.insert("text".into(), serde_json::Value::String("hi".into()));
    let out = conn.call_tool("echo", Some(args)).await.expect("call tool");
    assert!(!out.is_error);
    let text = out
        .content
        .iter()
        .find_map(|c| c.get("text").and_then(|v| v.as_str()))
        .expect("text content block");
    assert_eq!(text, "hi");

    conn.close().await;
    ct.cancel();
}

#[tokio::test]
async fn sse_lists_and_calls() {
    let ct = CancellationToken::new();
    let url = spawn_sse_upstream(ct.clone()).await;

    let rec = record(Transport::Sse, url);
    let conn = connect_host_only(&rec, &AuthSecrets::default(), CancellationToken::new(), &[])
        .await
        .expect("connect sse");

    let tools = conn.list_tools().await.expect("list tools");
    assert!(tools.iter().any(|t| t.name == "echo"), "tools: {tools:?}");

    let mut args = serde_json::Map::new();
    args.insert("text".into(), serde_json::Value::String("hi".into()));
    let out = conn.call_tool("echo", Some(args)).await.expect("call tool");
    assert!(!out.is_error);
    let text = out
        .content
        .iter()
        .find_map(|c| c.get("text").and_then(|v| v.as_str()))
        .expect("text content block");
    assert_eq!(text, "hi");

    conn.close().await;
    ct.cancel();
}

/// STDIO child death must not hang requests: call answers
/// `UpstreamError::Unavailable` within 2 s.
#[tokio::test]
async fn stdio_child_death_is_unavailable() {
    let rec = McpServerRecord {
        transport: Transport::Stdio,
        url: None,
        // Runtime lookup, not `env!`: Cargo does not define compile-time
        // `CARGO_BIN_EXE_*` for a bin gated by `required-features`, even
        // though this crate's dev-dependency enables `test-fixtures`.
        command: Some(
            std::env::var("CARGO_BIN_EXE_fmcp-test-echo-mcp")
                .expect("echo fixture binary built via test-fixtures dev-dependency"),
        ),
        ..record(Transport::Stdio, String::new())
    };
    let conn = connect_host_only(&rec, &AuthSecrets::default(), CancellationToken::new(), &[])
        .await
        .expect("connect stdio");

    let mut args = serde_json::Map::new();
    args.insert("text".into(), serde_json::Value::String("hi".into()));
    let out = conn.call_tool("echo", Some(args)).await.expect("call tool");
    assert_eq!(
        out.content
            .iter()
            .find_map(|c| c.get("text").and_then(|v| v.as_str())),
        Some("hi")
    );

    // Kill the child: the next call must fail fast, not hang.
    conn.kill_child().await;

    let mut args = serde_json::Map::new();
    args.insert("text".into(), serde_json::Value::String("again".into()));
    let started = std::time::Instant::now();
    let err = conn
        .call_tool("echo", Some(args))
        .await
        .expect_err("call must fail after child death");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Unavailable(_)),
        "got: {err:?}"
    );

    conn.close().await;
}

/// `RelayHandle` exposes the server-initiated surface (plan 03): sampling,
/// elicitation, roots, notifications. With no inbound peer installed the
/// calls fail cleanly (`client does not support sampling`) — never a hang.
#[tokio::test]
async fn relay_handle_surface_exists() {
    let ct = CancellationToken::new();
    let url = spawn_streamable_upstream(ct.clone()).await;

    let rec = record(Transport::StreamableHttp, url);
    let conn = connect_host_only(&rec, &AuthSecrets::default(), CancellationToken::new(), &[])
        .await
        .expect("connect");

    let relay = conn.relay();

    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let err = relay
            .create_message(serde_json::json!({
                "messages": [{"role": "user", "content": {"type": "text", "text": "hi"}}],
                "maxTokens": 10,
            }))
            .await
            .expect_err("no inbound peer installed");
        assert_eq!(err.code.0, -32603, "got: {err:?}");
        assert_eq!(err.message.as_ref(), "client does not support sampling");
        // M-4: elicitation without an inbound peer fails through the
        // same `inbound()` gate — clean error, never a hang.
        let elicit_err = relay
            .create_elicitation(serde_json::json!({
                "message": "need input",
                "requestedSchema": {"type": "object", "properties": {}}
            }))
            .await
            .expect_err("elicitation without inbound peer");
        assert_eq!(elicit_err.code.0, -32603, "got: {elicit_err:?}");
        assert_eq!(
            elicit_err.message.as_ref(),
            "client does not support sampling"
        );
        let roots_err = relay.list_roots().await.expect_err("no inbound peer");
        assert_eq!(roots_err.code.0, -32603);
    })
    .await;
    assert!(result.is_ok(), "relay methods must not hang");

    conn.close().await;
    ct.cancel();
}

/// M-3: upstream dies mid-call. `hang` never replies; cancelling the
/// server ct closes the transport while the call is in flight. The
/// client call must surface a mapped `UpstreamError` quickly — never
/// hang until the 120 s `call_tool` timeout, never panic.
#[tokio::test]
async fn upstream_death_mid_call_maps_to_unavailable_not_hang() {
    // Dedicated upstream whose serve task we can ABORT (hard kill):
    // graceful shutdown would wait for the in-flight `hang` SSE
    // stream, which is exactly the hang this test must not hide.
    let handler = Echo::new();
    let hang_entered = handler.hang_signal();
    let service: StreamableHttpService<Echo, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Default::default(),
        StreamableHttpServerConfig {
            stateful_mode: true,
            sse_keep_alive: Some(Duration::from_secs(15)),
        },
    );
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let rec = record(Transport::StreamableHttp, format!("http://{addr}/mcp"));
    let conn = connect_host_only(&rec, &AuthSecrets::default(), CancellationToken::new(), &[])
        .await
        .expect("connect");

    // Sanity: the instant tool works before the kill.
    let ok = conn
        .call_tool(
            "echo",
            Some(
                serde_json::json!({"text": "before"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .expect("echo before kill");
    assert!(!ok.is_error, "echo before kill must succeed: {ok:?}");
    let call_conn = std::sync::Arc::new(conn);
    let client_ct2 = call_conn.session_ct();
    let call = tokio::spawn(async move {
        call_conn
            .call_tool(
                "hang",
                Some(serde_json::json!({}).as_object().unwrap().clone()),
            )
            .await
    });
    // Deterministic rendezvous: kill only once `hang` is actually
    // running server-side — abort the serve task AND cancel the
    // client session ct (the `kill_child` path).
    tokio::time::timeout(Duration::from_secs(5), hang_entered.notified())
        .await
        .expect("hang tool never entered");
    server.abort();
    client_ct2.cancel();

    let err = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("call must not hang after upstream death")
        .expect("spawned call task")
        .expect_err("mid-call death must error, not succeed");
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Unavailable(_)),
        "mid-call death maps to Unavailable, got {err:?}"
    );
}

/// API-key auth lands on the wire: upstream without the key answers 401,
/// connector maps that to `UpstreamError::AuthRequired`.
#[tokio::test]
async fn api_key_auth_maps_401_to_auth_required() {
    let ct = CancellationToken::new();

    async fn guard(
        req: axum::extract::Request,
        next: axum::middleware::Next,
    ) -> axum::response::Response {
        let ok = req
            .headers()
            .get("x-echo-key")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == "sekret");
        if !ok {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        next.run(req).await
    }

    let service: StreamableHttpService<Echo, LocalSessionManager> = StreamableHttpService::new(
        || Ok(Echo::new()),
        Default::default(),
        StreamableHttpServerConfig::default(),
    );
    let router = axum::Router::new()
        .nest_service("/mcp", service)
        .layer(axum::middleware::from_fn(guard));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let serve_ct = ct.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { serve_ct.cancelled_owned().await })
            .await;
    });

    let rec = McpServerRecord {
        auth_mode: AuthMode::ApiKey,
        auth_config: AuthConfig {
            api_key: Some(fmcp_mcp::types::ApiKeyAuth {
                location: fmcp_mcp::types::ApiKeyLocation::Header,
                name: "x-echo-key".into(),
                value: "sekret".into(),
            }),
            ..Default::default()
        },
        ..record(Transport::StreamableHttp, format!("http://{addr}/mcp"))
    };

    // Right key: connects.
    let secrets = AuthSecrets {
        api_key: Some("sekret".into()),
        ..Default::default()
    };
    let conn = connect_host_only(&rec, &secrets, CancellationToken::new(), &[])
        .await
        .expect("connect with api key");
    conn.close().await;

    // Wrong key: 401 → AuthRequired.
    let wrong = AuthSecrets {
        api_key: Some("nope".into()),
        ..Default::default()
    };
    let err = connect_host_only(&rec, &wrong, CancellationToken::new(), &[])
        .await
        .expect_err("must fail with wrong key");
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::AuthRequired(_)),
        "got: {err:?}"
    );

    ct.cancel();
}

use axum::response::IntoResponse;

#[tokio::test]
async fn image_content_survives_call_tool_outcome() {
    let ct = CancellationToken::new();
    let url = spawn_streamable_upstream(ct.clone()).await;
    let rec = record(Transport::StreamableHttp, url);
    let conn = connect_host_only(&rec, &AuthSecrets::default(), CancellationToken::new(), &[])
        .await
        .expect("connect");
    assert!(
        conn.list_tools()
            .await
            .expect("list tools")
            .iter()
            .any(|t| t.name == "echo_image"),
        "fixture must serve echo_image"
    );
    let mut args = serde_json::Map::new();
    args.insert("text".into(), serde_json::Value::String("ignored".into()));
    let out = conn
        .call_tool("echo_image", Some(args))
        .await
        .expect("call");
    assert_eq!(
        out.content,
        vec![serde_json::json!({
            "type": "image",
            "data": "aGVsbG8=",
            "mimeType": "image/png"
        })],
        "image content must survive in MCP-standard shape: {:?}",
        out.content
    );
    conn.close().await;
    ct.cancel();
}

/// Bind a server that answers every request with `status` + `Location:
/// {target}` and counts hits. Used to prove redirects are never followed.
async fn spawn_redirector(
    ct: CancellationToken,
    status: axum::http::StatusCode,
    target: String,
) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let hits = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let location: axum::http::HeaderValue = target.parse().unwrap();
    let router = axum::Router::new().fallback(move |headers: axum::http::HeaderMap| {
        let counter = counter.clone();
        let location = location.clone();
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = headers;
            (
                status,
                [(axum::http::header::LOCATION, location)],
                "redirect",
            )
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    (format!("http://{addr}/mcp"), hits)
}

/// Guarded builders must never follow redirects: a 307 to a victim
/// target is returned as-is (Policy::none), so the target sees zero
/// connections. Following it would be an SSRF/open-redirect primitive
/// (upstream-controlled Location honored on every tool call).
#[tokio::test]
async fn guarded_client_never_follows_upstream_redirect() {
    use std::sync::atomic::Ordering;
    let ct = CancellationToken::new();
    let (target_url, target_hits) = spawn_redirector(
        ct.clone(),
        axum::http::StatusCode::OK,
        "http://127.0.0.1:1/never".into(),
    )
    .await;
    let (redir_url, _redir_hits) = spawn_redirector(
        ct.clone(),
        axum::http::StatusCode::TEMPORARY_REDIRECT,
        target_url.clone(),
    )
    .await;

    let client = fmcp_mcp::connect::guarded_client_builder(&[])
        .build()
        .expect("guarded client builds");
    let resp = client
        .get(&redir_url)
        .send()
        .await
        .expect("request completes without following");
    assert_eq!(
        resp.status(),
        axum::http::StatusCode::TEMPORARY_REDIRECT,
        "307 must surface verbatim, not be followed"
    );
    assert_eq!(
        target_hits.load(Ordering::SeqCst),
        0,
        "redirect target must never be contacted"
    );
    ct.cancel();
}

/// Spawn a counting OK server bound to loopback; returns its URL
/// under the given host label (`localhost` exercises the resolver
/// name path; the literal dial path bypasses custom resolvers).
async fn spawn_counting_ok(
    ct: CancellationToken,
    host_label: &str,
) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let hits = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let router = axum::Router::new().fallback(move || {
        let counter = counter.clone();
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
            "ok"
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    (format!("http://{host_label}:{port}/mcp"), hits)
}

/// A name-based dial through the guarded client must be resolved by
/// the SEC-01 resolver and reach the server: `localhost` is a DNS
/// *name* (reqwest consults the custom resolver; IP literals bypass
/// it), resolving to loopback on every host, which the policy
/// always permits ("loopback upstreams are legitimate"). The
/// resolver-in-the-dial-path discriminator (its "dns lookup failed"
/// prefix on unresolvable names) is pinned in `connect.rs`
/// `guarded_client_tests`; the refusal arm for non-global answers
/// stays pinned at the resolver level there too — staging it
/// end-to-end needs controlled DNS.
#[tokio::test]
async fn guarded_client_resolver_gates_name_dials() {
    use std::sync::atomic::Ordering;
    let ct = CancellationToken::new();
    let (url, hits) = spawn_counting_ok(ct.clone(), "localhost").await;

    let resp = fmcp_mcp::connect::guarded_client(&[])
        .expect("guarded client builds")
        .get(&url)
        .send()
        .await
        .expect("loopback name must connect through the resolver");
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "dial through the resolver must reach the server exactly once"
    );
    ct.cancel();
}

/// End-to-end: connecting to an upstream that always 307s must fail
/// (the MCP initialize POST gets a redirect, not a session) and the
/// redirect target must receive zero connections.
#[tokio::test]
async fn connector_fails_when_upstream_redirects() {
    use std::sync::atomic::Ordering;
    let ct = CancellationToken::new();
    let (target_url, target_hits) = spawn_redirector(
        ct.clone(),
        axum::http::StatusCode::OK,
        "http://127.0.0.1:1/never".into(),
    )
    .await;
    let (redir_url, _hits) = spawn_redirector(
        ct.clone(),
        axum::http::StatusCode::TEMPORARY_REDIRECT,
        target_url.clone(),
    )
    .await;

    let rec = record(Transport::StreamableHttp, redir_url);
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        connect_host_only(&rec, &AuthSecrets::default(), CancellationToken::new(), &[]),
    )
    .await;
    assert!(started.elapsed() < Duration::from_secs(10));
    let err = match result {
        Ok(Ok(_conn)) => panic!("connect via redirecting upstream must fail"),
        Ok(Err(e)) => e,
        Err(_) => panic!("connect must fail fast, not hang on redirects"),
    };
    assert!(
        matches!(
            err,
            fmcp_mcp::error::UpstreamError::Unavailable(_)
                | fmcp_mcp::error::UpstreamError::Config(_)
                | fmcp_mcp::error::UpstreamError::AuthRequired(_)
        ),
        "redirect failure must be a clean upstream error, got {err:?}"
    );
    assert_eq!(
        target_hits.load(Ordering::SeqCst),
        0,
        "redirect target must never be contacted"
    );
    ct.cancel();
}

/// Managed spawn path end-to-end: a digest-verified cache seeded
/// with the echo fixture behind current python shims (a uv-catalog
/// launcher absent from typical host PATHs, so the Managed branch —
/// not the host hit — resolves) must connect through
/// `connect_wrapped`'s Managed branch (per-server home creation,
/// env wiring, actual spawn) and answer tool calls. No network:
/// the cache-hit resolve path never fetches. The host-arch catalog
/// digest stands in for the marker (the fixture binary is not the
/// real uv release, but the marker contract — 64-hex digest — is
/// what the resolver checks). The shims are the exact pinned body
/// shape with the fixture binary substituted for `uv`: the
/// post-ensure shim-currency recheck (F1) rightly refuses a cache
/// whose `python` is an arbitrary binary, so the test models a
/// real refreshed cache instead.
#[tokio::test]
async fn managed_stdio_spawn_connects_and_calls_echo() {
    use fmcp_mcp::connect::runtime::{RuntimeService, catalog, host_arch, host_libc};

    let echo_bin = std::env::var("CARGO_BIN_EXE_fmcp-test-echo-mcp")
        .expect("echo fixture binary built via test-fixtures dev-dependency");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    // Pin the PATH search list empty: a host `python` that exists on
    // the runner's PATH would win resolution (documented precedence:
    // PATH hit beats managed) and spawn the real interpreter instead
    // of the fixture, hanging until the connect timeout. Pinning the
    // list keeps this test about the managed branch on every host.
    let svc = RuntimeService::for_test_enabled(&root).with_path_dirs(Vec::new());
    let arch = host_arch().expect("test host has a catalog arch");
    let libc = host_libc();
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let digest = rt
        .asset(arch, libc)
        .map(|a| a.sha256)
        .expect("test host flavor has a uv asset");
    let install = svc.install_dir(rt, arch, libc);
    std::fs::create_dir_all(install.join("bin")).unwrap();
    // Seeded caches model a trusted operator root: tighten the
    // whole chain to 0700 (tempfile parents inherit the host umask
    // — 0775 on many hosts — which the F1 chain gate rightly
    // refuses when group/other-writable at ANY depth).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for dir in [
            root.clone(),
            install.parent().unwrap().parent().unwrap().to_path_buf(),
            install.parent().unwrap().to_path_buf(),
            install.clone(),
            install.join("bin"),
        ] {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    // Real refreshed cache shape: `bin/uv` stands in for the real
    // uv binary (a wrapper that discards `run … python3` and execs
    // the echo fixture as the MCP server), and `python`/`python3`
    // carry the EXACT pinned shim body. The currency gate compares
    // byte-for-byte, so anything less would (rightly) be refused
    // into the ensure backfill / post-ensure recheck.
    {
        let uv_body = format!("#!/bin/sh\nshift 4\nexec {echo_bin} \"$@\"\n");
        std::fs::write(install.join("bin").join("uv"), uv_body).unwrap();
        const PINNED_SHIM: &str = "#!/bin/sh\nexec env UV_PYTHON_DOWNLOADS=never UV_NO_MANAGED_PYTHON=1 \"$(dirname \"$0\")/uv\" run --no-project --no-managed-python python3 \"$@\"\n";
        for name in ["python", "python3"] {
            std::fs::write(install.join("bin").join(name), PINNED_SHIM).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            for name in ["uv", "python", "python3"] {
                std::fs::set_permissions(
                    install.join("bin").join(name),
                    std::fs::Permissions::from_mode(0o755),
                )
                .unwrap();
            }
        }
    }
    std::fs::write(install.join(".ok"), format!("{digest}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(install.join(".ok"), std::fs::Permissions::from_mode(0o644))
            .unwrap();
    }

    let rec = McpServerRecord {
        transport: Transport::Stdio,
        url: None,
        command: Some("python".into()),
        ..record(Transport::Stdio, String::new())
    };
    let conn = Connector::connect_with(
        &rec,
        &AuthSecrets::default(),
        CancellationToken::new(),
        fmcp_mcp::connect::RelayClient::new(),
        None,
        &[],
        Some(&svc),
    )
    .await
    .expect("managed stdio connect");
    let tools = conn.list_tools().await.expect("list tools");
    assert!(tools.iter().any(|t| t.name == "echo"), "tools: {tools:?}");
    let mut args = serde_json::Map::new();
    args.insert("text".into(), serde_json::Value::String("hi".into()));
    let out = conn.call_tool("echo", Some(args)).await.expect("call tool");
    assert!(!out.is_error);
    // Managed branch creates the per-server home before spawn.
    let home = svc
        .per_server_home(&rec.id)
        .expect("managed service has per-server homes");
    assert!(home.join("tmp").is_dir(), "stdio home created: {home:?}");
    conn.close().await;
}
