//! In-process echo MCP upstream for integration tests.
//!
//! Keeps every `rmcp` type inside `fmcp-mcp`: callers only see the bound URL
//! and a cancellation token. The optional required header lets tests verify
//! that stored API keys are actually sent (401 → `needs_reauth`).

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::serve::{Listener, ListenerExt};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParam, CallToolResult, Content, CreateMessageRequestParam, ErrorData,
    JsonObject, ListToolsResult, PaginatedRequestParam, Role, SamplingMessage, Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{Peer, RoleServer, tool, tool_router};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

/// Echo upstream whose served tool set is exactly `echo`.
#[derive(Clone)]
pub struct Echo {
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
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
        }
    }

    #[tool(description = "echoes the text argument back")]
    fn echo(&self, Parameters(args): Parameters<EchoArgs>) -> String {
        args.text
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
                .build(),
            ..Default::default()
        }
    }
}

/// 401 unless the request carries `name: value`; everything else passes.
async fn require_header(
    State(required): State<(String, String)>,
    req: Request,
    next: Next,
) -> Response {
    let ok = req
        .headers()
        .get(required.0.as_str())
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == required.1);
    if ok {
        next.run(req).await
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

/// Bind an in-process Streamable HTTP echo upstream on an ephemeral port.
/// `required_header = Some((name, value))` makes every request without that
/// exact header get a 401.
pub async fn spawn_echo_http(
    ct: CancellationToken,
    required_header: Option<(String, String)>,
) -> String {
    let mut router = echo_router();
    if let Some((name, value)) = required_header {
        router = router.layer(axum::middleware::from_fn_with_state(
            (name, value),
            require_header,
        ));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Match production main.rs: TCP_NODELAY on accepted connections.
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    format!("http://{addr}/mcp")
}

/// Stateful Streamable HTTP router serving the shared [`Echo`] handler.
fn echo_router() -> axum::Router {
    let service: StreamableHttpService<Echo, LocalSessionManager> = StreamableHttpService::new(
        || Ok(Echo::new()),
        Default::default(),
        StreamableHttpServerConfig {
            stateful_mode: true,
            sse_keep_alive: Some(Duration::from_secs(15)),
        },
    );
    axum::Router::new().nest_service("/mcp", service)
}

/// Shared state behind a [`Gate`]: whether the listener is serving, and the
/// cancellation token of every connection accepted while it was.
struct GateShared {
    running: AtomicBool,
    conns: Mutex<HashMap<u64, CancellationToken>>,
    next_id: AtomicU64,
}

/// Handle to a listener served under a gate (see [`serve_gated_at`]).
///
/// `stop()` makes the accept loop accept-then-close: every connection it
/// accepts while stopped is dropped immediately, so a client sees an
/// immediate EOF (never a refused connect and never a mid-flight cancel).
/// Live connections are closed at the same time. `resume()` accepts
/// normally again on the same bound port — no rebind, no listener churn.
pub struct Gate {
    shared: Arc<GateShared>,
    addr: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Gate {
    /// Close live connections and accept-then-close new ones.
    pub fn stop(&self) {
        let tokens: Vec<CancellationToken> = {
            let mut conns = self.shared.conns.lock().expect("gate conns lock");
            self.shared.running.store(false, Ordering::SeqCst);
            conns.drain().map(|(_, ct)| ct).collect()
        };
        for ct in tokens {
            ct.cancel();
        }
    }

    /// Accept normally again on the same listener.
    pub fn resume(&self) {
        let _conns = self.shared.conns.lock().expect("gate conns lock");
        self.shared.running.store(true, Ordering::SeqCst);
    }

    /// Bound loopback address of the listener.
    pub fn addr(&self) -> std::net::SocketAddr {
        self.addr
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.stop();
        self.task.abort();
    }
}

/// Accepted connection behind a [`Gate`]. Once its token is cancelled,
/// reads return EOF and writes fail with `BrokenPipe`, so an in-flight
/// client request fails fast with a transport error (never hangs).
struct GatedIo {
    inner: TcpStream,
    cancel: Pin<Box<WaitForCancellationFutureOwned>>,
    closed: bool,
    id: u64,
    shared: Arc<GateShared>,
}

impl Drop for GatedIo {
    fn drop(&mut self) {
        self.shared
            .conns
            .lock()
            .expect("gate conns lock")
            .remove(&self.id);
    }
}

impl AsyncRead for GatedIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.closed {
            return Poll::Ready(Ok(()));
        }
        if this.cancel.as_mut().poll(cx).is_ready() {
            this.closed = true;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for GatedIo {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if this.closed || this.cancel.as_mut().poll(cx).is_ready() {
            this.closed = true;
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "gated listener stopped",
            )));
        }
        Pin::new(&mut this.inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.closed {
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if this.closed || this.cancel.as_mut().poll(cx).is_ready() {
            this.closed = true;
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "gated listener stopped",
            )));
        }
        Pin::new(&mut this.inner).poll_write_vectored(cx, bufs)
    }
}

