//! Upstream MCP connectors (plan 02 task 3).
//!
//! The only crate surface that speaks the upstream wire protocol.
//! `UpstreamConnection` wraps the `RunningService<RoleClient, RelayClient>`
//! and exposes JSON-own types — `rmcp` types never leak.
//!
//! Transports live in [`sse`], [`stdio`], [`streamable`]. Every failure
//! maps to the `UpstreamError` taxonomy; raw detail is for logs only.
pub mod runtime;
pub mod sse;
pub mod stdio;
pub mod streamable;

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use rmcp::{
    ClientHandler, ErrorData as McpError, Peer, RoleClient, ServiceError,
    model::{
        CallToolRequestParam, CancelledNotification, CancelledNotificationParam,
        ClientCapabilities, ClientInfo, ClientNotification, CreateElicitationRequestParam,
        CreateElicitationResult, CreateMessageRequestParam, CreateMessageResult, Implementation,
        ListRootsResult, LoggingMessageNotificationParam, ProgressNotificationParam,
        ProtocolVersion,
    },
    service::{NotificationContext, RequestContext, RunningService},
};
use tokio_util::sync::CancellationToken;

use crate::error::UpstreamError;
use crate::types::{ApiKeyLocation, McpServerRecord, ToolDef};

/// Recover a poisoned std mutex via `into_inner` instead of panicking:
/// a panicked holder must not cascade into every later lock. Used for
/// ALL std `Mutex` sites in this crate (`lock_recover`).
pub(crate) fn lock_recover<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Connect-time SSRF guard (SEC-01): a reqwest DNS resolver that returns
/// only permitted addresses. An address is permitted when it is loopback
/// (local upstreams are legitimate per the URL policy), globally routable,
/// or inside an operator-allowlisted CIDR (`FMCP_UPSTREAM_ALLOW_CIDRS`).
/// Validation-time checks alone cannot stop a DNS name that resolves (or
/// rebinds) to a private/metadata address; this enforces the same policy
/// on every address actually dialed. A mixed answer (global + metadata)
/// has the disallowed entries dropped before reqwest ever sees them, and
/// an answer with no permitted entry is refused outright. Residual TOCTOU
/// (rebind between resolve and connect) is bounded because reqwest dials
/// the resolver's returned addresses itself — there is no second
/// resolution to race.
///
/// Limitation: reqwest/hyper dial IP-literal hosts directly, bypassing
/// this resolver (verified on reqwest 0.12.28), so the resolver gates
/// DNS *names* only. IP-literal URLs are gated upstream of the dial:
/// registration/discovery validation rejects non-global literals without
/// an allowlist, and the single-origin stdio bridge validates its fixed
/// origin pre-dial. Dial paths that skip registration validation must
/// validate their URL the same way.
#[derive(Clone)]
pub struct GuardedResolver {
    allow_cidrs: Arc<Vec<(std::net::IpAddr, u8)>>,
    /// Optional name-resolution base consulted before the SEC-01
    /// filter. `None` (every production wiring) resolves via the
    /// system resolver; tests inject a counting/mapping resolver so a
    /// DNS-rebinding name can be driven through the real filter
    /// without touching the host DNS. The filter always runs on
    /// whatever the base returns — the seam cannot weaken it.
    base: Option<Arc<dyn reqwest::dns::Resolve>>,
}

impl std::fmt::Debug for GuardedResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuardedResolver")
            .field("allow_cidrs", &self.allow_cidrs)
            .field("base", &self.base.is_some())
            .finish()
    }
}

impl GuardedResolver {
    pub fn new(allow_cidrs: Vec<(std::net::IpAddr, u8)>) -> Self {
        Self {
            allow_cidrs: Arc::new(allow_cidrs),
            base: None,
        }
    }

    /// [`Self::new`] with an injected name-resolution base (test seam;
    /// see the `base` field doc). Production wiring never calls this.
    #[cfg(feature = "test-fixtures")]
    pub fn with_base(
        allow_cidrs: Vec<(std::net::IpAddr, u8)>,
        base: Arc<dyn reqwest::dns::Resolve>,
    ) -> Self {
        Self {
            allow_cidrs: Arc::new(allow_cidrs),
            base: Some(base),
        }
    }

    /// True when connecting to `ip` is allowed by the SEC-01 policy.
    pub fn allows(&self, ip: std::net::IpAddr) -> bool {
        ip.is_loopback()
            || fmcp_core::net::is_global_ip(ip)
            || fmcp_core::net::ip_in_cidrs(ip, &self.allow_cidrs)
    }

    /// Keep only permitted addresses; a dial must never even attempt a
    /// disallowed candidate. Extracted so the mixed-answer policy is
    /// unit-testable without a live DNS server.
    fn filter_allowed(&self, addrs: Vec<std::net::SocketAddr>) -> Vec<std::net::SocketAddr> {
        addrs.into_iter().filter(|a| self.allows(a.ip())).collect()
    }
}

impl reqwest::dns::Resolve for GuardedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let guard = self.clone();
        Box::pin(async move {
            let host = name.as_str().to_owned();
            // IP-literal hosts are checked directly; names go through the
            // base resolver (system DNS in production, an injected
            // mapping in tests), then every candidate is vetted.
            let addrs: Vec<std::net::SocketAddr> =
                match host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
                    Ok(ip) => vec![std::net::SocketAddr::new(ip, 0)],
                    Err(_) => match &guard.base {
                        Some(base) => base
                            .resolve(host.parse().map_err(|e| {
                                Box::<dyn std::error::Error + Send + Sync>::from(format!(
                                    "dns name: {e}"
                                ))
                            })?)
                            .await
                            .map_err(|e| {
                                Box::<dyn std::error::Error + Send + Sync>::from(format!(
                                    "dns lookup failed: {e}"
                                ))
                            })?
                            .collect(),
                        None => tokio::net::lookup_host((host.as_str(), 0))
                            .await
                            .map_err(|e| {
                                Box::<dyn std::error::Error + Send + Sync>::from(format!(
                                    "dns lookup failed: {e}"
                                ))
                            })?
                            .collect(),
                    },
                };
            if addrs.is_empty() {
                return Err(Box::<dyn std::error::Error + Send + Sync>::from(format!(
                    "dns: no addresses for {host}"
                )));
            }
            let addrs = guard.filter_allowed(addrs);
            if addrs.is_empty() {
                return Err(Box::<dyn std::error::Error + Send + Sync>::from(format!(
                    "ssrf guard: {host} resolves only to non-global addresses"
                )));
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// A `reqwest` client builder pre-configured with the SEC-01 connect-time
/// resolver. Every production upstream client (pooled, per-record, OAuth)
/// goes through here so the guard cannot be bypassed by a new code path.
pub fn guarded_client_builder(allow_cidrs: &[(std::net::IpAddr, u8)]) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(GuardedResolver::new(allow_cidrs.to_vec())))
}

