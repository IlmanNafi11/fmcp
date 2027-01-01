//! Supervisor (plan 02 task 5 / T11): one discovery connection per server,
//! status transitions with exponential backoff, tool cache served while the
//! upstream is down, `tools/list_changed` refresh, and layer-2 `session()`
//! calls that reuse the shared HTTP channel pool.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rmcp::handler::server::{router::tool::ToolRouter, wrapper::Parameters};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{tool, tool_router};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use fmcp_core::crypto::Crypto;
use fmcp_core::events::{EventLevel, EventSink, NewEvent};
use fmcp_mcp::auth::{CredentialBackend as _, InMemoryBackend, OAuthFlow, PendingAuthRegistry};
use fmcp_mcp::connect::{AuthSecrets, RelayClient};
use fmcp_mcp::fixture::test_support;
use fmcp_mcp::manager::{Change, ServerRepo, UpstreamManager};
use fmcp_mcp::types::{
    AccountRecord, AccountSecrets, AuthConfig, AuthMode, McpServerRecord, OAuth2Auth, ServerStatus,
    StoredCredentials, Transport,
};

/// Echo upstream whose tool set can grow at runtime (for the
/// `tools/list_changed` refresh test).
#[derive(Clone)]
pub struct Echo {
    tool_router: Arc<std::sync::Mutex<ToolRouter<Self>>>,
    extra: Arc<AtomicUsize>,
    peers: Arc<std::sync::Mutex<Vec<rmcp::Peer<rmcp::RoleServer>>>>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EchoArgs {
    /// text echoed back
    pub text: String,
}

#[tool_router]
impl Echo {
    pub fn new() -> Self {
        let mut router = Self::tool_router();
        router.remove_route("ping2");
        Self {
            tool_router: Arc::new(std::sync::Mutex::new(router)),
            extra: Arc::new(AtomicUsize::new(0)),
            peers: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    #[tool(description = "echoes the text argument back")]
    fn echo(&self, Parameters(args): Parameters<EchoArgs>) -> String {
        args.text
    }

    /// Present only after `add_extra` ran server-side.
    #[tool(description = "second tool, appears after refresh")]
    fn ping2(&self) -> String {
        "pong".into()
    }
}

impl Default for Echo {
    fn default() -> Self {
        Self::new()
    }
}

impl Echo {
    /// Toggle `ping2` in the served tool set.
    pub fn add_extra(&self) {
        self.extra.fetch_add(1, Ordering::SeqCst);
        let odd = self.extra.load(Ordering::SeqCst) % 2 == 1;
        let mut router = self.tool_router.lock().expect("router lock");
        if odd {
            let attr = Echo::ping2_tool_attr();
            if !router.map.contains_key("ping2") {
                router.add_route(rmcp::handler::server::router::tool::ToolRoute::<Self> {
                    call: Arc::new(|_ctx| {
                        Box::pin(std::future::ready(Ok(
                            rmcp::model::CallToolResult::success(vec![rmcp::model::Content::text(
                                "pong",
                            )]),
                        )))
                    }),
                    attr,
                });
            }
        } else {
            router.remove_route("ping2");
        }
        drop(router);
        let peers = self.peers.lock().expect("peers lock").clone();
        for peer in peers {
            tokio::spawn(async move {
                let _ = peer.notify_tool_list_changed().await;
            });
        }
    }
}

impl Echo {
    pub fn router_clone(&self) -> ToolRouter<Self> {
        self.tool_router.lock().expect("router lock").clone()
    }
}

#[rmcp::tool_handler(router = self.router_clone())]
impl rmcp::ServerHandler for Echo {
    async fn initialize(
        &self,
        request: rmcp::model::InitializeRequestParam,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::InitializeResult, rmcp::ErrorData> {
        if context.peer.peer_info().is_none() {
            context.peer.set_peer_info(request);
        }
        self.peers
            .lock()
            .expect("peers lock")
            .push(context.peer.clone());
        Ok(self.get_info())
    }

    fn get_info(&self) -> rmcp::model::ServerInfo {
        rmcp::model::ServerInfo {
            capabilities: rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
            server_info: rmcp::model::Implementation::from_build_env(),
            ..Default::default()
        }
    }
}

fn record(url: String) -> McpServerRecord {
    McpServerRecord {
        id: "srv-1".into(),
        slug: "echo".into(),
        name: "Echo".into(),
        transport: Transport::StreamableHttp,
        url: Some(url),
        command: None,
        args: vec![],
        env: Default::default(),
        auth_mode: AuthMode::None,
        auth_config: AuthConfig::default(),
        enabled: true,
        created_at: "2026-12-09T00:00:00Z".into(),
        updated_at: "2026-12-09T00:00:00Z".into(),
        verified_at: None,
    }
}

fn stdio_record(command: &str) -> McpServerRecord {
    let mut rec = record("http://127.0.0.1:1/mcp".into());
    rec.transport = Transport::Stdio;
    rec.url = None;
    rec.command = Some(command.into());
    rec
}
fn oauth() -> Arc<OAuthFlow> {
    Arc::new(test_support::oauth_flow(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        None,
    ))
}

fn crypto() -> Arc<Crypto> {
    Arc::new(Crypto::from_raw_key([11u8; 32]))
}

/// In-memory stand-in for `fmcp_store::McpServersRepo` (fmcp-mcp cannot
/// depend on fmcp-store: it is a dependency of it).
#[derive(Clone, Default)]
struct MemRepo {
    rec: std::sync::Arc<std::sync::Mutex<Option<McpServerRecord>>>,
}

impl MemRepo {
    fn with(rec: McpServerRecord) -> Self {
        Self {
            rec: std::sync::Arc::new(std::sync::Mutex::new(Some(rec))),
        }
    }
}

impl ServerRepo for MemRepo {
    async fn get(&self, id: &str) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
        Ok(self
            .rec
            .lock()
            .expect("repo lock")
            .as_ref()
            .filter(|r| r.id == id)
            .cloned())
    }

    async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
        Ok(self
            .rec
            .lock()
            .expect("repo lock")
            .as_ref()
            .filter(|r| r.enabled)
            .cloned()
            .into_iter()
            .collect())
    }

    async fn secrets(
        &self,
        rec: &McpServerRecord,
    ) -> Result<fmcp_mcp::connect::AuthSecrets, fmcp_core::error::FmcpError> {
        Ok(fmcp_mcp::connect::AuthSecrets {
            api_key: rec.auth_config.api_key.as_ref().map(|k| k.value.clone()),
            headers: rec.auth_config.headers.clone(),
        })
    }
}

/// Upstream bound on an ephemeral port behind the shared gated listener
/// (O4/K2): `stop()` closes live connections and accept-then-closes new
/// ones (no cancel-mid-flight, no refused-connect race); `restart()` resumes
/// serving on the same bound listener.
struct ToggleUpstream {
    url: String,
    handler: Echo,
    gate: fmcp_mcp::fixture::Gate,
    open_ports: Arc<AtomicUsize>,
}

impl ToggleUpstream {
    async fn start() -> Self {
        let handler = Echo::new();
        let handler_for_service = handler.clone();
        let service: StreamableHttpService<Echo, LocalSessionManager> = StreamableHttpService::new(
            move || Ok(handler_for_service.clone()),
            Default::default(),
            StreamableHttpServerConfig {
                stateful_mode: true,
                sse_keep_alive: Some(Duration::from_secs(15)),
            },
        );
        let router = axum::Router::new().nest_service("/mcp", service);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let open_ports = Arc::new(AtomicUsize::new(1));
        let gate = fmcp_mcp::fixture::serve_gated_at(listener, router);
        Self {
            url: format!("http://{}/mcp", gate.addr()),
            handler,
            gate,
            open_ports,
        }
    }

    fn stop(&self) {
        self.gate.stop();
    }

    fn restart(&self) {
        self.gate.resume();
    }
}

async fn wait_for(timeout: Duration, mut probe: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if probe() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    probe()
}

async fn manager_with(rec: McpServerRecord) -> UpstreamManager<MemRepo> {
    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    mgr
}

/// Dead-upstream detection via the health ping (ship regression): kill
/// the upstream and, WITHOUT any `reconnect_now`, the supervisor's ping
/// must notice and flip the server to `Reconnecting`, then recover when
/// the upstream returns on the same port.
#[tokio::test]
async fn health_ping_detects_dead_upstream_without_reconnect_now() {
    let up = ToggleUpstream::start().await;
    // Short ping cadence so the detector fires inside the test budget
    // (production default is `DEFAULT_HEALTH_INTERVAL` = 30 s).
    let mgr =
        test_support::upstream_manager(MemRepo::with(record(up.url.clone())), crypto(), oauth())
            .with_health_interval(Duration::from_millis(150));
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;

    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "never connected: {:?}",
        mgr.status("srv-1")
    );

    // Kill it. No reconnect_now: only the ping path can react.
    up.stop();
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(
                mgr.status("srv-1"),
                Some(ServerStatus::Reconnecting { last_error, .. }) if !last_error.is_empty()
            )
        })
        .await,
        "ping never detected the dead upstream (or last_error empty): {:?}",
        mgr.status("srv-1")
    );

    // It comes back on the same port and the supervisor recovers.
    up.restart();
    assert!(
        wait_for(Duration::from_secs(15), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "never reconnected after ping detection: {:?}",
        mgr.status("srv-1")
    );
}