/// `axum::serve` listener that consults a [`Gate`] before serving each
/// accepted connection.
struct GatedListener {
    listener: TcpListener,
    shared: Arc<GateShared>,
}

impl Listener for GatedListener {
    type Io = GatedIo;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.listener.accept().await {
                Ok((stream, addr)) => {
                    let _ = stream.set_nodelay(true);
                    let mut conns = self.shared.conns.lock().expect("gate conns lock");
                    if !self.shared.running.load(Ordering::SeqCst) {
                        drop(conns);
                        // Accept-then-close: the client's connect succeeds
                        // and the request fails on immediate EOF.
                        drop(stream);
                        continue;
                    }
                    let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
                    let ct = CancellationToken::new();
                    conns.insert(id, ct.clone());
                    drop(conns);
                    return (
                        GatedIo {
                            inner: stream,
                            cancel: Box::pin(ct.cancelled_owned()),
                            closed: false,
                            id,
                            shared: self.shared.clone(),
                        },
                        addr,
                    );
                }
                Err(e) => {
                    tracing::warn!(error = %e, "gated listener accept failed");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

/// Serve `router` under a [`Gate`] on an already-bound listener.
pub fn serve_gated_at(listener: TcpListener, router: axum::Router) -> Gate {
    let addr = listener
        .local_addr()
        .expect("bound listener has an address");
    let shared = Arc::new(GateShared {
        running: AtomicBool::new(true),
        conns: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(0),
    });
    let listener = GatedListener {
        listener,
        shared: shared.clone(),
    };
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Gate { shared, addr, task }
}

/// Echo upstream behind a [`Gate`] on an ephemeral loopback port.
/// `stop()` accepts-then-closes; `resume()` serves again on the same port.
pub struct GatedEcho {
    url: String,
    gate: Gate,
}

impl GatedEcho {
    /// Bind an ephemeral port and start serving.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gate = serve_gated_at(listener, echo_router());
        let url = format!("http://{}/mcp", gate.addr());
        Self { url, gate }
    }

    /// The `/mcp` endpoint URL.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Bound loopback address.
    pub fn addr(&self) -> std::net::SocketAddr {
        self.gate.addr()
    }

    /// Stop serving accept-then-close (see [`Gate::stop`]).
    pub fn stop(&self) {
        self.gate.stop();
    }

    /// Resume serving on the same listener.
    pub fn resume(&self) {
        self.gate.resume();
    }
}

/// Echo upstream serving a fixed set of tool names (bench scale);
/// manual `ServerHandler` — dynamic names cannot use `#[tool]` statics.
/// Each tool echoes its `text` argument back; unknown names get
/// `method_not_found`.
#[derive(Clone)]
pub struct EchoN {
    names: Vec<String>,
}

impl EchoN {
    pub fn new(names: Vec<String>) -> Self {
        Self { names }
    }
}

impl rmcp::ServerHandler for EchoN {
    fn get_info(&self) -> rmcp::model::ServerInfo {
        rmcp::model::ServerInfo {
            capabilities: rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .build(),
            ..Default::default()
        }
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParam>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let schema: JsonObject = serde_json::from_value(serde_json::json!({
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
        }))
        .expect("static schema literal");
        let tools = self
            .names
            .iter()
            .map(|name| Tool {
                name: name.clone().into(),
                title: None,
                description: None,
                input_schema: Arc::new(schema.clone()),
                output_schema: None,
                annotations: None,
                icons: None,
                meta: None,
            })
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParam,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        if !self.names.iter().any(|n| n == request.name.as_ref()) {
            return Err(ErrorData::method_not_found::<
                rmcp::model::CallToolRequestMethod,
            >());
        }
        let text = request
            .arguments
            .as_ref()
            .and_then(|a| a.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned();
        Ok(CallToolResult::success(vec![Content::text(text)]))
    }
}

/// Bind an in-process Streamable HTTP echo-N upstream on an ephemeral
/// port. Binding mirrors `spawn_echo_http`: stateful Streamable HTTP,
/// `sse_keep_alive` 15 s, nested `/mcp`, graceful shutdown on `ct`.
pub async fn spawn_echo_n_http(ct: CancellationToken, names: Vec<String>) -> String {
    let service: StreamableHttpService<EchoN, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(EchoN::new(names.clone())),
        Default::default(),
        StreamableHttpServerConfig {
            stateful_mode: true,
            sse_keep_alive: Some(Duration::from_secs(15)),
        },
    );
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Match production main.rs: TCP_NODELAY on accepted connections.
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    format!("http://{addr}/mcp")
}

/// Upstream whose `sample_ask` tool asks the client to sample: the tool
/// result is `<prefix>:<sampled content text>`.
#[derive(Clone)]
pub struct RelayUpstream {
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
    prefix: &'static str,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
struct SampleArgs {
    /// prompt sent to the client
    text: String,
}

#[tool_router]
impl RelayUpstream {
    pub fn new(prefix: &'static str) -> Self {
        Self {
            tool_router: Self::tool_router(),
            prefix,
        }
    }

    #[tool(description = "asks the client to sample")]
    async fn sample_ask(
        &self,
        Parameters(args): Parameters<SampleArgs>,
        client: Peer<RoleServer>,
    ) -> Result<String, ErrorData> {
        let result = client
            .create_message(CreateMessageRequestParam {
                messages: vec![SamplingMessage {
                    role: Role::User,
                    content: Content::text(args.text.clone()),
                }],
                model_preferences: None,
                system_prompt: None,
                include_context: None,
                temperature: None,
                max_tokens: 64,
                stop_sequences: None,
                metadata: None,
            })
            .await
            .map_err(|e| ErrorData::internal_error(format!("sample failed: {e}"), None))?;
        let text = serde_json::to_value(&result.message.content)
            .ok()
            .and_then(|v| v.get("text").and_then(|t| t.as_str()).map(str::to_owned))
            .unwrap_or_default();
        Ok(format!("{}:{text}", self.prefix))
    }
}

#[rmcp::tool_handler(router = self.tool_router)]
impl rmcp::ServerHandler for RelayUpstream {
    fn get_info(&self) -> rmcp::model::ServerInfo {
        rmcp::model::ServerInfo {
            capabilities: rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .build(),
            ..Default::default()
        }
    }
}

/// Test-only fail-fast constructors for the SEC-01 guarded clients.
///
/// Production wiring uses the fallible `try_*` constructors and
/// surfaces a double TLS-build failure as a config error. Tests
/// and benches cannot thread a `Result` through every call site,
/// so the panicking unwrap lives here — behind the
/// `test-fixtures` feature — instead of on the public API, where
/// a future production caller could reintroduce a boot panic.
pub mod test_support {
    use std::sync::Arc;

    use crate::auth::{CredentialBackend, OAuthFlow, PendingAuthRegistry};
    use crate::manager::{ServerRepo, UpstreamManager};

    /// [`OAuthFlow::try_new`] unwrap for tests/benches.
    pub fn oauth_flow<B: CredentialBackend + 'static>(
        backend: B,
        pending: PendingAuthRegistry,
        public_base_url: Option<String>,
    ) -> OAuthFlow {
        OAuthFlow::try_new(backend, pending, public_base_url)
            .unwrap_or_else(|e| panic!("SEC-01 guarded OAuth client must build in tests: {e}"))
    }

    /// [`OAuthFlow::try_from_backend`] unwrap for tests/benches.
    pub fn oauth_flow_from_backend(
        backend: Arc<dyn CredentialBackend>,
        pending: PendingAuthRegistry,
        public_base_url: Option<String>,
    ) -> OAuthFlow {
        OAuthFlow::try_from_backend(backend, pending, public_base_url)
            .unwrap_or_else(|e| panic!("SEC-01 guarded OAuth client must build in tests: {e}"))
    }

    /// [`OAuthFlow::try_with_allowlist`] unwrap for tests/benches.
    pub fn oauth_flow_with_allowlist(
        backend: Arc<dyn CredentialBackend>,
        pending: PendingAuthRegistry,
        public_base_url: Option<String>,
        allow_cidrs: Vec<(std::net::IpAddr, u8)>,
    ) -> OAuthFlow {
        OAuthFlow::try_with_allowlist(backend, None, pending, public_base_url, allow_cidrs)
            .unwrap_or_else(|e| panic!("SEC-01 guarded OAuth client must build in tests: {e}"))
    }

    /// [`UpstreamManager::try_new`] unwrap for tests/benches.
    pub fn upstream_manager<R: ServerRepo>(
        repo: R,
        crypto: Arc<fmcp_core::crypto::Crypto>,
        oauth: Arc<OAuthFlow>,
    ) -> UpstreamManager<R> {
        UpstreamManager::try_new(repo, crypto, oauth)
            .unwrap_or_else(|e| panic!("SEC-01 guarded upstream client must build in tests: {e}"))
    }
}

/// Bind an in-process Streamable HTTP relay upstream on an ephemeral port.
pub async fn spawn_relay_http(ct: CancellationToken, prefix: &'static str) -> String {
    let service: StreamableHttpService<RelayUpstream, LocalSessionManager> =
        StreamableHttpService::new(
            move || Ok(RelayUpstream::new(prefix)),
            Default::default(),
            StreamableHttpServerConfig {
                stateful_mode: true,
                sse_keep_alive: Some(Duration::from_secs(15)),
            },
        );
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Match production main.rs: TCP_NODELAY on accepted connections.
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    format!("http://{addr}/mcp")
}

/// Bind an in-process legacy-SSE echo upstream on an ephemeral port; the
/// stored record's `url` is the returned `/sse` endpoint. Same tool set and
/// shutdown contract as [`spawn_echo_http`].
pub async fn spawn_echo_sse(ct: CancellationToken) -> String {
    use rmcp::transport::sse_server::{SseServer, SseServerConfig};
    let (sse, router) = SseServer::new(SseServerConfig {
        bind: "127.0.0.1:0".parse().expect("static loopback bind"),
        sse_path: "/sse".into(),
        post_path: "/message".into(),
        ct: ct.clone(),
        sse_keep_alive: Some(Duration::from_secs(15)),
    });
    let listener = tokio::net::TcpListener::bind(sse.config.bind)
        .await
        .expect("bind sse fixture");
    let addr = listener.local_addr().expect("sse fixture addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    let _service = sse.with_service(Echo::new);
    format!("http://{addr}/sse")
}

/// Path of the STDIO echo fixture binary. Cargo defines no compile-time
/// `CARGO_BIN_EXE_*` for a bin gated by `required-features`, so the path is
/// built from `CARGO_MANIFEST_DIR`: `<target>/<profile>/fmcp-test-echo-mcp`
/// in either the default `target/` or the `target/llvm-cov-target/` that
/// `cargo llvm-cov` builds into.
pub fn echo_stdio_bin() -> String {
    let profile = match std::env::var("PROFILE").as_deref() {
        Ok("release") => "release",
        _ => "debug",
    };
    let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root above crates/<crate>")
        .join("target");
    let candidates = [
        target.join(profile).join("fmcp-test-echo-mcp"),
        target
            .join("llvm-cov-target")
            .join(profile)
            .join("fmcp-test-echo-mcp"),
    ];
    let bin = candidates
        .into_iter()
        .find(|bin| bin.is_file())
        .expect("echo fixture binary missing; build it with `cargo build -p fmcp-mcp --features test-fixtures --bin fmcp-test-echo-mcp`");
    bin.to_string_lossy().into_owned()
}