/// Build a SEC-01-guarded client, fail-closed. Primary attempt uses the
/// platform TLS store; on failure the retry rebuilds the SAME guarded
/// builder without it (`tls_built_in_root_certs`) — the CIDR resolver and
/// redirect policy survive either way. There is deliberately no
/// unguarded fallback: a default `reqwest::Client::new()` here would
/// silently drop the SSRF allowlist on credential-bearing paths.
pub fn guarded_client(allow_cidrs: &[(std::net::IpAddr, u8)]) -> Result<reqwest::Client, String> {
    guarded_client_with_timeout(allow_cidrs, None)
}

/// [`guarded_client`] with an optional per-request timeout — the one
/// construction seam every guarded production client (pooled,
/// per-record, OAuth 30 s) goes through, so the SEC-01 resolver and
/// the fail-closed fallback cannot drift between call sites. Double
/// build failure surfaces `Err`; callers decide how to refuse.
pub fn guarded_client_with_timeout(
    allow_cidrs: &[(std::net::IpAddr, u8)],
    timeout: Option<Duration>,
) -> Result<reqwest::Client, String> {
    let with_timeout = |b: reqwest::ClientBuilder| match timeout {
        Some(t) => b.timeout(t),
        None => b,
    };
    let primary = with_timeout(guarded_client_builder(allow_cidrs))
        .build()
        .map_err(|e| format!("guarded client build: {e}"));
    let fallback = || {
        with_timeout(guarded_client_builder(allow_cidrs))
            .tls_built_in_root_certs(false)
            .build()
            .map_err(|e| format!("guarded client fallback build: {e}"))
    };
    client_or_guarded_fallback(primary, fallback)
}

/// [`guarded_client_builder`] with an injected resolver (test seam:
/// lets integration tests drive a counting/mapping DNS base through
/// the real [`GuardedResolver`] filter). Production wiring must use
/// [`guarded_client_builder`] — this exists so the guard's *use* on a
/// given path is testable, not so callers can bypass it.
#[cfg(feature = "test-fixtures")]
pub fn guarded_client_builder_with_resolver(
    resolver: Arc<dyn reqwest::dns::Resolve>,
) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver2(resolver)
}

/// Fail-closed guarded client over an injected resolver — the
/// resolver-supplied sibling of [`guarded_client_with_timeout`] with
/// the same primary/fallback build semantics.
#[cfg(feature = "test-fixtures")]
pub fn guarded_client_with_timeout_and_resolver(
    timeout: Option<Duration>,
    resolver: Arc<dyn reqwest::dns::Resolve>,
) -> Result<reqwest::Client, String> {
    let with_timeout = |b: reqwest::ClientBuilder| match timeout {
        Some(t) => b.timeout(t),
        None => b,
    };
    let primary = with_timeout(guarded_client_builder_with_resolver(resolver.clone()))
        .build()
        .map_err(|e| format!("guarded client build: {e}"));
    let fallback = move || {
        with_timeout(guarded_client_builder_with_resolver(resolver))
            .tls_built_in_root_certs(false)
            .build()
            .map_err(|e| format!("guarded client fallback build: {e}"))
    };
    client_or_guarded_fallback(primary, fallback)
}

/// Degradation seam for [`guarded_client`]: an `Err` primary retries via
/// the guarded-without-store builder; a double failure surfaces `Err`
/// (caller decides fail-fast) instead of an unguarded client. Split out
/// so the failure arms are testable without a broken platform store.
fn client_or_guarded_fallback(
    primary: Result<reqwest::Client, String>,
    fallback: impl FnOnce() -> Result<reqwest::Client, String>,
) -> Result<reqwest::Client, String> {
    match primary {
        Ok(c) => Ok(c),
        Err(e) => {
            tracing::error!(error = %e, "guarded client build failed; retrying guarded builder without platform TLS store");
            fallback()
        }
    }
}

/// Map a client-initialize failure from any transport onto
/// `UpstreamError`. `status_hint` is used when the transport's inner
/// reqwest error carries an HTTP status (401 → auth-required).
/// A failure with no status is `Unavailable`: see [`transport_failure`].
pub(crate) fn map_init_error(
    e: &rmcp::service::ClientInitializeError,
    status_hint: Option<u16>,
) -> UpstreamError {
    use rmcp::service::ClientInitializeError as E;
    match e {
        E::Cancelled => UpstreamError::Unavailable("connect cancelled".into()),
        E::ConnectionClosed(d) => UpstreamError::Unavailable(d.clone()),
        E::TransportError { error, .. } => {
            if let Some(status) = status_hint {
                return classify_http_status(status, format!("{error}"));
            }
            if let Some(status) = downcast_http_error(&*error.error) {
                return classify_http_status(status, format!("{error}"));
            }
            transport_failure(format!("{error}"))
        }
        other => UpstreamError::Protocol(format!("{other}")),
    }
}

// Classify an HTTP status from the transport error source chain. The
// `status_hint` path is legacy; the typed path downcasts the boxed source
// through `DynamicTransportError` to the concrete transport error
// (streamable/SSE) and then to `reqwest::Error`.
pub(crate) fn classify_http_status(status: u16, msg: String) -> UpstreamError {
    if status == 401 || status == 403 {
        UpstreamError::AuthRequired(format!("http {status}"))
    } else {
        UpstreamError::Unavailable(msg)
    }
}

fn downcast_http_error(boxed: &(dyn std::error::Error + Send + Sync + 'static)) -> Option<u16> {
    use rmcp::transport::{
        sse_client::SseTransportError, streamable_http_client::StreamableHttpError,
    };
    if let Some(she) = boxed.downcast_ref::<StreamableHttpError<reqwest::Error>>() {
        match she {
            StreamableHttpError::Client(req) => return req.status().map(|s| s.as_u16()),
            StreamableHttpError::AuthRequired(_) => return Some(401),
            _ => return None,
        }
    }
    if let Some(sse) = boxed.downcast_ref::<SseTransportError<reqwest::Error>>() {
        match sse {
            SseTransportError::Client(req) => return req.status().map(|s| s.as_u16()),
            _ => return None,
        }
    }
    if let Some(req) = boxed.downcast_ref::<reqwest::Error>() {
        return req.status().map(|s| s.as_u16());
    }
    None
}

/// Decrypted secrets for a connector (plan 02 task 3). Populated by the
/// supervisor from the encrypted store; the connector itself never touches
/// crypto. Query-param api keys are applied to the request URL.
impl fmt::Debug for AuthSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: BTreeMap<&String, &str> =
            self.headers.keys().map(|k| (k, "[REDACTED]")).collect();
        f.debug_struct("AuthSecrets")
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("headers", &headers)
            .finish()
    }
}

#[derive(Default, Clone)]
pub struct AuthSecrets {
    pub api_key: Option<String>,
    pub headers: BTreeMap<String, String>,
}