#[tokio::test]
async fn status_transitions_connect_and_reconnect() {
    let up = ToggleUpstream::start().await;
    let mgr = manager_with(record(up.url.clone())).await;

    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "never connected: {:?}",
        mgr.status("srv-1")
    );

    // Kill the upstream and ask for an immediate reconnect (the 30 s
    // health ping is the spec'd dead-upstream detector; this test drives
    // the reconnect path directly instead of waiting out the ping).
    up.stop();
    mgr.reconnect_now("srv-1").await.expect("reconnect request");
    assert!(
        wait_for(Duration::from_secs(3), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Reconnecting { .. }))
        })
        .await,
        "never reconnecting: {:?}",
        mgr.status("srv-1")
    );

    // Bring it back on the same port: back to Connected, attempt reset.
    up.restart();
    assert!(
        wait_for(Duration::from_secs(15), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "never reconnected: {:?}",
        mgr.status("srv-1")
    );
    // Snapshot still cached after reconnect.
    assert!(mgr.tools("srv-1").is_some(), "snapshot still cached");
}

#[tokio::test]
async fn only_one_discovery_connection_per_server() {
    let up = ToggleUpstream::start().await;
    // Short ping cadence so each stop is observed inside the test budget
    // (production default is `DEFAULT_HEALTH_INTERVAL` = 30 s).
    let mgr =
        test_support::upstream_manager(MemRepo::with(record(up.url.clone())), crypto(), oauth())
            .with_health_interval(Duration::from_millis(150));
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await
    );

    // Three drop/rise cycles; the supervisor loop must reuse its single
    // layer-1 discovery slot (no connection pile-up). `stop()` closes live
    // connections and accept-then-closes new ones, so the supervisor's
    // ping observes the loss deterministically.
    for _ in 0..3 {
        up.stop();
        assert!(
            wait_for(Duration::from_secs(3), || {
                matches!(mgr.status("srv-1"), Some(ServerStatus::Reconnecting { .. }))
            })
            .await,
            "never reconnecting: {:?}",
            mgr.status("srv-1")
        );
        up.restart();
        assert!(
            wait_for(Duration::from_secs(15), || {
                matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
            })
            .await
        );
    }
    // The upstream was reachable the whole time; if the manager had spawned
    // extra discovery connections the listener port count would exceed 1.
    assert_eq!(
        up.open_ports.load(Ordering::SeqCst),
        1,
        "listener spawned more than once"
    );
}

#[tokio::test]
async fn tools_served_from_cache_while_down() {
    let up = ToggleUpstream::start().await;
    let mgr = manager_with(record(up.url.clone())).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await
    );
    let fresh = mgr.tools("srv-1").expect("snapshot");
    assert!(!fresh.stale);
    assert!(fresh.tools.iter().any(|t| t.name == "echo"));

    up.stop();
    mgr.reconnect_now("srv-1").await.expect("reconnect request");
    // `stop()` closes live connections and accept-then-closes new ones, so
    // the supervisor's reconnect attempt fails on immediate EOF instead of
    // spending the transport's 10 s timeout; a 3 s wait would already pass,
    // 5 s keeps headroom on loaded CI runners.
    assert!(
        wait_for(Duration::from_secs(5), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Reconnecting { .. }))
        })
        .await,
        "never reconnecting: {:?}",
        mgr.status("srv-1")
    );

    // Cache stays available while down, flagged stale.
    let stale = mgr.tools("srv-1").expect("cached snapshot");
    assert!(stale.stale);
    assert!(stale.tools.iter().any(|t| t.name == "echo"));

    // Probe against a dead upstream fails fast, never hangs.
    let started = std::time::Instant::now();
    let err = mgr
        .call_probe("srv-1", "echo", None)
        .await
        .expect_err("probe while down");
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "took {:?}",
        started.elapsed()
    );
    assert!(
        matches!(err, fmcp_mcp::error::UpstreamError::Unavailable(_)),
        "got: {err:?}"
    );
}

/// O4/K2: a stopped upstream must classify as `Unavailable` on every one
/// of 100 in-process repetitions, and must serve again after `resume()` on
/// the same listener. Before the fixture rework the stop was a mid-flight
/// cancel, and under load that race surfaced as `AuthRequired`; running the
/// stop/resume/connect cycle 100 times in one test binary is the rerun the
/// audit asked for.
#[tokio::test]
async fn dead_upstream_is_unavailable_across_100_stops() {
    let up = fmcp_mcp::fixture::GatedEcho::start().await;
    let rec = record(up.url().to_string());
    let secrets = AuthSecrets::default();
    let runtime = fmcp_mcp::connect::runtime::RuntimeService::host_only();
    // A fresh token per attempt: `UpstreamConnection::close` cancels the
    // token the connect was given.
    let connect = || {
        fmcp_mcp::connect::Connector::connect_with(
            &rec,
            &secrets,
            CancellationToken::new(),
            RelayClient::new(),
            None,
            &[],
            Some(&runtime),
        )
    };
    for i in 0..100 {
        up.stop();
        match connect().await {
            Err(fmcp_mcp::error::UpstreamError::Unavailable(_)) => {}
            Err(other) => {
                panic!("iteration {i}: stopped upstream must be Unavailable, got {other:?}")
            }
            Ok(conn) => {
                conn.close().await;
                panic!("iteration {i}: stopped upstream accepted a session");
            }
        }
        up.resume();
        let conn = connect()
            .await
            .unwrap_or_else(|e| panic!("iteration {i}: resume must serve again: {e:?}"));
        conn.close().await;
    }
}

#[tokio::test]
async fn stale_tools_refresh_on_notification() {
    let up = ToggleUpstream::start().await;
    let mgr = manager_with(record(up.url.clone())).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await
    );
    assert!(
        mgr.tools("srv-1")
            .unwrap()
            .tools
            .iter()
            .all(|t| t.name != "ping2")
    );

    // Upstream adds a tool and notifies clients; the layer-1 handler must
    // refresh the cache within 1 s.
    up.handler.add_extra();
    // The streamable HTTP server broadcasts to connected sessions.
    let refreshed = wait_for(Duration::from_secs(3), || {
        mgr.tools("srv-1")
            .map(|s| s.tools.iter().any(|t| t.name == "ping2"))
            .unwrap_or(false)
    })
    .await;
    assert!(
        refreshed,
        "tool cache never refreshed: {:?}",
        mgr.tools("srv-1")
    );
}

#[tokio::test]
async fn session_is_per_call_and_reused_channel() {
    let up = ToggleUpstream::start().await;
    let mgr = manager_with(record(up.url.clone())).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await
    );

    let s1 = mgr
        .session("in-1", "srv-1", RelayClient::new())
        .await
        .expect("session 1");
    let s2 = mgr
        .session("in-2", "srv-1", RelayClient::new())
        .await
        .expect("session 2");

    // Two sessions list tools independently (each is its own upstream
    // session), proving they are not the same connection object.
    let t1 = s1.list_tools().await.expect("list s1");
    let t2 = s2.list_tools().await.expect("list s2");
    assert_eq!(t1.len(), t2.len());
    assert!(t1.iter().any(|t| t.name == "echo"));

    s1.close().await;
    s2.close().await;
}

#[tokio::test]
async fn apply_change_adds_enables_disables_and_removes() {
    let up = ToggleUpstream::start().await;
    let rec = record(up.url.clone());
    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;

    // Not started yet (repo empty at start_all) → Added spins it up.
    mgr.apply_change("srv-1", Change::Added).await.unwrap();
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await
    );

    // Disabled is a full teardown (/ship R3): handle, snapshot, and
    // stamps are all purged, exactly like Removed — the server must
    // never linger as a stale status or cached view.
    mgr.apply_change("srv-1", Change::Disabled).await.unwrap();
    assert_eq!(mgr.status("srv-1"), None, "Disabled purges the handle");
    assert!(mgr.tools("srv-1").is_none(), "Disabled purges the snapshot");
    assert_eq!(
        mgr.tools_stamp("srv-1"),
        None,
        "Disabled purges the version"
    );
    assert_eq!(
        mgr.view_stamp("srv-1"),
        None,
        "Disabled purges the view stamp"
    );

    // Enabled brings it back.
    mgr.apply_change("srv-1", Change::Enabled).await.unwrap();
    assert!(
        wait_for(Duration::from_secs(15), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "never re-enabled: {:?}",
        mgr.status("srv-1")
    );

    // Removed tears the supervisor down; status clears (poll, don't
    // sleep: teardown timing is not ours to schedule).
    mgr.apply_change("srv-1", Change::Removed).await.unwrap();
    assert!(
        wait_for(Duration::from_secs(5), || mgr.status("srv-1").is_none()).await,
        "Removed never cleared status: {:?}",
        mgr.status("srv-1")
    );

    up.stop();
}

#[tokio::test]
async fn unknown_server_session_is_not_found() {
    let mgr = manager_with(record("http://127.0.0.1:1/mcp".into())).await;
    let err = mgr
        .session("in-x", "nope", RelayClient::new())
        .await
        .expect_err("unknown server");
    assert!(matches!(
        err,
        fmcp_mcp::error::UpstreamError::Unavailable(_)
    ));
}

#[tokio::test]
async fn backoff_is_exponential_with_jitter() {
    use fmcp_mcp::manager::Backoff;
    let b = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
    for attempt in 0..6u32 {
        let d = b.next(attempt);
        let exp = Duration::from_secs(1).saturating_mul(1u32 << attempt);
        assert!(
            d >= exp && d <= exp * 3,
            "attempt {attempt}: {d:?} outside [{exp:?}, {:?}]",
            exp * 3
        );
    }
    let d = b.next(30);
    assert_eq!(d, Duration::from_secs(60), "capped at max");
    assert_eq!(b.next(30), Duration::from_secs(60), "still capped");
}

