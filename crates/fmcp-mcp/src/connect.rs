//! Upstream MCP connectors (plan 02 task 3).
//!
//! The only crate surface that speaks the upstream wire protocol.
//! `UpstreamConnection` wraps the `RunningService<RoleClient, RelayClient>`
//! and exposes JSON-own types — `rmcp` types never leak.
//!
//! Transports live in [`sse`], [`stdio`], [`streamable`]. Every failure
//! maps to the `UpstreamError` taxonomy; raw detail is for logs only.

pub mod sse;
pub mod stdio;
pub mod streamable;

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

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

/// Map a client-initialize failure from any transport onto
/// `UpstreamError`. `status_hint` is used when the transport's inner
/// reqwest error carries an HTTP status (401 → auth-required).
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
            let msg = format!("{error}");
            if msg.contains("401") || msg.contains("Unauthorized") {
                UpstreamError::AuthRequired(msg)
            } else {
                UpstreamError::Unavailable(msg)
            }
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
#[derive(Debug, Default, Clone)]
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

/// Handler injected into every connector session: relays the
/// server-initiated surface (sampling, elicitation, roots) to whatever
/// delegate the session installed. Without a delegate, requests are
/// declined with method-not-found (plan 02 default posture).
#[derive(Clone, Default)]
pub struct RelayClient {
    inner: Arc<RelayInner>,
}

#[derive(Default)]
struct RelayInner {
    relay: std::sync::Mutex<Option<RelayDelegate>>,
    /// Invoked when the upstream sends `notifications/tools/list_changed`
    /// (layer-1 supervisor refreshes its tool cache).
    tool_changed: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl RelayClient {
    pub fn new() -> Self {
        Self::default()
    }

    /// Install the delegate invoked for server-initiated requests.
    pub fn set_delegate(&self, delegate: RelayDelegate) {
        *self.inner.relay.lock().expect("relay lock poisoned") = Some(delegate);
    }

    /// Install the callback fired on upstream `tools/list_changed`.
    pub fn set_tool_changed(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *self
            .inner
            .tool_changed
            .lock()
            .expect("tool hook lock poisoned") = Some(f);
    }

    async fn forward(&self, req: RelayRequest) -> Result<serde_json::Value, McpError> {
        let handler = {
            let guard = self.inner.relay.lock().expect("relay lock poisoned");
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

    async fn on_logging_message(
        &self,
        params: LoggingMessageNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        tracing::debug!(
            severity = ?params.level,
            logger = ?params.logger,
            "upstream logging message"
        );
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        tracing::debug!("upstream tool list changed");
        let hook = self
            .inner
            .tool_changed
            .lock()
            .expect("tool hook lock")
            .clone();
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
}

impl RelayHandle {
    fn new(upstream: Peer<RoleClient>, ct: CancellationToken) -> Self {
        Self {
            upstream,
            inbound: Arc::new(std::sync::Mutex::new(None)),
            ct,
        }
    }

    /// Install the inbound client peer for this session (plan 03).
    pub fn set_inbound_peer(&self, peer: Peer<rmcp::RoleServer>) {
        *self.inbound.lock().expect("inbound lock poisoned") = Some(peer);
    }

    fn inbound(&self) -> Result<Peer<rmcp::RoleServer>, McpError> {
        self.inbound
            .lock()
            .expect("inbound lock poisoned")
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
    fn new(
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

    pub fn relay(&self) -> RelayHandle {
        RelayHandle::new(self.service.peer().clone(), self.ct.clone())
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
        let _ = self.service.cancel().await;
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

pub(crate) fn call_outcome_from_rmcp(result: rmcp::model::CallToolResult) -> CallToolOutcome {
    let content = result
        .content
        .into_iter()
        .map(|c| serde_json::to_value(&c).unwrap_or(serde_json::Value::Null))
        .collect();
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
    reqwest::Client::builder()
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
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{}={key}", cfg.name)
}

/// Connector entry point (plan 02 task 3): dispatch by transport.
pub struct Connector;

impl Connector {
    pub async fn connect(
        rec: &McpServerRecord,
        secrets: &AuthSecrets,
        ct: CancellationToken,
    ) -> Result<UpstreamConnection, UpstreamError> {
        Self::connect_with(rec, secrets, ct, RelayClient::new(), None).await
    }

    /// Connect with a caller-provided relay (so the supervisor's
    /// `tools/list_changed` hook is the live one) and an optional shared
    /// `reqwest` client (connection pooling across layer-2 sessions).
    pub async fn connect_with(
        rec: &McpServerRecord,
        secrets: &AuthSecrets,
        ct: CancellationToken,
        relay: RelayClient,
        shared_client: Option<reqwest::Client>,
    ) -> Result<UpstreamConnection, UpstreamError> {
        match rec.transport {
            crate::types::Transport::StreamableHttp => {
                streamable::connect_wrapped(rec, secrets, ct, relay, shared_client).await
            }
            crate::types::Transport::Sse => {
                sse::connect_wrapped(rec, secrets, ct, relay, shared_client).await
            }
            crate::types::Transport::Stdio => stdio::connect_wrapped(rec, ct, relay).await,
        }
    }
}