/// JSON-own result of `call_tool`.
#[derive(Debug, Clone, PartialEq)]
pub struct CallToolOutcome {
    pub content: Vec<serde_json::Value>,
    pub structured: Option<serde_json::Value>,
    pub is_error: bool,
}

/// Server-initiated request forwarded from an upstream. Carried as JSON so
/// `rmcp` types never cross the delegate boundary.
#[derive(Debug, Clone)]
pub enum RelayRequest {
    CreateMessage(serde_json::Value),
    CreateElicitation(serde_json::Value),
    ListRoots,
}

/// Delegate installed by the supervisor per inbound session (plan 03 task
/// 6 points it at the inbound client peer).
type RelayFuture = Pin<Box<dyn Future<Output = Result<serde_json::Value, McpError>> + Send>>;
type RelayFn = dyn Fn(RelayRequest) -> RelayFuture + Send + Sync;

pub struct RelayDelegate {
    handler: Arc<RelayFn>,
}

impl RelayDelegate {
    pub fn new<F, Fut>(f: F) -> Self
    where
        F: Fn(RelayRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<serde_json::Value, McpError>> + Send + 'static,
    {
        Self {
            handler: Arc::new(move |req| Box::pin(f(req))),
        }
    }
}
/// Forwards upstream notifications to the inbound client peer (plan 03
/// T19). Installed on the layer-2 session's `RelayClient` so progress,
/// logging and list-changed notifications flow without a traits round-trip.
#[derive(Clone)]
pub struct RelaySink {
    peer: Peer<rmcp::RoleServer>,
    /// Serialized client progress tokens registered for this inbound
    /// session. Upstream progress is forwarded only when its token is in
    /// this set; the token itself is never rewritten (T19). Empty set =
    /// no client request asked for progress, so all upstream progress is
    /// dropped rather than leaked with a foreign token.
    progress_tokens: Arc<std::sync::Mutex<std::collections::HashSet<serde_json::Value>>>,
    /// Bounds concurrently spawned relay-forward tasks; on saturation the
    /// notification is dropped with a warning instead of spawning
    /// unboundedly.
    spawn_permits: Arc<tokio::sync::Semaphore>,
}

impl RelaySink {
    pub fn new(peer: Peer<rmcp::RoleServer>) -> Self {
        Self {
            peer,
            progress_tokens: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
            spawn_permits: Arc::new(tokio::sync::Semaphore::new(64)),
        }
    }

    /// Register a client progress token (serialized form) as active.
    pub fn register_progress_token(&self, token: serde_json::Value) {
        lock_recover(&self.progress_tokens).insert(token);
    }

    /// Forget a client progress token (request completed).
    pub fn forget_progress_token(&self, token: &serde_json::Value) {
        lock_recover(&self.progress_tokens).remove(token);
    }

    /// Number of client progress tokens still registered (test seam: M3
    /// pins that a finished call leaves none behind, even when its
    /// session disappears mid-call).
    #[cfg(feature = "test-fixtures")]
    pub fn registered_progress_tokens(&self) -> usize {
        lock_recover(&self.progress_tokens).len()
    }

    fn spawn_progress(&self, params: ProgressNotificationParam) {
        let token = match serde_json::to_value(&params.progress_token) {
            Ok(v) => v,
            Err(_) => return,
        };
        let active = lock_recover(&self.progress_tokens).contains(&token);
        if !active {
            tracing::debug!(
                token = %token,
                "upstream progress dropped (token not registered by client)"
            );
            return;
        }
        let peer = self.peer.clone();
        self.spawn_bounded("progress", async move {
            if let Err(e) = peer.notify_progress(params).await {
                tracing::debug!(error = %e, "relay progress to client failed");
            }
        });
    }

    fn spawn_bounded<F>(&self, what: &'static str, fut: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        match self.spawn_permits.clone().try_acquire_owned() {
            Ok(permit) => {
                tokio::spawn(async move {
                    let _permit = permit;
                    fut.await;
                });
            }
            Err(_) => {
                tracing::warn!(what, "relay spawn saturated; dropping notification");
            }
        }
    }

    fn spawn_logging(&self, params: LoggingMessageNotificationParam) {
        let peer = self.peer.clone();
        self.spawn_bounded("logging", async move {
            if let Err(e) = peer.notify_logging_message(params).await {
                tracing::debug!(error = %e, "relay logging to client failed");
            }
        });
    }

    fn spawn_tool_list_changed(&self) {
        let peer = self.peer.clone();
        self.spawn_bounded("tool_list_changed", async move {
            if let Err(e) = peer.notify_tool_list_changed().await {
                tracing::debug!(error = %e, "relay tool list changed to client failed");
            }
        });
    }
}

/// Handler injected into every connector session: relays the
/// server-initiated surface (sampling, elicitation, roots) to whatever
/// delegate the session installed. Without a delegate, requests are
/// declined with method-not-found (plan 02 default posture).
#[derive(Clone, Default)]
pub struct RelayClient {
    inner: Arc<RelayInner>,
}

type ProgressHook = Arc<dyn Fn(ProgressNotificationParam) + Send + Sync>;
type LoggingHook = Arc<dyn Fn(LoggingMessageNotificationParam) + Send + Sync>;

#[derive(Default)]
struct RelayInner {
    relay: std::sync::Mutex<Option<RelayDelegate>>,
    /// Invoked when the upstream sends `notifications/tools/list_changed`
    /// (layer-1 supervisor refreshes its tool cache).
    tool_changed: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Forwarded to the inbound client peer (plan 03 T19); layer-1 sessions
    /// have no inbound peer and drop these notifications.
    inbound: std::sync::Mutex<Option<RelaySink>>,
    upstream_progress: std::sync::Mutex<Option<ProgressHook>>,
    upstream_logging: std::sync::Mutex<Option<LoggingHook>>,
}

impl RelayClient {
    pub fn new() -> Self {
        Self::default()
    }

    /// Install the delegate invoked for server-initiated requests.
    pub fn set_delegate(&self, delegate: RelayDelegate) {
        *lock_recover(&self.inner.relay) = Some(delegate);
    }

    /// Install the callback fired on upstream `tools/list_changed`.
    pub fn set_tool_changed(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *lock_recover(&self.inner.tool_changed) = Some(f);
    }

    /// Install the notification sink forwarding upstream progress,
    /// logging and `tools/list_changed` to the inbound client (T19).
    pub fn set_inbound_sink(&self, sink: RelaySink) {
        *lock_recover(&self.inner.inbound) = Some(sink);
    }

    pub fn inbound_sink(&self) -> Option<RelaySink> {
        lock_recover(&self.inner.inbound).clone()
    }

    /// Install hooks fired for layer-1 sessions (supervisor cache refresh);
    /// distinct from the inbound sink, which layer 2 uses.
    pub fn set_upstream_hooks(&self, on_progress: ProgressHook, on_logging: LoggingHook) {
        *lock_recover(&self.inner.upstream_progress) = Some(on_progress);
        *lock_recover(&self.inner.upstream_logging) = Some(on_logging);
    }