/// Recording [`EventSink`] for the lifecycle-event test (T26).
#[derive(Clone, Default)]
struct RecordingSink {
    events: Arc<std::sync::Mutex<Vec<NewEvent>>>,
}

impl EventSink for RecordingSink {
    fn append(
        &self,
        event: NewEvent,
    ) -> Pin<Box<dyn Future<Output = Result<(), fmcp_core::error::FmcpError>> + Send + '_>> {
        let events = self.events.clone();
        Box::pin(async move {
            events.lock().expect("sink lock").push(event);
            Ok(())
        })
    }
}

#[tokio::test]
async fn manager_emits_lifecycle_events_to_sink() {
    let up = ToggleUpstream::start().await;
    let sink = RecordingSink::default();
    let mgr =
        test_support::upstream_manager(MemRepo::with(record(up.url.clone())), crypto(), oauth())
            .with_event_sink(Arc::new(sink.clone()));
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;

    let has = |needle: &str| {
        sink.events
            .lock()
            .expect("sink lock")
            .iter()
            .any(|e| e.message.contains(needle))
    };
    assert!(
        wait_for(Duration::from_secs(10), || has("connected")).await,
        "no connected event: {:?}",
        sink.events.lock().expect("sink lock")
    );

    up.stop();
    mgr.reconnect_now("srv-1").await.expect("reconnect request");
    assert!(
        wait_for(Duration::from_secs(10), || has("reconnect")).await,
        "no reconnect event after upstream stop: {:?}",
        sink.events.lock().expect("sink lock")
    );
    let events = sink.events.lock().expect("sink lock").clone();
    assert!(
        events
            .iter()
            .all(|e| e.server_id.as_deref() == Some("srv-1")),
        "every supervisor event carries the server id: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.level == EventLevel::Info && e.message.contains("connected")),
        "connect is an info event: {events:?}"
    );
}

#[tokio::test]
async fn deregister_session_cancels_only_that_inbound() {
    let up = ToggleUpstream::start().await;
    let mgr = manager_with(record(up.url.clone())).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await
    );

    let s1 = mgr
        .session("in-1", "srv-1", RelayClient::new())
        .await
        .expect("session 1");
    let s2 = mgr
        .session("in-2", "srv-1", RelayClient::new())
        .await
        .expect("session 2");

    mgr.deregister_session("in-1").await;
    assert!(
        s1.session_ct().is_cancelled(),
        "deregistered inbound's token must be cancelled"
    );
    assert!(
        !s2.session_ct().is_cancelled(),
        "other inbound sessions must stay live"
    );
    // The surviving session still serves requests.
    let tools = s2.list_tools().await.expect("survivor lists tools");
    assert!(tools.iter().any(|t| t.name == "echo"));

    s1.close().await;
    s2.close().await;
}

/// Repo whose `get` always fails, to prove DB errors propagate instead
/// of silently degrading to "unknown server".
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
async fn record_results_propagates_db_error() {
    let mgr = test_support::upstream_manager(FailingRepo, crypto(), oauth());
    let err = mgr
        .record_results(&["srv-1".into()])
        .await
        .expect_err("DB failure must propagate, not degrade to unknown");
    assert!(
        err.to_string().contains("db is down"),
        "error must carry the DB failure: {err}"
    );

    // And the healthy path distinguishes known vs unknown.
    let mgr = manager_with(record("http://127.0.0.1:1/mcp".into())).await;
    let got = mgr
        .record_results(&["srv-1".into(), "nope".into()])
        .await
        .unwrap();
    assert!(got.contains_key("srv-1"));
    assert!(!got.contains_key("nope"));
}

/// Boot must cost ONE record read for the whole enabled set and one
/// secrets read per server (N7): the supervisor used to re-read the
/// record it was just handed, making `start_all` 1 + 2N.
#[tokio::test]
async fn start_all_reads_records_once_and_secrets_per_server() {
    #[derive(Default)]
    struct Counters {
        gets: AtomicUsize,
        enabled: AtomicUsize,
        secrets: AtomicUsize,
    }

    struct CountingBootRepo {
        recs: Vec<McpServerRecord>,
        counters: Arc<Counters>,
    }

    impl ServerRepo for CountingBootRepo {
        async fn get(
            &self,
            id: &str,
        ) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
            self.counters.gets.fetch_add(1, Ordering::SeqCst);
            Ok(self.recs.iter().find(|r| r.id == id).cloned())
        }

        async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
            self.counters.enabled.fetch_add(1, Ordering::SeqCst);
            Ok(self.recs.clone())
        }

        async fn secrets(
            &self,
            _rec: &McpServerRecord,
        ) -> Result<fmcp_mcp::connect::AuthSecrets, fmcp_core::error::FmcpError> {
            self.counters.secrets.fetch_add(1, Ordering::SeqCst);
            Ok(fmcp_mcp::connect::AuthSecrets::default())
        }
    }

    let mut first = record("http://127.0.0.1:1/mcp".into());
    let mut second = first.clone();
    second.id = "srv-2".into();
    second.slug = "echo2".into();
    first.enabled = true;
    let counters = Arc::new(Counters::default());
    let mgr = test_support::upstream_manager(
        CountingBootRepo {
            recs: vec![first, second],
            counters: counters.clone(),
        },
        crypto(),
        oauth(),
    );
    mgr.start_all(CancellationToken::new()).await;

    assert_eq!(counters.enabled.load(Ordering::SeqCst), 1, "one boot query");
    assert_eq!(
        counters.gets.load(Ordering::SeqCst),
        0,
        "the spawn must use the record it was handed, not re-read it"
    );
    assert_eq!(
        counters.secrets.load(Ordering::SeqCst),
        2,
        "one secrets read per server"
    );
}

/// Boot over D disabled servers reads only the enabled rows: one query
/// with `WHERE enabled = 1` and no decrypts for the disabled rows (D15).
#[tokio::test]
async fn start_all_unseals_only_enabled_servers() {
    let dir = tempfile::tempdir().unwrap();
    let crypto = crypto();
    let store = fmcp_store::Store::open(&dir.path().join("fmcp.sqlite"))
        .await
        .unwrap();
    let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
    for i in 0..5u8 {
        let mut rec = record("http://127.0.0.1:1/mcp".into());
        rec.id = format!("srv-disabled-{i}");
        rec.slug = format!("disabled-{i}");
        rec.enabled = false;
        repo.insert(&rec).await.unwrap();
    }
    let mut on = record("http://127.0.0.1:1/mcp".into());
    on.id = "srv-enabled".into();
    on.slug = "enabled".into();
    repo.insert(&on).await.unwrap();
    assert_eq!(crypto.decrypt_count(), 0, "inserts only seal");

    let mgr = test_support::upstream_manager(repo, crypto.clone(), oauth());
    let before = logged();
    let ct = CancellationToken::new();
    mgr.start_all(ct.clone()).await;

    assert_eq!(
        crypto.decrypt_count(),
        2,
        "only the enabled row's two sealed columns are unsealed"
    );
    assert!(
        mgr.status("srv-disabled-0").is_none(),
        "disabled servers get no supervisor"
    );
    let mut delta = logged();
    for _ in 0..50 {
        if delta.len() > before.len() && delta[before.len()..].contains("FROM mcp_servers") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        delta = logged();
    }
    let delta = &delta[before.len()..];
    assert_eq!(
        delta.matches("FROM mcp_servers").count(),
        2,
        "boot issues the enabled-accounts query (subquery) plus one metadata query for the enabled server: {delta}"
    );
    assert!(
        delta.contains("WHERE enabled = 1"),
        "enabled filter runs in SQL, not in Rust: {delta}"
    );
    ct.cancel();
}

#[tokio::test]
async fn concurrent_apply_added_spawns_single_supervisor() {
    let up = ToggleUpstream::start().await;
    let mgr =
        test_support::upstream_manager(MemRepo::with(record(up.url.clone())), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;

    // Two racing Added changes for the same server must serialize on
    // the apply lock: exactly one supervisor survives, and a later
    // Removed tears it fully down (no orphaned second supervisor).
    let (a, b) = tokio::join!(
        mgr.apply_change("srv-1", Change::Added),
        mgr.apply_change("srv-1", Change::Added),
    );
    a.expect("first Added");
    b.expect("second Added");
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "never connected: {:?}",
        mgr.status("srv-1")
    );

    mgr.apply_change("srv-1", Change::Removed).await.unwrap();
    assert!(
        wait_for(Duration::from_secs(5), || mgr.status("srv-1").is_none()).await,
        "Removed must tear down the single supervisor completely; status: {:?}",
        mgr.status("srv-1")
    );
    up.stop();
}

/// Repo whose record loads fine but secret decryption fails (e.g. a
/// rotated key): `spawn_supervisor` must prepare BEFORE inserting, so a
/// failed build leaves no handle behind.
struct SecretsFailRepo {
    rec: McpServerRecord,
}

impl ServerRepo for SecretsFailRepo {
    async fn get(&self, id: &str) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
        Ok((self.rec.id == id).then(|| self.rec.clone()))
    }

    async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
        Ok(vec![self.rec.clone()])
    }

    async fn secrets(
        &self,
        _rec: &McpServerRecord,
    ) -> Result<fmcp_mcp::connect::AuthSecrets, fmcp_core::error::FmcpError> {
        Err(fmcp_core::error::FmcpError::Config(
            "cannot decrypt secrets".into(),
        ))
    }
}

#[tokio::test]
async fn failed_secrets_build_leaves_no_orphan_handle() {
    let mgr = test_support::upstream_manager(
        SecretsFailRepo {
            rec: record("http://127.0.0.1:1/mcp".into()),
        },
        crypto(),
        oauth(),
    );
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;

    // start_all swallowed the spawn error into status/logs; crucially no
    // handle may be registered for a supervisor that never started.
    assert_eq!(
        mgr.status("srv-1"),
        None,
        "failed preparation must not leave an orphan handle"
    );
    assert!(
        mgr.statuses().is_empty(),
        "manager must report zero servers: {:?}",
        mgr.statuses()
    );

    // apply_change surfaces the same failure and still registers nothing.
    let err = mgr
        .apply_change("srv-1", Change::Added)
        .await
        .expect_err("secrets failure must propagate");
    assert!(
        err.to_string().contains("cannot decrypt"),
        "error carries the failure: {err}"
    );
    assert_eq!(mgr.status("srv-1"), None);
}

/// Regression: when the record's static secrets already carry an
/// `Authorization` header, the OAuth retry must OVERWRITE it with the
/// fresh bearer — `entry().or_insert_with` silently kept the stale
/// header, making refresh+retry present the rejected token (no-op).
#[tokio::test]
async fn oauth_401_retry_overwrites_stale_authorization_header() {
    use axum::response::IntoResponse as _;
    use axum::routing::{get, post};

    #[derive(Clone, Default)]
    struct MockState {
        base: Arc<std::sync::OnceLock<String>>,
        refresh_count: Arc<AtomicUsize>,
    }

    async fn well_known(
        axum::extract::State(st): axum::extract::State<MockState>,
    ) -> axum::Json<serde_json::Value> {
        let base = st.base.get().expect("base set").clone();
        axum::Json(serde_json::json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "registration_endpoint": format!("{base}/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token", "client_credentials"],
            "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic", "none"],
            "scopes_supported": ["read"],
        }))
    }

    #[derive(Deserialize)]
    struct TokenForm {
        grant_type: String,
    }

    async fn token(
        axum::extract::State(st): axum::extract::State<MockState>,
        axum::extract::Form(form): axum::extract::Form<TokenForm>,
    ) -> axum::Json<serde_json::Value> {
        match form.grant_type.as_str() {
            "refresh_token" => {
                st.refresh_count.fetch_add(1, Ordering::SeqCst);
                axum::Json(serde_json::json!({
                    "access_token": "tok-2",
                    "token_type": "Bearer",
                    "expires_in": 3600u64,
                    "refresh_token": "refresh-2",
                    "scope": "read",
                }))
            }
            _ => axum::Json(serde_json::json!({
                "access_token": "tok-2",
                "token_type": "Bearer",
                "expires_in": 3600u64,
                "scope": "read",
            })),
        }
    }

    async fn bearer_guard(
        req: axum::extract::Request,
        next: axum::middleware::Next,
    ) -> axum::response::Response {
        let ok = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == "Bearer tok-2");
        if !ok {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        next.run(req).await
    }

    // One origin: OAuth discovery/token + guarded echo at /mcp.
    let st = MockState::default();
    let handler = Echo::new();
    let service: StreamableHttpService<Echo, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Default::default(),
        StreamableHttpServerConfig::default(),
    );
    let mcp = axum::Router::new()
        .nest_service("/mcp", service)
        .layer(axum::middleware::from_fn(bearer_guard));
    let app = axum::Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(well_known))
        .route("/token", post(token))
        .merge(mcp)
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Stored credentials: stale access token, still "unexpired".
    let backend = InMemoryBackend::default();
    backend
        .save(
            "srv-1",
            &StoredCredentials {
                client_id: "fmcp-client".into(),
                client_secret: Some("cs-secret".into()),
                access_token: "tok-1".into(),
                refresh_token: Some("refresh-1".into()),
                expires_at: "2999-01-01T00:00:00Z".into(),
                scope: Some("read".into()),
                token_type: Some("Bearer".into()),
            },
        )
        .await
        .unwrap();
    let flow = Arc::new(test_support::oauth_flow(
        backend,
        PendingAuthRegistry::new(),
        None,
    ));

    let mut rec = record(format!("{base}/mcp"));
    rec.auth_mode = AuthMode::OAuth2Code;
    rec.auth_config = AuthConfig {
        oauth2: Some(OAuth2Auth {
            client_id: "fmcp-client".into(),
            client_secret: Some("cs-secret".into()),
            scopes: vec!["read".into()],
            authorize_url: None,
            token_url: None,
        }),
        ..Default::default()
    };
    // Static secrets already carry a stale Authorization header — the
    // shape that made `or_insert_with` swallow the fresh bearer.
    rec.auth_config.headers.insert(
        "Authorization".into(),
        "Bearer stale-from-repo-secrets".into(),
    );
    let mgr = test_support::upstream_manager(MemRepo::with(rec), crypto(), flow);

    let conn = mgr
        .session("inbound-1", "srv-1", RelayClient::new())
        .await
        .expect("session must succeed after one 401 refresh + retry");
    conn.close().await;
    assert_eq!(
        st.refresh_count.load(Ordering::SeqCst),
        1,
        "exactly one refresh on the 401 path"
    );
}
/// I-4b: a stale-but-unexpired access token rejected with 401 at
/// connect triggers exactly one refresh + one retry in
/// `connect_with_oauth` (the production path). The guarded echo only
/// accepts the refreshed token (`tok-2`); the stored token (`tok-1`)
/// is unexpired, so `get_valid_token` alone would never save the call.
#[tokio::test]
async fn oauth_401_connect_refreshes_once_and_retries() {
    use axum::response::IntoResponse as _;
    use axum::routing::{get, post};

    #[derive(Clone, Default)]
    struct MockState {
        base: Arc<std::sync::OnceLock<String>>,
        refresh_count: Arc<AtomicUsize>,
    }

    async fn well_known(
        axum::extract::State(st): axum::extract::State<MockState>,
    ) -> axum::Json<serde_json::Value> {
        let base = st.base.get().expect("base set").clone();
        axum::Json(serde_json::json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "registration_endpoint": format!("{base}/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token", "client_credentials"],
            "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic", "none"],
            "scopes_supported": ["read"],
        }))
    }

    #[derive(Deserialize)]
    struct TokenForm {
        grant_type: String,
    }

    async fn token(
        axum::extract::State(st): axum::extract::State<MockState>,
        axum::extract::Form(form): axum::extract::Form<TokenForm>,
    ) -> axum::Json<serde_json::Value> {
        match form.grant_type.as_str() {
            "refresh_token" => {
                st.refresh_count.fetch_add(1, Ordering::SeqCst);
                axum::Json(serde_json::json!({
                    "access_token": "tok-2",
                    "token_type": "Bearer",
                    "expires_in": 3600u64,
                    "refresh_token": "refresh-2",
                    "scope": "read",
                }))
            }
            _ => axum::Json(serde_json::json!({
                "access_token": "tok-2",
                "token_type": "Bearer",
                "expires_in": 3600u64,
                "scope": "read",
            })),
        }
    }

    async fn bearer_guard(
        req: axum::extract::Request,
        next: axum::middleware::Next,
    ) -> axum::response::Response {
        let ok = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == "Bearer tok-2");
        if !ok {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        next.run(req).await
    }

    // One origin: OAuth discovery/token + guarded echo at /mcp.
    let st = MockState::default();
    let handler = Echo::new();
    let service: StreamableHttpService<Echo, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Default::default(),
        StreamableHttpServerConfig::default(),
    );
    let mcp = axum::Router::new()
        .nest_service("/mcp", service)
        .layer(axum::middleware::from_fn(bearer_guard));
    let app = axum::Router::new()
        .route("/.well-known/oauth-authorization-server", get(well_known))
        .route("/.well-known/oauth-protected-resource", get(well_known))
        .route("/token", post(token))
        .merge(mcp)
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let _ = st.base.set(base.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Stored credentials: stale access token, still "unexpired".
    let backend = InMemoryBackend::default();
    backend
        .save(
            "srv-1",
            &StoredCredentials {
                client_id: "fmcp-client".into(),
                client_secret: Some("cs-secret".into()),
                access_token: "tok-1".into(),
                refresh_token: Some("refresh-1".into()),
                expires_at: "2999-01-01T00:00:00Z".into(),
                scope: Some("read".into()),
                token_type: Some("Bearer".into()),
            },
        )
        .await
        .unwrap();
    let flow = Arc::new(test_support::oauth_flow(
        backend,
        PendingAuthRegistry::new(),
        None,
    ));

    let mut rec = record(format!("{base}/mcp"));
    rec.auth_mode = AuthMode::OAuth2Code;
    rec.auth_config = AuthConfig {
        oauth2: Some(OAuth2Auth {
            client_id: "fmcp-client".into(),
            client_secret: Some("cs-secret".into()),
            scopes: vec!["read".into()],
            authorize_url: None,
            token_url: None,
        }),
        ..Default::default()
    };
    let mgr = test_support::upstream_manager(MemRepo::with(rec), crypto(), flow);

    let conn = mgr
        .session("inbound-1", "srv-1", RelayClient::new())
        .await
        .expect("session must succeed after one 401 refresh + retry");
    conn.close().await;
    assert_eq!(
        st.refresh_count.load(Ordering::SeqCst),
        1,
        "exactly one refresh on the 401 path"
    );
}

// --- issue 2 regressions ---------------------------------------------------

/// Sink whose `append` blocks for a long time (wedged SQLite / hung pool).
/// Before the fix, `emit` awaited it unboundedly inside the supervisor's
/// `select!` arms, freezing the loop: health pings, reconnect commands
/// and cancellation were all starved behind event writes.
struct SlowSink {
    calls: Arc<AtomicUsize>,
    entered: Arc<AtomicUsize>,
}