    async fn forward(&self, req: RelayRequest) -> Result<serde_json::Value, McpError> {
        let handler = {
            let guard = lock_recover(&self.inner.relay);
            guard.as_ref().map(|d| Arc::clone(&d.handler))
        };
        let Some(handler) = handler else {
            return Err(match &req {
                RelayRequest::CreateMessage(_) => {
                    McpError::method_not_found::<rmcp::model::CreateMessageRequestMethod>()
                }
                RelayRequest::CreateElicitation(_) => {
                    McpError::method_not_found::<rmcp::model::ElicitationCreateRequestMethod>()
                }
                RelayRequest::ListRoots => {
                    McpError::method_not_found::<rmcp::model::ListRootsRequestMethod>()
                }
            });
        };
        handler(req).await
    }
}

impl fmt::Debug for RelayClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayClient").finish_non_exhaustive()
    }
}

impl ClientHandler for RelayClient {
    async fn create_message(
        &self,
        params: CreateMessageRequestParam,
        _context: RequestContext<RoleClient>,
    ) -> Result<CreateMessageResult, McpError> {
        let value = self
            .forward(RelayRequest::CreateMessage(
                serde_json::to_value(&params)
                    .map_err(|e| McpError::internal_error(format!("serialize: {e}"), None))?,
            ))
            .await?;
        serde_json::from_value(value)
            .map_err(|e| McpError::internal_error(format!("deserialize: {e}"), None))
    }

    async fn create_elicitation(
        &self,
        params: CreateElicitationRequestParam,
        _context: RequestContext<RoleClient>,
    ) -> Result<CreateElicitationResult, McpError> {
        let value = self
            .forward(RelayRequest::CreateElicitation(
                serde_json::to_value(&params)
                    .map_err(|e| McpError::internal_error(format!("serialize: {e}"), None))?,
            ))
            .await?;
        serde_json::from_value(value)
            .map_err(|e| McpError::internal_error(format!("deserialize: {e}"), None))
    }

    async fn list_roots(
        &self,
        _context: RequestContext<RoleClient>,
    ) -> Result<ListRootsResult, McpError> {
        let value = self.forward(RelayRequest::ListRoots).await?;
        serde_json::from_value(value)
            .map_err(|e| McpError::internal_error(format!("deserialize: {e}"), None))
    }

    async fn on_progress(
        &self,
        params: ProgressNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        if let Some(sink) = self.inbound_sink() {
            sink.spawn_progress(params);
            return;
        }
        let hook = lock_recover(&self.inner.upstream_progress).clone();
        if let Some(f) = hook {
            f(params);
        } else {
            tracing::debug!("upstream progress dropped (no inbound session)");
        }
    }

    async fn on_logging_message(
        &self,
        params: LoggingMessageNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        if let Some(sink) = self.inbound_sink() {
            sink.spawn_logging(params.clone());
        }
        let hook = lock_recover(&self.inner.upstream_logging).clone();
        if let Some(f) = hook {
            f(params);
        } else if self.inbound_sink().is_none() {
            tracing::debug!(
                severity = ?params.level,
                logger = ?params.logger,
                "upstream logging message"
            );
        }
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        tracing::debug!("upstream tool list changed");
        if let Some(sink) = self.inbound_sink() {
            sink.spawn_tool_list_changed();
        }
        let hook = lock_recover(&self.inner.tool_changed).clone();
        if let Some(f) = hook {
            f();
        }
    }

    fn get_info(&self) -> ClientInfo {
        ClientInfo {
            protocol_version: ProtocolVersion::LATEST,
            capabilities: ClientCapabilities::builder()
                .enable_sampling()
                .enable_elicitation()
                .enable_roots()
                .build(),
            client_info: Implementation::from_build_env(),
        }
    }
}

/// Server-initiated relay handle over a live upstream session. Wraps the
/// upstream peer (client→server notifications) and — once the inbound
/// session installs it — the inbound client peer, which is what actually
/// carries sampling/elicitation/roots to the real client (plan 03 task 6).
#[derive(Clone)]
pub struct RelayHandle {
    upstream: Peer<RoleClient>,
    inbound: Arc<std::sync::Mutex<Option<Peer<rmcp::RoleServer>>>>,
    ct: CancellationToken,
    relay_client: RelayClient,
}

impl RelayHandle {
    fn new(upstream: Peer<RoleClient>, ct: CancellationToken, relay_client: RelayClient) -> Self {
        Self {
            upstream,
            inbound: Arc::new(std::sync::Mutex::new(None)),
            ct,
            relay_client,
        }
    }

    /// The `RelayClient` driving this session (delegate/sink installs).
    pub fn relay_client(&self) -> &RelayClient {
        &self.relay_client
    }

    /// Install the inbound client peer for this session (plan 03).
    pub fn set_inbound_peer(&self, peer: Peer<rmcp::RoleServer>) {
        *lock_recover(&self.inbound) = Some(peer);
    }

    fn inbound(&self) -> Result<Peer<rmcp::RoleServer>, McpError> {
        lock_recover(&self.inbound)
            .clone()
            .ok_or_else(|| McpError::internal_error("client does not support sampling", None))
    }

    /// Ask the inbound client to sample (server → client, plan 03).
    pub async fn create_message(
        &self,
        params: serde_json::Value,
    ) -> Result<CreateMessageResult, McpError> {
        let parsed: CreateMessageRequestParam = serde_json::from_value(params)
            .map_err(|e| McpError::internal_error(format!("bad params: {e}"), None))?;
        self.inbound()?
            .create_message(parsed)
            .await
            .map_err(service_error_to_mcp)
    }

    /// Ask the inbound client for interactive input (server → client).
    pub async fn create_elicitation(
        &self,
        params: serde_json::Value,
    ) -> Result<CreateElicitationResult, McpError> {
        let parsed: CreateElicitationRequestParam = serde_json::from_value(params)
            .map_err(|e| McpError::internal_error(format!("bad params: {e}"), None))?;
        self.inbound()?
            .create_elicitation(parsed)
            .await
            .map_err(service_error_to_mcp)
    }

    /// Ask the inbound client for its roots (server → client).
    pub async fn list_roots(&self) -> Result<ListRootsResult, McpError> {
        self.inbound()?
            .list_roots()
            .await
            .map_err(service_error_to_mcp)
    }

    /// Forward a progress notification upstream (original token preserved).
    pub async fn notify_progress(&self, params: serde_json::Value) -> Result<(), McpError> {
        let parsed: ProgressNotificationParam = serde_json::from_value(params)
            .map_err(|e| McpError::internal_error(format!("bad params: {e}"), None))?;
        self.upstream
            .notify_progress(parsed)
            .await
            .map_err(service_error_to_mcp)
    }