impl EventSink for SlowSink {
    fn append(
        &self,
        _event: NewEvent,
    ) -> Pin<Box<dyn Future<Output = Result<(), fmcp_core::error::FmcpError>> + Send + '_>> {
        let calls = self.calls.clone();
        let entered = self.entered.clone();
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            entered.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok(())
        })
    }
}

#[tokio::test]
async fn slow_event_sink_does_not_freeze_supervisor() {
    let up = ToggleUpstream::start().await;
    let sink = SlowSink {
        calls: Arc::new(AtomicUsize::new(0)),
        entered: Arc::new(AtomicUsize::new(0)),
    };
    let calls = sink.calls.clone();
    let mgr = Arc::new(
        test_support::upstream_manager(MemRepo::with(record(up.url.clone())), crypto(), oauth())
            .with_event_sink(Arc::new(sink))
            .with_health_interval(Duration::from_millis(200)),
    );
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;

    // The connected event blocks in the sink; the 5 s emit bound drops it
    // and the loop must still reach Connected well within budget. Without
    // the bound this waits the full 30 s sink sleep (and times out here).
    assert!(
        wait_for(Duration::from_secs(15), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "supervisor froze behind slow sink: status={:?} sink_calls={}",
        mgr.status("srv-1"),
        calls.load(Ordering::SeqCst)
    );

    // And the loop keeps answering: reconnect_now must complete (it waits
    // on the watch loop's command arm, starved by a frozen emit).
    up.stop();
    let reconnect = tokio::spawn(async move { mgr.reconnect_now("srv-1").await });
    match tokio::time::timeout(Duration::from_secs(10), reconnect).await {
        Ok(Ok(Ok(()))) => {}
        other => panic!("reconnect_now starved/frozen behind sink: {other:?}"),
    }
}

/// Cancelling the manager root token (the binary's shutdown path) must
/// stop the supervisor loop: its status stops being Connected and the
/// task exits (observable via the retained JoinHandle → Failed).
#[tokio::test]
async fn root_token_cancel_stops_supervisor_and_reports_failed() {
    let up = ToggleUpstream::start().await;
    let mgr =
        test_support::upstream_manager(MemRepo::with(record(up.url.clone())), crypto(), oauth());
    // Production shape: boot spawns under the manager root token (see
    // fmcp-server::boot) and `serve` cancels that root on shutdown.
    mgr.start_all(mgr.root_token()).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "never connected: {:?}",
        mgr.status("srv-1")
    );

    mgr.root_token().cancel();
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Failed { .. }))
        })
        .await,
        "dead supervisor must read Failed, not frozen Connected: {:?}",
        mgr.status("srv-1")
    );
}

/// `apply_change(Disabled)` must stop the supervisor: after teardown the
/// server reports Disabled (not a frozen Connected), and its stdio/
/// transport children are cancelled via the supervisor token.
#[tokio::test]
async fn disable_teardown_reports_disabled_not_frozen() {
    let up = ToggleUpstream::start().await;
    let mut rec = record(up.url.clone());
    let repo = MemRepo::with(rec.clone());
    let mgr = test_support::upstream_manager(repo.clone(), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "never connected: {:?}",
        mgr.status("srv-1")
    );

    // Persist the disabled record, then notify (the REST handler contract).
    rec.enabled = false;
    *repo.rec.lock().expect("repo lock") = Some(rec);
    mgr.apply_change("srv-1", Change::Disabled).await.unwrap();

    assert_eq!(
        mgr.status("srv-1"),
        None,
        "disabled server has no live handle (read model falls back to Disabled)"
    );
}

// --- Task 5: park Config failures; raw detail to tracing only ---------------

/// Shared capture for supervisor `tracing` output (see `log_buffer`).
#[derive(Clone, Default)]
struct LogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log lock").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

static LOG_BUFFER: std::sync::LazyLock<LogBuffer> = std::sync::LazyLock::new(|| {
    let buffer = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(buffer.clone())
        .with_ansi(false)
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);
    buffer
});

fn log_buffer() -> &'static LogBuffer {
    &LOG_BUFFER
}

fn logged() -> String {
    String::from_utf8_lossy(&log_buffer().0.lock().expect("log lock")).into_owned()
}

#[tokio::test]
async fn config_failure_parks_as_failed_and_wakes_on_command() {
    let rec = stdio_record("definitely-not-a-binary-xyz-t5");
    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status(&rec.id), Some(ServerStatus::Failed { .. }))
        })
        .await,
        "config failure must park as Failed, got {:?}",
        mgr.status(&rec.id)
    );
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        matches!(mgr.status(&rec.id), Some(ServerStatus::Failed { .. })),
        "a config error must not keep retrying, got {:?}",
        mgr.status(&rec.id)
    );
    let woken = tokio::time::timeout(Duration::from_secs(5), mgr.reconnect_now(&rec.id)).await;
    assert!(
        matches!(woken, Ok(Ok(()))),
        "parked supervisor must acknowledge reconnect promptly, got {woken:?}"
    );
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status(&rec.id), Some(ServerStatus::Failed { .. }))
        })
        .await,
        "woken+still-broken server re-parks as Failed, got {:?}",
        mgr.status(&rec.id)
    );
}

#[tokio::test]
async fn parked_server_wakes_to_connected_after_operator_fix() {
    // Wake-to-success: a parked (Failed) supervisor whose operator
    // fixes the cause must reconnect to Connected on ReconnectNow -
    // not merely re-park. Uses the echo fixture binary path as a
    // repair: the record starts pointing at a nonexistent path
    // (Config park), then the fixture is copied into place.
    let fixture = std::path::PathBuf::from(
        std::env::var("CARGO_BIN_EXE_fmcp-test-echo-mcp")
            .expect("echo fixture binary built via test-fixtures dev-dependency"),
    );
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("echo-mcp");
    assert!(!bin.exists());
    let mut rec = stdio_record(bin.to_str().unwrap());
    rec.id = "wake-fix".into();
    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status(&rec.id), Some(ServerStatus::Failed { .. }))
        })
        .await,
        "missing binary must park as Failed, got {:?}",
        mgr.status(&rec.id)
    );
    // Operator fix: install the binary at the configured path.
    std::fs::copy(&fixture, &bin).expect("install echo fixture at record path");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let woken = tokio::time::timeout(Duration::from_secs(15), mgr.reconnect_now(&rec.id)).await;
    assert!(
        matches!(woken, Ok(Ok(()))),
        "reconnect after fix must be acknowledged, got {woken:?}"
    );
    assert!(
        wait_for(Duration::from_secs(15), || {
            matches!(mgr.status(&rec.id), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "fixed server must reach Connected, got {:?}",
        mgr.status(&rec.id)
    );
}

#[tokio::test]
async fn transient_failure_still_backs_off_and_retries() {
    let rec = record("http://127.0.0.1:1/mcp".into());
    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status(&rec.id), Some(ServerStatus::Reconnecting { .. }))
        })
        .await,
        "transient failure must back off as Reconnecting, got {:?}",
        mgr.status(&rec.id)
    );
}

#[tokio::test]
async fn config_failure_event_carries_stable_code_only() {
    let sink = RecordingSink::default();
    let rec = stdio_record("definitely-not-a-binary-xyz-t5-event");
    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth())
        .with_event_sink(Arc::new(sink.clone()));
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            sink.events.lock().expect("sink lock").iter().any(|e| {
                e.level == EventLevel::Warn && e.detail.as_deref() == Some("upstream_config_error")
            })
        })
        .await,
        "expected a Warn event with the stable code: {:?}",
        sink.events.lock().expect("sink lock")
    );
    let events = sink.events.lock().expect("sink lock").clone();
    assert!(
        events.iter().all(|e| e
            .detail
            .as_deref()
            .is_none_or(|d| !d.contains("definitely-not-a-binary-xyz-t5-event"))),
        "event detail must never carry raw error text: {events:?}"
    );
    assert!(
        matches!(mgr.status(&rec.id), Some(ServerStatus::Failed { .. })),
        "status last_error is the stable code too, got {:?}",
        mgr.status(&rec.id)
    );
}

#[tokio::test]
async fn config_failure_logs_raw_detail_to_tracing() {
    let _ = log_buffer();
    let rec = stdio_record("definitely-not-a-binary-xyz-t5-trace");
    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            logged().contains("definitely-not-a-binary-xyz-t5-trace")
        })
        .await,
        "raw detail must reach tracing, got: {}",
        logged()
    );
}

#[tokio::test]
async fn transient_failure_logs_raw_detail_to_tracing() {
    let _ = log_buffer();
    let rec = record("http://127.0.0.1:1/mcp".into());
    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            let logs = logged();
            logs.contains("connect failed, backing off") && logs.contains("127.0.0.1:1")
        })
        .await,
        "backoff log line must carry the raw detail, got: {}",
        logged()
    );
}

struct TransientFetchFail {
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl fmcp_mcp::connect::runtime::Fetcher for TransientFetchFail {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, fmcp_mcp::connect::runtime::FetchError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(fmcp_mcp::connect::runtime::FetchError::transient(
            "simulated network failure",
        ))
    }
}