    /// Cancel an in-flight upstream request by its original id.
    pub async fn notify_cancelled(
        &self,
        request_id: serde_json::Value,
        reason: Option<String>,
    ) -> Result<(), McpError> {
        let request_id = serde_json::from_value(request_id)
            .map_err(|e| McpError::internal_error(format!("bad request id: {e}"), None))?;
        self.upstream
            .send_notification(ClientNotification::CancelledNotification(
                CancelledNotification {
                    method: Default::default(),
                    params: CancelledNotificationParam { request_id, reason },
                    extensions: Default::default(),
                },
            ))
            .await
            .map_err(service_error_to_mcp)
    }

    pub fn cancel(&self) {
        self.ct.cancel();
    }
}

fn service_error_to_mcp(e: ServiceError) -> McpError {
    match e {
        ServiceError::McpError(m) => m,
        other => McpError::internal_error(format!("{other}"), None),
    }
}

impl fmt::Debug for UpstreamConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpstreamConnection")
            .field("server_id", &self.server_id)
            .finish_non_exhaustive()
    }
}

/// A live upstream session.
pub struct UpstreamConnection {
    service: RunningService<RoleClient, RelayClient>,
    server_id: String,
    ct: CancellationToken,
}

impl UpstreamConnection {
    pub(crate) fn new(
        service: RunningService<RoleClient, RelayClient>,
        server_id: String,
        ct: CancellationToken,
    ) -> Self {
        Self {
            service,
            server_id,
            ct,
        }
    }

    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    pub async fn list_tools(&self) -> Result<Vec<ToolDef>, UpstreamError> {
        let tools = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.service.list_all_tools(),
        )
        .await
        .map_err(|_| UpstreamError::Unavailable("list_tools timed out".into()))?
        .map_err(|e| service_error_to_upstream(&e))?;
        Ok(tools.iter().map(tool_def_from_rmcp).collect())
    }

    pub async fn call_tool(
        &self,
        name: &str,
        args: Option<serde_json::Map<String, serde_json::Value>>,
    ) -> Result<CallToolOutcome, UpstreamError> {
        let param = CallToolRequestParam {
            name: name.to_owned().into(),
            arguments: args,
        };
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            self.service.call_tool(param),
        )
        .await
        .map_err(|_| UpstreamError::Unavailable("call_tool timed out".into()))?
        .map_err(|e| service_error_to_upstream(&e))?;
        Ok(call_outcome_from_rmcp(result))
    }

    /// Like [`Self::call_tool`] but carries the inbound client's progress
    /// token verbatim in `_meta.progressToken` (T19: never remapped).
    /// rmcp stamps its own token first; `PeerRequestOptions::meta`
    /// extends after, so the client token wins on the wire.
    pub async fn call_tool_with_progress(
        &self,
        name: &str,
        args: Option<serde_json::Map<String, serde_json::Value>>,
        token: rmcp::model::ProgressToken,
    ) -> Result<CallToolOutcome, UpstreamError> {
        let mut meta = rmcp::model::Meta::new();
        meta.set_progress_token(token);
        let options = rmcp::service::PeerRequestOptions {
            timeout: Some(std::time::Duration::from_secs(120)),
            meta: Some(meta),
        };
        let request = rmcp::model::ClientRequest::CallToolRequest(rmcp::model::Request::new(
            CallToolRequestParam {
                name: name.to_owned().into(),
                arguments: args,
            },
        ));
        let handle = self
            .service
            .send_cancellable_request(request, options)
            .await
            .map_err(|e| service_error_to_upstream(&e))?;
        let result = handle
            .await_response()
            .await
            .map_err(|e| service_error_to_upstream(&e))?;
        let rmcp::model::ServerResult::CallToolResult(result) = result else {
            return Err(UpstreamError::Protocol("unexpected response".into()));
        };
        Ok(call_outcome_from_rmcp(result))
    }

    pub fn relay(&self) -> RelayHandle {
        RelayHandle::new(
            self.service.peer().clone(),
            self.ct.clone(),
            self.service.service().clone(),
        )
    }

    /// Test hook: tear the session down (for STDIO this kills the child)
    /// so the next request fails fast with `Unavailable`, like a dead
    /// upstream. The supervisor treats it as reconnect work.
    pub async fn kill_child(&self) {
        self.ct.cancel();
    }

    /// Health probe: `ping` request to the upstream (supervisor layer 1).
    pub async fn ping(&self) -> Result<(), UpstreamError> {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.service
                .send_request(rmcp::model::ClientRequest::PingRequest(
                    rmcp::model::PingRequest {
                        method: rmcp::model::PingRequestMethod,
                        extensions: Default::default(),
                    },
                )),
        )
        .await
        .map_err(|_| UpstreamError::Unavailable("ping timed out".into()))?
        .map(|_| ())
        .map_err(|e| service_error_to_upstream(&e))
    }

    /// True once the underlying transport has died (supervisor watch poll).
    pub fn is_transport_closed(&self) -> bool {
        self.service.is_transport_closed()
    }

    pub async fn close(self) {
        self.ct.cancel();
        // Bound the join: `RunningService::cancel` cancels the serve
        // loop's token and then awaits its JoinHandle. A transport wedged
        // mid-send (dead streamable session, hung stdio child) can keep
        // that task alive indefinitely, which froze the supervisor loop
        // on its teardown path — the loop never returned, never
        // reconnected, and (handle dropped) reported its last status
        // forever. Dropping the service after the bound aborts the join
        // by detachment instead of blocking supervision.
        match tokio::time::timeout(Duration::from_secs(5), self.service.cancel()).await {
            Ok(_) => {}
            Err(_) => {
                tracing::warn!(server_id = %self.server_id, "upstream service cancel timed out; detaching");
            }
        }
    }

    /// Per-session cancellation token (supervisor invalidation on
    /// `Updated`/`Removed`): cancelling it tears this session down.
    pub fn session_ct(&self) -> CancellationToken {
        self.ct.clone()
    }
}

pub(crate) fn tool_def_from_rmcp(tool: &rmcp::model::Tool) -> ToolDef {
    ToolDef {
        name: tool.name.to_string(),
        title: tool.title.clone(),
        description: tool.description.as_deref().map(str::to_owned),
        input_schema: serde_json::Value::Object((*tool.input_schema).clone()),
    }
}

/// Serialize one rmcp `Content` block to the MCP-standard JSON shape so
/// every variant (text/image/audio/resource/resource_link) survives the
/// JSON-own `CallToolOutcome` boundary. Resource contents are flattened
/// (`{uri, text|blob, mimeType}`) instead of rmcp's externally-tagged
/// enum shape.
pub(crate) fn content_to_json(c: &rmcp::model::Content) -> serde_json::Value {
    use rmcp::model::RawContent;
    let mut value = match &c.raw {
        RawContent::Text(t) => {
            let mut map = serde_json::Map::new();
            map.insert("type".into(), serde_json::Value::String("text".into()));
            map.insert("text".into(), serde_json::Value::String(t.text.clone()));
            if let Some(meta) = &t.meta {
                map.insert(
                    "_meta".into(),
                    serde_json::to_value(meta).unwrap_or(serde_json::Value::Null),
                );
            }
            serde_json::Value::Object(map)
        }
        RawContent::Image(i) => {
            let mut map = serde_json::Map::new();
            map.insert("type".into(), serde_json::Value::String("image".into()));
            map.insert("data".into(), serde_json::Value::String(i.data.clone()));
            map.insert(
                "mimeType".into(),
                serde_json::Value::String(i.mime_type.clone()),
            );
            if let Some(meta) = &i.meta {
                map.insert(
                    "_meta".into(),
                    serde_json::to_value(meta).unwrap_or(serde_json::Value::Null),
                );
            }
            serde_json::Value::Object(map)
        }
        RawContent::Audio(a) => serde_json::json!({
            "type": "audio",
            "data": a.data,
            "mimeType": a.mime_type,
        }),
        RawContent::Resource(r) => {
            let mut map = serde_json::Map::new();
            map.insert("type".into(), serde_json::Value::String("resource".into()));
            map.insert("resource".into(), flatten_resource_contents(&r.resource));
            if let Some(meta) = &r.meta {
                map.insert(
                    "_meta".into(),
                    serde_json::to_value(meta).unwrap_or(serde_json::Value::Null),
                );
            }
            serde_json::Value::Object(map)
        }
        RawContent::ResourceLink(_) => {
            serde_json::to_value(&c.raw).unwrap_or(serde_json::Value::Null)
        }
    };
    if let Some(annotations) = &c.annotations
        && let serde_json::Value::Object(map) = &mut value
    {
        map.insert(
            "annotations".into(),
            serde_json::to_value(annotations).unwrap_or(serde_json::Value::Null),
        );
    }
    value
}

fn flatten_resource_contents(rc: &rmcp::model::ResourceContents) -> serde_json::Value {
    match serde_json::to_value(rc) {
        Ok(serde_json::Value::Object(map)) if map.len() == 1 => {
            map.into_values().next().unwrap_or(serde_json::Value::Null)
        }
        Ok(other) => other,
        Err(_) => serde_json::Value::Null,
    }
}

pub(crate) fn call_outcome_from_rmcp(result: rmcp::model::CallToolResult) -> CallToolOutcome {
    let content = result.content.iter().map(content_to_json).collect();
    CallToolOutcome {
        content,
        structured: result.structured_content,
        is_error: result.is_error.unwrap_or(false),
    }
}

pub(crate) fn service_error_to_upstream(e: &ServiceError) -> UpstreamError {
    use rmcp::service::ServiceError as SE;
    match e {
        SE::McpError(m) => UpstreamError::Protocol(format!("{m}")),
        SE::TransportClosed => UpstreamError::Unavailable("transport closed".into()),
        SE::UnexpectedResponse => UpstreamError::Protocol("unexpected response".into()),
        SE::TransportSend(dyn_err) => {
            if let Some(status) = downcast_http_error(&*dyn_err.error) {
                return classify_http_status(status, format!("{dyn_err}"));
            }
            UpstreamError::Unavailable(format!("{dyn_err}"))
        }
        _ => UpstreamError::Unavailable(format!("{e}")),
    }
}

/// Build a reqwest client carrying the record's custom headers and the
/// header-location api key. Query-param keys ride on the URL instead.
pub(crate) fn build_reqwest_client(
    rec: &McpServerRecord,
    secrets: &AuthSecrets,
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<reqwest::Client, UpstreamError> {
    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in &secrets.headers {
        let hname = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|e| UpstreamError::Config(format!("bad header name {name:?}: {e}")))?;
        let hvalue = reqwest::header::HeaderValue::from_str(value)
            .map_err(|e| UpstreamError::Config(format!("bad header {name}: {e}")))?;
        headers.insert(hname, hvalue);
    }
    if rec
        .auth_config
        .api_key
        .as_ref()
        .is_some_and(|k| k.location == ApiKeyLocation::Header)
        && let (Some(key), Some(cfg)) = (&secrets.api_key, &rec.auth_config.api_key)
    {
        let hname = reqwest::header::HeaderName::from_bytes(cfg.name.as_bytes())
            .map_err(|e| UpstreamError::Config(format!("bad api key header: {e}")))?;
        let hvalue = reqwest::header::HeaderValue::from_str(key)
            .map_err(|e| UpstreamError::Config(format!("bad api key value: {e}")))?;
        headers.insert(hname, hvalue);
    }
    guarded_client_builder(allow_cidrs)
        .default_headers(headers)
        .build()
        .map_err(|e| UpstreamError::Config(format!("reqwest build: {e}")))
}
/// Apply a query-location api key to the endpoint URL.
pub(crate) fn apply_query_api_key(
    rec: &McpServerRecord,
    secrets: &AuthSecrets,
    url: &str,
) -> String {
    let Some(cfg) = &rec.auth_config.api_key else {
        return url.to_string();
    };
    if cfg.location != ApiKeyLocation::Query {
        return url.to_string();
    }
    let Some(key) = &secrets.api_key else {
        return url.to_string();
    };
    // Proper query encoding: a raw concat would let a key containing
    // `&`, `#`, or `=` inject extra parameters or truncate the URL.
    // Unparseable URLs (relative/dev fixtures) keep the legacy concat.
    match url::Url::parse(url) {
        Ok(mut parsed) => {
            parsed.query_pairs_mut().append_pair(&cfg.name, key);
            parsed.to_string()
        }
        Err(_) => {
            let sep = if url.contains('?') { '&' } else { '?' };
            format!("{url}{sep}{}={key}", cfg.name)
        }
    }
}

/// Connector entry point (plan 02 task 3): dispatch by transport.
pub struct Connector;

impl Connector {
    // NOTE: there is deliberately no `connect` shortcut without a
    // runtime argument — STDIO records must always name their
    // `RuntimeService` (host-only via `RuntimeService::host_only()`)
    // so managed-runtime resolution can never be silently bypassed
    // by a future caller forgetting the parameter.
    /// Connect with a caller-provided relay (so the supervisor's
    /// `tools/list_changed` hook is the live one) and an optional shared
    /// `reqwest` client (connection pooling across layer-2 sessions).
    /// `runtime` is required-by-value for STDIO resolution semantics:
    /// pass `Some(&svc)` for managed resolution or
    /// `Some(&RuntimeService::host_only())` equivalents via a kept
    /// service for host-only; `None` is only for non-STDIO transports
    /// (where it is ignored) and tests that explicitly drive host-only
    /// resolution through `connect_wrapped`.
    pub async fn connect_with(
        rec: &McpServerRecord,
        secrets: &AuthSecrets,
        ct: CancellationToken,
        relay: RelayClient,
        shared_client: Option<reqwest::Client>,
        allow_cidrs: &[(std::net::IpAddr, u8)],
        runtime: Option<&runtime::RuntimeService>,
    ) -> Result<UpstreamConnection, UpstreamError> {
        match rec.transport {
            crate::types::Transport::StreamableHttp => {
                streamable::connect_wrapped(rec, secrets, ct, relay, shared_client, allow_cidrs)
                    .await
            }
            crate::types::Transport::Sse => {
                sse::connect_wrapped(rec, secrets, ct, relay, shared_client, allow_cidrs).await
            }
            crate::types::Transport::Stdio => stdio::connect_wrapped(rec, ct, relay, runtime).await,
        }
    }
}