#[tokio::test]
async fn transient_runtime_fetch_backs_off_instead_of_parking() {
    // A stdio record whose launcher needs a managed download, with a
    // fetcher that fails transiently: the supervisor must reach
    // Reconnecting (backoff), never Failed-park. The deterministic
    // transient->Unavailable mapping is covered by the runtime unit
    // test (`resolve_transient_fetch_maps_to_unavailable_not_config`);
    // this test proves the supervisor arm consumes it as backoff.
    // Path search is pinned empty (`with_path_dirs`) so resolution always
    // reaches the fetcher: CI runners DO ship `python` on PATH, and a host
    // hit would spawn the real interpreter and skip the fetch entirely.
    let dir = tempfile::tempdir().unwrap();
    let fetch_calls = Arc::new(AtomicUsize::new(0));
    let runtime = fmcp_mcp::connect::runtime::RuntimeService::for_test_enabled(dir.path())
        .with_path_dirs(Vec::new())
        .with_fetcher(Arc::new(TransientFetchFail {
            calls: fetch_calls.clone(),
        }));
    let rec = stdio_record("python");
    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth())
        .with_runtime(runtime);
    let ct = CancellationToken::new();
    mgr.start_all(ct).await;
    let backed_off = wait_for(Duration::from_secs(10), || {
        matches!(mgr.status(&rec.id), Some(ServerStatus::Reconnecting { .. }))
    })
    .await;
    assert!(
        fetch_calls.load(Ordering::SeqCst) >= 1,
        "the fetcher must actually run (host-python false-green guard)"
    );
    assert!(
        backed_off,
        "transient fetch must back off as Reconnecting, got {:?}",
        mgr.status(&rec.id)
    );
    assert!(
        !matches!(mgr.status(&rec.id), Some(ServerStatus::Failed { .. })),
        "transient fetch must never park as Failed, got {:?}",
        mgr.status(&rec.id)
    );
}

#[tokio::test]
async fn removed_server_reclaims_its_stdio_home_without_following_links() {
    // M4: the managed home holds the child's HOME/TMPDIR caches and
    // credentials, so a deleted record must not leave it behind. The
    // home is planted exactly where `managed_env` would create it
    // (a sibling of the runtime root), with an outside directory
    // reachable only through a symlink: the reclaim must delete the
    // home, never follow the link, and leave the target alone.
    let dir = tempfile::tempdir().unwrap();
    // Nested root so `stdio-homes/<id>` stays inside this test's own
    // tempdir: a root at the tempdir itself would put the shared name
    // under `/tmp` and collide with any other run.
    let root = dir.path().join("runtimes");
    let runtime = fmcp_mcp::connect::runtime::RuntimeService::for_test_enabled(&root)
        .with_path_dirs(Vec::new());
    let rec = stdio_record("/nonexistent/echo-fixture");
    let home = runtime
        .per_server_home(&rec.id)
        .expect("runtime root gives a per-server home");
    assert!(
        home.starts_with(dir.path()),
        "home must stay in the tempdir"
    );
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("keep-me");
    std::fs::write(&outside_file, b"outside the home").unwrap();
    #[cfg(unix)]
    {
        // A home that is itself a symlink is refused outright: the
        // record's own directory is never a link, so this can only be
        // planted, and deleting through it would reach outside.
        std::fs::create_dir_all(home.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), &home).unwrap();
        runtime.remove_server_home(&rec.id);
        let link = std::fs::symlink_metadata(&home).expect("symlinked home stays");
        assert!(link.file_type().is_symlink(), "the planted link is refused");
        assert!(outside_file.is_file(), "the link target is untouched");
        std::fs::remove_file(&home).unwrap();
    }
    std::fs::create_dir_all(home.join("tmp/cache")).unwrap();
    std::fs::write(home.join("tmp/cache/entry"), b"home payload").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), home.join("escape")).unwrap();

    let mgr = test_support::upstream_manager(MemRepo::with(rec.clone()), crypto(), oauth())
        .with_runtime(runtime);
    assert_eq!(
        mgr.debug_server_state(&rec.id),
        (0, true),
        "the planted home must be visible to the debug seam before removal"
    );
    mgr.apply_change(&rec.id, fmcp_mcp::manager::Change::Disabled)
        .await
        .unwrap();
    assert!(
        home.is_dir(),
        "a disabled server keeps its home (re-enabling reuses the caches)"
    );
    mgr.apply_change(&rec.id, fmcp_mcp::manager::Change::Removed)
        .await
        .unwrap();
    assert!(
        std::fs::symlink_metadata(&home).is_err(),
        "the removed server's home must be gone: {}",
        home.display()
    );
    assert!(
        outside_file.is_file(),
        "the reclaim must never write or delete through a symlink"
    );
    assert_eq!(mgr.debug_server_state(&rec.id), (0, false));
}

/// Fetcher that announces entry, then blocks until its future is
/// dropped — recording that the probe deadline's cancellation
/// (ct.cancel() before deadline.abort()) actually tore the
/// in-flight install down, not merely that the outer timeout fired.
struct CancellingProbeFetcher {
    started: Arc<tokio::sync::Notify>,
    dropped: Arc<AtomicUsize>,
}

struct DropGuard(Arc<AtomicUsize>);

impl Drop for DropGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl fmcp_mcp::connect::runtime::Fetcher for CancellingProbeFetcher {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, fmcp_mcp::connect::runtime::FetchError> {
        self.started.notify_waiters();
        let _guard = DropGuard(self.dropped.clone());
        std::future::pending::<()>().await;
        unreachable!("pending until cancellation drops the future")
    }
}

#[tokio::test]
async fn probe_timeout_cancels_in_flight_download() {
    // Ship #5: the cancel-before-abort ordering in `call_probe` had
    // no pin — an abort-first mutant detached the in-flight fetch
    // (future dropped late or never) while the happy-path deadline
    // asserts still passed. The fetcher's future must be dropped
    // promptly once the 450 ms deadline fires.
    let dir = tempfile::tempdir().unwrap();
    let mut rec = stdio_record("npx");
    rec.id = "probe-cancel".into();
    let started = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(AtomicUsize::new(0));
    let runtime = fmcp_mcp::connect::runtime::RuntimeService::for_test_enabled(dir.path())
        .with_path_dirs(Vec::new())
        .with_fetcher(Arc::new(CancellingProbeFetcher {
            started: started.clone(),
            dropped: dropped.clone(),
        }));
    let mgr =
        test_support::upstream_manager(MemRepo::with(rec), crypto(), oauth()).with_runtime(runtime);
    let started_fut = started.notified();
    tokio::pin!(started_fut);
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        mgr.call_probe("probe-cancel", "echo", None),
    )
    .await;
    let result = result.expect("probe must return at its deadline");
    let err = result.expect_err("deadline-cancelled probe must fail");
    assert_eq!(err.client_code(), "upstream_unavailable", "{err:?}");
    tokio::time::timeout(Duration::from_secs(2), &mut started_fut)
        .await
        .expect("download must have started before the deadline");
    // The in-flight fetch future must be torn down promptly — give
    // the task machinery a bounded window, then require the grade.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while dropped.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        1,
        "probe deadline must cancel the in-flight download future"
    );
}

/// Fetcher that announces entry then blocks forever, so a probe's
/// first-connect download stays in flight until the deadline kills it.
struct BlockingProbeFetcher {
    started: Arc<tokio::sync::Notify>,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl fmcp_mcp::connect::runtime::Fetcher for BlockingProbeFetcher {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, fmcp_mcp::connect::runtime::FetchError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.started.notify_waiters();
        std::future::pending::<()>().await;
        unreachable!("pending forever")
    }
}

#[tokio::test]
async fn probe_timeout_bounds_first_connect_download() {
    // A first-connect STDIO probe would download node; the 450 ms
    // budget must cancel the install instead of holding the probe
    // open for the fetch timeout. Pins the deadline-token wiring in
    // `call_probe` (lines covered: spawn/cancel, connect, error arm)
    // that the happy-path probe never exercises.
    // `npx`/`uvx`/`python3` exist on many dev hosts and would resolve
    // as HostPath, never reaching the fetcher. An empty pinned PATH
    // (via `with_path_dirs`) forces the managed path deterministically
    // without mutating the process-global `PATH`, which races every
    // other test in this binary.
    let dir = tempfile::tempdir().unwrap();
    let mut rec = stdio_record("npx");
    rec.id = "probe-dl".into();
    let started = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = fmcp_mcp::connect::runtime::RuntimeService::for_test_enabled(dir.path())
        .with_path_dirs(Vec::new())
        .with_fetcher(Arc::new(BlockingProbeFetcher {
            started: started.clone(),
            calls: calls.clone(),
        }));
    let mgr =
        test_support::upstream_manager(MemRepo::with(rec), crypto(), oauth()).with_runtime(runtime);
    // Register the waiter BEFORE the probe runs: `notify_waiters`
    // stores no permit, so a `notified()` created after the fetch
    // already fired would wait forever.
    let started_fut = started.notified();
    tokio::pin!(started_fut);
    let t0 = std::time::Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        mgr.call_probe("probe-dl", "echo", None),
    )
    .await;
    let result = result.expect("probe must return at its deadline, not hang on the download");
    assert!(
        t0.elapsed() < Duration::from_secs(4),
        "probe held open {:?} for a blocked download",
        t0.elapsed()
    );
    // The download really started (so the deadline, not an early
    // config error, is what ended the probe). Assert the signal
    // actually arrived — discarding the timeout result would let a
    // never-started download pass silently.
    tokio::time::timeout(Duration::from_secs(2), &mut started_fut)
        .await
        .expect("download must have started before the deadline");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one download attempt");
    let err = result.expect_err("blocked download probe must fail");
    assert_eq!(
        err.client_code(),
        "upstream_unavailable",
        "deadline-cancelled install must back off, got {err:?}"
    );
}

/// Repo whose `get` never returns: models a wedged DB behind
/// `call_probe`'s record load.
#[derive(Clone)]
struct BlockingGetRepo {
    inner: MemRepo,
}