/// A transport failure carries no status when the connection never got a
/// response (refused, reset, timeout). `401`/`403` in free text is not
/// evidence of one: a closed port whose number contains `401`
/// (`127.0.0.1:37401`) or a proxy body mentioning "401" must not be read
/// as an auth failure, because that parks a merely-dead server in
/// `NeedsReauth` where no reconnect can ever heal it.
pub(crate) fn transport_failure(msg: String) -> UpstreamError {
    UpstreamError::Unavailable(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dead upstream (no HTTP response at all) is `Unavailable` whatever
    /// the text says, and a real 401/403 still is not. The failure that
    /// started this: a refused connection to a port whose number contains
    /// `401` (e.g. `127.0.0.1:37401`) was read as an auth failure, parking
    /// a merely-dead server in `NeedsReauth`.
    #[tokio::test]
    async fn dead_port_is_unavailable_even_when_its_number_looks_like_401() {
        // Bind then drop so the port is free (hence refused) and its number
        // contains "401".
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut addr = listener.local_addr().unwrap();
        drop(listener);
        if !addr.port().to_string().contains("401") {
            // Retry a bounded number of times for a port whose number
            // contains "401"; the OS assigns ports in a small range.
            for _ in 0..200 {
                let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let a = l.local_addr().unwrap();
                drop(l);
                if a.port().to_string().contains("401") {
                    addr = a;
                    break;
                }
            }
        }
        let url = format!("http://{addr}/mcp");
        assert!(
            url.contains("401"),
            "fixture must contain 401 in the port: {url}"
        );
        let rec = crate::types::McpServerRecord {
            id: "srv-1".into(),
            slug: "echo".into(),
            name: "Echo".into(),
            transport: crate::types::Transport::StreamableHttp,
            url: Some(url.clone()),
            command: None,
            args: vec![],
            env: Default::default(),
            auth_mode: crate::types::AuthMode::None,
            auth_config: crate::types::AuthConfig::default(),
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        };
        let secrets = AuthSecrets {
            api_key: None,
            headers: BTreeMap::new(),
        };
        let out = Connector::connect_with(
            &rec,
            &secrets,
            tokio_util::sync::CancellationToken::new(),
            RelayClient::new(),
            None,
            &[],
            None,
        )
        .await;
        assert!(
            matches!(out, Err(UpstreamError::Unavailable(_))),
            "dead port must be unavailable: {out:?}"
        );
        assert!(matches!(
            classify_http_status(401, "x".into()),
            UpstreamError::AuthRequired(_)
        ));
        assert!(matches!(
            classify_http_status(403, "x".into()),
            UpstreamError::AuthRequired(_)
        ));
        assert!(matches!(
            classify_http_status(500, "x".into()),
            UpstreamError::Unavailable(_)
        ));
        // Text-only evidence is never auth: that is what misread the port.
        assert!(matches!(
            transport_failure(format!("error sending request for url ({url})")),
            UpstreamError::Unavailable(_)
        ));
    }

    /// Ship#3 coverage: `GuardedResolver` Debug shows allowlist +
    /// base presence, never resolves or leaks resolver internals.
    #[test]
    fn guarded_resolver_debug_shows_shape() {
        let plain = GuardedResolver::new(Vec::new());
        let rendered = format!("{plain:?}");
        assert!(rendered.contains("GuardedResolver"), "{rendered}");
        assert!(rendered.contains("base: false"), "{rendered}");
        let with_base =
            GuardedResolver::with_base(Vec::new(), std::sync::Arc::new(TrivialResolver));
        let rendered = format!("{with_base:?}");
        assert!(rendered.contains("base: true"), "{rendered}");
    }

    struct TrivialResolver;

    impl reqwest::dns::Resolve for TrivialResolver {
        fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
            Box::pin(async { Ok(Box::new(std::iter::empty()) as reqwest::dns::Addrs) })
        }
    }

    #[test]
    fn auth_secrets_debug_redacts_values() {
        let secrets = AuthSecrets {
            api_key: Some("s3cr3t-key-value".into()),
            headers: BTreeMap::from([(
                "Authorization".to_string(),
                "Bearer s3cr3t-token".to_string(),
            )]),
        };
        let rendered = format!("{secrets:?}");
        assert!(!rendered.contains("s3cr3t-key-value"), "{rendered}");
        assert!(!rendered.contains("s3cr3t-token"), "{rendered}");
        assert!(rendered.contains("[REDACTED]"), "{rendered}");
    }

    #[test]
    fn call_outcome_preserves_image_and_text_shapes() {
        let result = rmcp::model::CallToolResult {
            content: vec![
                rmcp::model::Content::image("aGVsbG8=", "image/png"),
                rmcp::model::Content::text("hi"),
            ],
            structured_content: None,
            is_error: Some(false),
            meta: None,
        };
        let out = call_outcome_from_rmcp(result);
        assert_eq!(
            out.content[0],
            serde_json::json!({"type": "image", "data": "aGVsbG8=", "mimeType": "image/png"})
        );
        assert_eq!(
            out.content[1],
            serde_json::json!({"type": "text", "text": "hi"})
        );
    }

    #[test]
    fn call_outcome_preserves_resource_link_shape() {
        let link = rmcp::model::RawContent::resource_link(rmcp::model::RawResource {
            uri: "file:///test.txt".into(),
            name: "test.txt".into(),
            title: None,
            description: Some("A test file".into()),
            mime_type: Some("text/plain".into()),
            size: Some(100),
            icons: None,
        });
        let content = rmcp::model::Content {
            raw: link,
            annotations: None,
        };
        let json = content_to_json(&content);
        assert_eq!(json["type"], "resource_link");
        assert_eq!(json["uri"], "file:///test.txt");
        assert_eq!(json["name"], "test.txt");
        assert_eq!(json["mimeType"], "text/plain");
    }

    #[test]
    fn lock_recover_survives_poisoned_mutex() {
        // Poison the mutex via a panicking holder thread, then prove
        // `lock_recover` still hands out the guard (no panic propagates
        // into supervisor/handler paths).
        let mutex = std::sync::Arc::new(std::sync::Mutex::new(41u32));
        let held = mutex.clone();
        let _ = std::thread::spawn(move || {
            let _guard = held.lock().unwrap();
            panic!("intentional poison for lock_recover test");
        })
        .join();
        assert!(mutex.is_poisoned(), "setup must actually poison");
        let mut guard = lock_recover(&mutex);
        assert_eq!(*guard, 41, "pre-panic value survives recovery");
        *guard = 42;
        drop(guard);
        assert_eq!(*lock_recover(&mutex), 42, "recovered guard stays usable");
    }
}