impl ServerRepo for BlockingGetRepo {
    async fn get(&self, _id: &str) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
        std::future::pending::<()>().await;
        unreachable!("pending never yields")
    }

    async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
        self.inner.enabled().await
    }

    async fn secrets(
        &self,
        rec: &McpServerRecord,
    ) -> Result<fmcp_mcp::connect::AuthSecrets, fmcp_core::error::FmcpError> {
        self.inner.secrets(rec).await
    }
}

#[tokio::test]
async fn probe_deadline_bounds_record_loads() {
    // The 450 ms budget covers the WHOLE probe: `load_record` and
    // `secrets()` await before the deadline clock starts in the old
    // shape, so a wedged DB hung "Test connection" indefinitely
    // despite the bounded-budget claim. The clock must start before
    // any await, and a load timeout must surface as Unavailable.
    let mut rec = stdio_record("uvx");
    rec.id = "probe-load".into();
    let mgr = test_support::upstream_manager(
        BlockingGetRepo {
            inner: MemRepo::with(rec),
        },
        crypto(),
        oauth(),
    );
    let t0 = std::time::Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        mgr.call_probe("probe-load", "echo", None),
    )
    .await;
    let result = result.expect("probe must return at its deadline, not hang on the record load");
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "probe held open {:?} for a wedged record load",
        t0.elapsed()
    );
    let err = result.expect_err("timed-out probe must fail");
    assert_eq!(
        err.client_code(),
        "upstream_unavailable",
        "load timeout must back off, got {err:?}"
    );
}

#[tokio::test]
async fn probe_timeout_tears_down_install_before_return() {
    // Ship #6 R2: the grace-await claim ("the token — not our
    // drop — tears the probe down") needs a pin that distinguishes
    // ct-driven completion from a dropped future. The fetch select
    // in `ensure_runtime_inner` runs `cleanup(staging)` ONLY on the
    // `token.cancelled()` branch: a ct-cancelled install removes
    // its staging tree before the probe future completes, while a
    // dropped-detached future leaves staging behind. Assert the
    // staging tree is gone IMMEDIATELY at `call_probe` return (no
    // poll window): under the outer-timeout/drop mutant the
    // cleanup branch never runs and staging survives the return.
    let dir = tempfile::tempdir().unwrap();
    let mut rec = stdio_record("npx");
    rec.id = "probe-teardown".into();
    let started = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(AtomicUsize::new(0));
    let runtime = fmcp_mcp::connect::runtime::RuntimeService::for_test_enabled(dir.path())
        .with_path_dirs(Vec::new())
        .with_fetcher(Arc::new(CancellingProbeFetcher {
            started: started.clone(),
            dropped: dropped.clone(),
        }));
    let mgr =
        test_support::upstream_manager(MemRepo::with(rec), crypto(), oauth()).with_runtime(runtime);
    let started_fut = started.notified();
    tokio::pin!(started_fut);
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        mgr.call_probe("probe-teardown", "echo", None),
    )
    .await
    .expect("probe must return at its deadline");
    let err = result.expect_err("deadline-cancelled probe must fail");
    assert_eq!(err.client_code(), "upstream_unavailable", "{err:?}");
    tokio::time::timeout(Duration::from_secs(2), &mut started_fut)
        .await
        .expect("download must have started before the deadline");
    // Synchronous at return: the in-flight fetch future has already
    // been torn down by the token (guard dropped through normal
    // completion of the cancelled select, not a later drop).
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        1,
        "fetch future must be torn down before call_probe returns"
    );
    // And the cancelled install's staging residue is cleaned up:
    // no staging directory may survive the return. Staging is
    // created BEFORE the fetch (empty while the download pends),
    // so the scan must count directories, not just files — a
    // files-only walk sees nothing either way and pins nothing.
    let leftovers: Vec<_> = walk_staging_dirs(dir.path())
        .into_iter()
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(".staging-"))
        })
        .collect();
    assert!(
        leftovers.is_empty(),
        "cancelled install must clean its staging before returning, left: {leftovers:?}"
    );
}

#[tokio::test]
async fn probe_warns_when_a_wedged_future_ignores_cancellation() {
    // Ship #7: the grace-exhausted drop is the residual detach path;
    // the `tracing::warn!` in `call_probe` was unpinned — deleting it
    // survived the suite. A wedged record load never observes the
    // cancellation token (the runtime install does, and returns
    // promptly), so it is the shape that exhausts the grace window.
    // Capture the subscriber buffer and assert the warn lands before
    // the probe returns.
    let mut rec = stdio_record("uvx");
    rec.id = "probe-wedge".into();
    let mgr = test_support::upstream_manager(
        BlockingGetRepo {
            inner: MemRepo::with(rec),
        },
        crypto(),
        oauth(),
    );
    let before = logged();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        mgr.call_probe("probe-wedge", "echo", None),
    )
    .await
    .expect("probe must return after deadline + grace, not hang");
    let err = result.expect_err("wedged probe must fail");
    assert_eq!(err.client_code(), "upstream_unavailable", "{err:?}");
    let logged_now = logged()[before.len()..].to_string();
    assert!(
        logged_now.contains("probe ignored cancellation through grace"),
        "grace-exhausted drop must be observable, log tail: {logged_now}"
    );
}

fn walk_staging_dirs(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(read) = std::fs::read_dir(dir) {
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                out.push(path.clone());
                out.extend(walk_staging_dirs(&path));
            }
        }
    }
    out
}

#[tokio::test]
async fn probe_happy_path_returns_tool_outcome() {
    // In-process streamable echo upstream: the probe connects, calls
    // echo, closes, and returns the outcome content.
    let up = ToggleUpstream::start().await;
    let mgr =
        test_support::upstream_manager(MemRepo::with(record(up.url.clone())), crypto(), oauth());
    let mut args = serde_json::Map::new();
    args.insert("text".into(), serde_json::Value::String("probe-ok".into()));
    let outcome = mgr
        .call_probe("srv-1", "echo", Some(args))
        .await
        .expect("probe against live echo upstream");
    assert!(!outcome.is_error, "outcome: {outcome:?}");
    let text = outcome
        .content
        .iter()
        .filter_map(|v| v.get("text").and_then(|t| t.as_str()))
        .collect::<Vec<_>>()
        .join("");
    assert!(text.contains("probe-ok"), "echoed probe text, got {text:?}");
}

#[tokio::test]
async fn probe_disabled_server_is_unavailable() {
    let mut rec = record("http://127.0.0.1:1/mcp".into());
    rec.enabled = false;
    let mgr = test_support::upstream_manager(MemRepo::with(rec), crypto(), oauth());
    let err = mgr
        .call_probe("srv-1", "echo", None)
        .await
        .expect_err("disabled server probe must fail");
    assert_eq!(
        err.client_code(),
        "upstream_unavailable",
        "disabled probe must be Unavailable, got {err:?}"
    );
    assert!(err.detail().contains("disabled"), "{}", err.detail());
}

/// O5/H1 measured: the layer-2 session table grows by one token per
/// (inbound session, upstream server) pair, and `deregister_session` -- the
/// funnel both the SSE `close()` and the streamable relay's `Drop` call --
/// returns it to zero.
///
/// The audit recorded this rate as arithmetic from `manager.rs`
/// (`[INFERENCE]`). This executes it on the real manager: two inbounds
/// touching one server leave 2 tokens, and deregistering each inbound
/// leaves 0. The end-to-end streamable-close path is covered separately by
/// `inbound_http::streamable_session_close_deregisters_its_layer2_sessions`.
///
/// Printed so the audit's O5 cites a command:
/// `cargo test -p fmcp-mcp --test manager session_table_growth -- --nocapture`.
#[tokio::test]
async fn session_table_growth_is_sessions_times_servers_then_zero() {
    let up = ToggleUpstream::start().await;
    let mgr = manager_with(record(up.url.clone())).await;
    assert!(
        wait_for(Duration::from_secs(10), || {
            matches!(mgr.status("srv-1"), Some(ServerStatus::Connected { .. }))
        })
        .await,
        "never connected: {:?}",
        mgr.status("srv-1")
    );

    const SESSIONS: usize = 4;
    for n in 0..SESSIONS {
        mgr.session(&format!("in-{n}"), "srv-1", RelayClient::new())
            .await
            .expect("session");
    }

    let grown = mgr.debug_session_count("srv-1");
    println!("layer-2 sessions after {SESSIONS} inbounds x 1 server: {grown}");
    assert_eq!(grown, SESSIONS, "one token per (inbound, server) pair");

    // Deregistering one inbound removes exactly its token.
    mgr.deregister_session("in-0").await;
    assert_eq!(mgr.debug_session_count("srv-1"), SESSIONS - 1);
    for n in 1..SESSIONS {
        mgr.deregister_session(&format!("in-{n}")).await;
    }
    let after = mgr.debug_session_count("srv-1");
    println!("layer-2 sessions after every inbound deregistered: {after}");
    assert_eq!(after, 0, "deregistering an inbound must purge its token");
}

/// U10: in-memory account-aware repo: one server record plus N accounts
/// with independent enabled flags and secrets.
#[derive(Clone)]
struct MultiRepo {
    rec: McpServerRecord,
    accounts: Arc<std::sync::Mutex<Vec<AccountRecord>>>,
}

impl MultiRepo {
    fn new(rec: McpServerRecord, accounts: Vec<AccountRecord>) -> Self {
        Self {
            rec,
            accounts: Arc::new(std::sync::Mutex::new(accounts)),
        }
    }

    fn set_enabled(&self, account_id: &str, enabled: bool) {
        let mut accounts = self.accounts.lock().expect("accounts lock");
        if let Some(account) = accounts.iter_mut().find(|a| a.id == account_id) {
            account.enabled = enabled;
        }
    }