#[cfg(test)]
mod guarded_client_tests {
    use super::*;

    /// RED→GREEN pin for Blocker 1: a failed primary build must never
    /// yield an unguarded client — the fallback rebuilds the SAME
    /// guarded builder. Proven through the RETURNED client: for a
    /// name that resolves nowhere (`retry.invalid`, RFC 2606),
    /// `GuardedResolver` is the only layer that prefixes its lookup
    /// failure with "dns lookup failed:" — a builder without
    /// `.dns_resolver(...)` surfaces the bare system error instead,
    /// so removing the resolver wiring turns this red. (A refusal
    /// pin against a live non-global answer needs controlled DNS;
    /// the resolver's `allows`/refusal arms are unit-pinned in
    /// `guarded_resolver_tests`.)
    #[tokio::test]
    async fn failed_primary_falls_back_to_guarded_client_not_unguarded() {
        let fallback_client = client_or_guarded_fallback(
            Err("forced primary failure".into()),
            || guarded_client(&[]),
        )
        .unwrap_or_else(|e| panic!("guarded fallback must build: {e}"));
        let err = fallback_client
            .get("http://retry.invalid/")
            .send()
            .await
            .expect_err("unresolvable name must fail through the resolver");
        let chain = format!("{err} {err:?}");
        assert!(
            chain.contains("dns lookup failed"),
            "failure must come from the fallback client's GuardedResolver: {err:?}"
        );
    }

    /// Double failure surfaces `Err` — never a bare client. This is the
    /// arm that keeps a poisoned TLS stack fail-closed at boot.
    #[test]
    fn double_build_failure_is_an_error_not_an_unguarded_client() {
        let result = client_or_guarded_fallback(
            Err::<reqwest::Client, _>("forced primary failure".into()),
            || Err("forced double failure".into()),
        );
        assert!(result.is_err(), "double failure must not produce a client");
    }

    /// The primary path carries the same resolver (no regression: the
    /// fallback was added without weakening the happy path). Same
    /// discriminator as the fallback pin, through the primary client.
    #[tokio::test]
    async fn guarded_client_primary_carries_the_resolver() {
        let client = guarded_client(&[]).expect("primary guarded build");
        let err = client
            .get("http://retry.invalid/")
            .send()
            .await
            .expect_err("unresolvable name must fail through the resolver");
        let chain = format!("{err} {err:?}");
        assert!(
            chain.contains("dns lookup failed"),
            "failure must come from the primary client's GuardedResolver: {err:?}"
        );
    }
}

#[cfg(test)]
mod guarded_resolver_tests {
    use super::GuardedResolver;
    use std::net::{IpAddr, SocketAddr};
    use std::str::FromStr;

    fn resolver(allow: &str) -> GuardedResolver {
        let cidrs = if allow.is_empty() {
            Vec::new()
        } else {
            allow
                .split(',')
                .map(|c| {
                    let (ip, prefix) = c.split_once('/').unwrap();
                    (ip.parse::<IpAddr>().unwrap(), prefix.parse::<u8>().unwrap())
                })
                .collect()
        };
        GuardedResolver::new(cidrs)
    }

    fn allows(r: &GuardedResolver, ip: &str) -> bool {
        r.allows(ip.parse().unwrap())
    }

    #[test]
    fn allows_global_and_loopback_rejects_private_and_metadata() {
        let r = resolver("");
        assert!(allows(&r, "93.184.216.34"), "global allowed");
        assert!(allows(&r, "127.0.0.1"), "loopback allowed (local upstream)");
        assert!(allows(&r, "::1"), "ipv6 loopback allowed");
        assert!(!allows(&r, "169.254.169.254"), "cloud metadata rejected");
        assert!(!allows(&r, "10.0.0.5"), "RFC1918 rejected");
        assert!(!allows(&r, "192.168.1.1"), "RFC1918 rejected");
        assert!(!allows(&r, "100.64.0.1"), "CGNAT rejected");
        assert!(!allows(&r, "fd00::1"), "ULA rejected");
    }

    #[test]
    fn allowlisted_cidr_opens_only_that_range() {
        let r = resolver("192.168.0.0/16");
        assert!(allows(&r, "192.168.7.7"));
        assert!(!allows(&r, "10.0.0.5"));
        assert!(!allows(&r, "169.254.169.254"));
    }

    #[tokio::test]
    async fn resolve_rejects_ip_literal_metadata_host() {
        use reqwest::dns::Resolve as _;
        let r = resolver("");
        let name = reqwest::dns::Name::from_str("169.254.169.254").unwrap();
        let out = r.resolve(name).await;
        assert!(out.is_err(), "metadata IP literal must be refused");
    }

    #[tokio::test]
    async fn resolve_accepts_loopback_and_global_literals() {
        use reqwest::dns::Resolve as _;
        let r = resolver("");
        for host in ["127.0.0.1", "93.184.216.34"] {
            let name = reqwest::dns::Name::from_str(host).unwrap();
            let mut addrs = r.resolve(name).await.expect("literal allowed");
            let first: SocketAddr = addrs.next().expect("one addr");
            assert_eq!(first.ip().to_string(), host);
        }
    }

    // Regression (/ship B1): a mixed DNS answer must never hand a
    // disallowed address to reqwest, even when a global one is present.
    #[test]
    fn filter_allowed_drops_private_and_metadata_from_mixed_answer() {
        let r = resolver("");
        let mixed: Vec<SocketAddr> = ["93.184.216.34", "169.254.169.254", "10.0.0.5", "::1"]
            .iter()
            .map(|s| SocketAddr::new(s.parse::<IpAddr>().unwrap(), 0))
            .collect();
        let kept = r.filter_allowed(mixed);
        let kept_ips: Vec<String> = kept.iter().map(|a| a.ip().to_string()).collect();
        assert_eq!(kept_ips, vec!["93.184.216.34", "::1"]);
    }

    #[test]
    fn filter_allowed_empty_when_every_candidate_disallowed() {
        let r = resolver("");
        let mixed: Vec<SocketAddr> = ["169.254.169.254", "192.168.1.1"]
            .iter()
            .map(|s| SocketAddr::new(s.parse::<IpAddr>().unwrap(), 0))
            .collect();
        assert!(r.filter_allowed(mixed).is_empty());
    }

    #[test]
    fn filter_allowed_keeps_allowlisted_private_candidate() {
        let r = resolver("10.0.0.0/8");
        let mixed: Vec<SocketAddr> = ["10.0.0.5", "169.254.169.254"]
            .iter()
            .map(|s| SocketAddr::new(s.parse::<IpAddr>().unwrap(), 0))
            .collect();
        let kept = r.filter_allowed(mixed);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].ip().to_string(), "10.0.0.5");
    }
}