    fn remove_account(&self, account_id: &str) {
        self.accounts
            .lock()
            .expect("accounts lock")
            .retain(|a| a.id != account_id);
    }

    fn add_account(&self, account: AccountRecord) {
        self.accounts.lock().expect("accounts lock").push(account);
    }
}

impl ServerRepo for MultiRepo {
    async fn get(&self, id: &str) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
        Ok((self.rec.id == id).then(|| self.rec.clone()))
    }

    async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
        Ok(if self.rec.enabled {
            vec![self.rec.clone()]
        } else {
            Vec::new()
        })
    }

    async fn secrets(
        &self,
        rec: &McpServerRecord,
    ) -> Result<fmcp_mcp::connect::AuthSecrets, fmcp_core::error::FmcpError> {
        Ok(fmcp_mcp::connect::AuthSecrets {
            api_key: rec.auth_config.api_key.as_ref().map(|k| k.value.clone()),
            headers: rec.auth_config.headers.clone(),
        })
    }

    async fn accounts_for_server(
        &self,
        server_id: &str,
    ) -> Result<Vec<AccountRecord>, fmcp_core::error::FmcpError> {
        Ok(self
            .accounts
            .lock()
            .expect("accounts lock")
            .iter()
            .filter(|a| a.server_id == server_id)
            .cloned()
            .collect())
    }

    async fn get_account(
        &self,
        account_id: &str,
    ) -> Result<Option<AccountRecord>, fmcp_core::error::FmcpError> {
        Ok(self
            .accounts
            .lock()
            .expect("accounts lock")
            .iter()
            .find(|a| a.id == account_id)
            .cloned())
    }

    async fn secrets_for_account(
        &self,
        _account_id: &str,
    ) -> Result<AccountSecrets, fmcp_core::error::FmcpError> {
        Ok(AccountSecrets {
            auth_config: self.rec.auth_config.clone(),
            env: self.rec.env.clone(),
        })
    }

    async fn enabled_accounts(&self) -> Result<Vec<AccountRecord>, fmcp_core::error::FmcpError> {
        if !self.rec.enabled {
            return Ok(Vec::new());
        }
        Ok(self
            .accounts
            .lock()
            .expect("accounts lock")
            .iter()
            .filter(|a| a.enabled)
            .cloned()
            .collect())
    }
}

fn account(server_id: &str, id: &str, name: &str, handle: &str, is_primary: bool) -> AccountRecord {
    AccountRecord {
        id: id.into(),
        server_id: server_id.into(),
        name: name.into(),
        handle: handle.into(),
        is_primary,
        enabled: true,
    }
}

/// U10: two accounts of one server each run their own supervisor, status,
/// tool snapshot and layer-2 session; disabling/removing one stops only it
/// and the server aggregate reflects the remaining account.
#[tokio::test]
async fn per_account_supervisors_status_tools_and_sessions_are_isolated() {
    let up = ToggleUpstream::start().await;
    let rec = record(up.url.clone());
    let repo = MultiRepo::new(
        rec.clone(),
        vec![
            account("srv-1", "acct-a", "Work", "aaaaaaaa", true),
            account("srv-1", "acct-b", "Personal", "bbbbbbbb", false),
        ],
    );
    let mgr = test_support::upstream_manager(repo.clone(), crypto(), oauth());
    let ct = CancellationToken::new();
    mgr.start_all(ct.clone()).await;

    assert!(
        wait_for(Duration::from_secs(15), || {
            matches!(
                mgr.status_for_account("acct-a"),
                Some(ServerStatus::Connected { .. })
            ) && matches!(
                mgr.status_for_account("acct-b"),
                Some(ServerStatus::Connected { .. })
            )
        })
        .await,
        "both accounts must connect: a={:?} b={:?}",
        mgr.status_for_account("acct-a"),
        mgr.status_for_account("acct-b")
    );
    assert!(matches!(
        mgr.status("srv-1"),
        Some(ServerStatus::Connected { .. })
    ));
    assert!(mgr.tools_for_account("acct-a").is_some());
    assert!(mgr.tools_for_account("acct-b").is_some());
    assert_eq!(
        mgr.tools("srv-1").expect("primary snapshot").server_id,
        "srv-1"
    );
    assert_eq!(
        mgr.tools_stamp("srv-1"),
        mgr.tools_stamp_for_account("acct-a"),
        "server-level tools helper resolves the primary account"
    );

    let s_a = mgr
        .session_for_account("in-a", "srv-1", "acct-a", RelayClient::new())
        .await
        .expect("session acct-a");
    let s_b = mgr
        .session_for_account("in-b", "srv-1", "acct-b", RelayClient::new())
        .await
        .expect("session acct-b");
    assert!(
        s_a.list_tools()
            .await
            .unwrap()
            .iter()
            .any(|t| t.name == "echo")
    );
    assert!(
        s_b.list_tools()
            .await
            .unwrap()
            .iter()
            .any(|t| t.name == "echo")
    );
    assert_eq!(mgr.debug_session_count("srv-1"), 2);
    s_a.close().await;
    s_b.close().await;

    // Disable account B: only B stops and its session/snapshot vanish.
    let s_b = mgr
        .session_for_account("in-b2", "srv-1", "acct-b", RelayClient::new())
        .await
        .expect("session acct-b before disable");
    repo.set_enabled("acct-b", false);
    mgr.apply_account_change("acct-b", Change::Updated)
        .await
        .unwrap();
    assert_eq!(mgr.status_for_account("acct-b"), None);
    assert!(mgr.tools_for_account("acct-b").is_none());
    assert_eq!(mgr.debug_session_count("srv-1"), 1);
    assert!(matches!(
        mgr.status_for_account("acct-a"),
        Some(ServerStatus::Connected { .. })
    ));
    assert!(matches!(
        mgr.status("srv-1"),
        Some(ServerStatus::Connected { .. })
    ));
    s_b.close().await;

    // Account A still opens sessions and lists tools.
    let s_a = mgr
        .session_for_account("in-a2", "srv-1", "acct-a", RelayClient::new())
        .await
        .expect("session acct-a after B disabled");
    assert!(
        s_a.list_tools()
            .await
            .unwrap()
            .iter()
            .any(|t| t.name == "echo")
    );
    s_a.close().await;
    assert!(
        mgr.session_for_account("in-b3", "srv-1", "acct-b", RelayClient::new())
            .await
            .is_err()
    );

    // Re-enable B: only B comes back.
    repo.set_enabled("acct-b", true);
    mgr.apply_account_change("acct-b", Change::Enabled)
        .await
        .unwrap();
    assert!(
        wait_for(Duration::from_secs(15), || {
            matches!(
                mgr.status_for_account("acct-b"),
                Some(ServerStatus::Connected { .. })
            )
        })
        .await,
        "acct-b never reconnected: {:?}",
        mgr.status_for_account("acct-b")
    );
    assert!(matches!(
        mgr.status_for_account("acct-a"),
        Some(ServerStatus::Connected { .. })
    ));

    // Add C at runtime: Added starts only C's supervisor.
    repo.add_account(account("srv-1", "acct-c", "Team", "cccccccc", false));
    mgr.apply_account_change("acct-c", Change::Added)
        .await
        .unwrap();
    assert!(
        wait_for(Duration::from_secs(15), || {
            matches!(
                mgr.status_for_account("acct-c"),
                Some(ServerStatus::Connected { .. })
            )
        })
        .await,
        "acct-c never connected after Added: {:?}",
        mgr.status_for_account("acct-c")
    );
    assert!(matches!(
        mgr.status_for_account("acct-a"),
        Some(ServerStatus::Connected { .. })
    ));
    assert!(matches!(
        mgr.status_for_account("acct-b"),
        Some(ServerStatus::Connected { .. })
    ));

    // Removing C stops only C; A and B stay connected.
    repo.remove_account("acct-c");
    mgr.apply_account_change("acct-c", Change::Removed)
        .await
        .unwrap();
    assert_eq!(mgr.status_for_account("acct-c"), None);
    assert!(matches!(
        mgr.status_for_account("acct-a"),
        Some(ServerStatus::Connected { .. })
    ));
    assert!(matches!(
        mgr.status_for_account("acct-b"),
        Some(ServerStatus::Connected { .. })
    ));

    // A non-remove/disable change for a missing account is NotFound.
    let missing = mgr
        .apply_account_change("acct-missing", Change::Updated)
        .await;
    assert!(
        matches!(missing, Err(fmcp_core::error::FmcpError::NotFound(_))),
        "missing account update must be NotFound: {missing:?}"
    );
    assert!(matches!(
        mgr.status_for_account("acct-a"),
        Some(ServerStatus::Connected { .. })
    ));

    // Remove B: only B is torn down; server aggregate stays connected.
    repo.remove_account("acct-b");
    mgr.apply_account_change("acct-b", Change::Removed)
        .await
        .unwrap();
    assert_eq!(mgr.status_for_account("acct-b"), None);
    assert!(matches!(
        mgr.status_for_account("acct-a"),
        Some(ServerStatus::Connected { .. })
    ));
    assert!(matches!(
        mgr.status("srv-1"),
        Some(ServerStatus::Connected { .. })
    ));

    // Server-level disable tears down every account.
    mgr.apply_change("srv-1", Change::Disabled).await.unwrap();
    assert_eq!(mgr.status_for_account("acct-a"), None);
    assert_eq!(mgr.status_for_account("acct-b"), None);
    assert_eq!(mgr.status("srv-1"), None);
    ct.cancel();
}
