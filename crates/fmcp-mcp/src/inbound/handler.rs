//! Per-session inbound handler: assembles the visible tool view from the
//! layer-1 cache + resolved scope, routes calls to lazy layer-2 sessions.
//!
//! Errors leaving toward the client never carry upstream detail: unlisted
//! tools are `-32601`; layer-2 failures are logged with detail and mapped
//! to a fixed `-32603` message per category (full abstraction lands in
//! T18 alongside its source-scan guard).

use std::collections::HashMap;
use std::sync::Arc;

use fmcp_core::grants::{
    ExposedTool, ToolDef as CoreToolDef, ToolSource, UpstreamTools, visible_tools,
};
use rmcp::model::{
    CallToolRequestParam, CallToolResult, Content, ErrorCode, ErrorData, Implementation,
    JsonObject, ListToolsResult, PaginatedRequestParam, ServerInfo, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{Peer, RoleServer, ServerHandler};
use tokio::sync::Mutex;

use super::{InboundDeps, ResolvedScope};
use crate::connect::{RelayClient, UpstreamConnection};
use crate::error::UpstreamError;
use crate::manager::ServerRepo;

/// Shared per-session state: lazy layer-2 upstream sessions, the inbound
/// client peer, and request routing for cancelled/progress forwarding.
#[derive(Clone)]
pub struct SessionRelay {
    inner: Arc<SessionRelayInner>,
}

struct SessionRelayInner {
    /// server_id → live layer-2 session (shared; closed on drop).
    peers: Mutex<HashMap<String, Arc<UpstreamConnection>>>,
    /// inbound request id (string form) → owning upstream server id.
    request_server: Mutex<HashMap<String, String>>,
    /// Inbound client peer, installed at `initialize` (T19 relay).
    client_peer: Mutex<Option<Peer<RoleServer>>>,
    /// Resolved scope for this session (set at `initialize`).
    scope: Mutex<Option<super::ResolvedScope>>,
    /// `sessions_active` counter shared with the SSE transport.
    sessions_active: Option<Arc<std::sync::atomic::AtomicUsize>>,
    /// Ensures the active mark is taken once per relay.
    marked: std::sync::atomic::AtomicBool,
}

impl SessionRelay {
    fn new(sessions_active: Option<Arc<std::sync::atomic::AtomicUsize>>) -> Self {
        Self {
            inner: Arc::new(SessionRelayInner {
                peers: Mutex::new(HashMap::new()),
                request_server: Mutex::new(HashMap::new()),
                client_peer: Mutex::new(None),
                scope: Mutex::new(None),
                sessions_active,
                marked: std::sync::atomic::AtomicBool::new(false),
            }),
        }
    }

    async fn set_client_peer(&self, peer: Peer<RoleServer>) {
        *self.inner.client_peer.lock().await = Some(peer);
    }

    async fn client_peer(&self) -> Option<Peer<RoleServer>> {
        self.inner.client_peer.lock().await.clone()
    }

    pub(crate) async fn set_scope(&self, scope: super::ResolvedScope) {
        *self.inner.scope.lock().await = Some(scope);
    }

    async fn scope(&self) -> Option<super::ResolvedScope> {
        self.inner.scope.lock().await.clone()
    }

    /// Idempotently mark this session active (counter +1).
    pub(crate) fn mark_active(&self) {
        if self
            .inner
            .marked
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        if let Some(c) = &self.inner.sessions_active {
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Idempotently unmark (counter −1). Called on drop-equivalent paths.
    fn mark_inactive(&self) {
        if !self
            .inner
            .marked
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        if let Some(c) = &self.inner.sessions_active {
            c.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    async fn note_request(&self, request_id: &str, server_id: &str) {
        self.inner
            .request_server
            .lock()
            .await
            .insert(request_id.to_owned(), server_id.to_owned());
    }

    async fn forget_request(&self, request_id: &str) {
        self.inner.request_server.lock().await.remove(request_id);
    }

    async fn server_for_request(&self, request_id: &str) -> Option<String> {
        self.inner
            .request_server
            .lock()
            .await
            .get(request_id)
            .cloned()
    }

    /// Close and forget every layer-2 session (session end).
    async fn close_all(&self) {
        let peers: Vec<Arc<UpstreamConnection>> = {
            let mut guard = self.inner.peers.lock().await;
            guard.drain().map(|(_, c)| c).collect()
        };
        for conn in peers {
            // Each Arc may have other holders (in-flight calls); cancel
            // drops the transport for everyone.
            conn.kill_child().await;
        }
        self.mark_inactive();
    }
}

impl Drop for SessionRelayInner {
    fn drop(&mut self) {
        if self.marked.load(std::sync::atomic::Ordering::SeqCst)
            && let Some(c) = &self.sessions_active
        {
            c.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// `rmcp::ServerHandler` adapter over [`InboundDeps`].
// Clone is manual below (derived would require `R: Clone`).
pub struct InboundHandler<R>
where
    R: ServerRepo,
{
    deps: InboundDeps<R>,
    relay: SessionRelay,
}

impl<R> Clone for InboundHandler<R>
where
    R: ServerRepo,
{
    fn clone(&self) -> Self {
        Self {
            deps: self.deps.clone(),
            relay: self.relay.clone(),
        }
    }
}

impl<R> InboundHandler<R>
where
    R: ServerRepo,
{
    pub fn new(deps: InboundDeps<R>) -> Self {
        let relay = SessionRelay::new(deps.sessions_active.clone());
        Self { deps, relay }
    }

    pub fn relay(&self) -> SessionRelay {
        self.relay.clone()
    }

    /// Assemble the currently visible tools. Reads only the layer-1
    /// cache; servers without a snapshot contribute nothing.
    async fn visible(&self) -> Vec<ExposedTool> {
        // Session scope (resolved at initialize) wins; static deps scope
        // is the fallback for direct-construction tests.
        let session_scope = self.relay.scope().await;
        let (grants, rules, is_slug) = match (&session_scope, &self.deps.scope) {
            (Some(s), _) => (s.grants().to_vec(), s.rules().to_vec(), s.is_slug()),
            (None, s) => (s.grants().to_vec(), s.rules().to_vec(), s.is_slug()),
        };
        let mut ids: Vec<String> = Vec::new();
        for rule in &rules {
            if !ids.contains(&rule.server_id) {
                ids.push(rule.server_id.clone());
            }
        }
        for g in &grants {
            if let fmcp_core::grants::GrantTarget::Server(id) = &g.target
                && !ids.contains(id)
            {
                ids.push(id.clone());
            }
        }
        let mut upstreams: Vec<UpstreamTools> = Vec::new();
        for id in &ids {
            let Some(rec) = self.deps.upstreams.record(id).await else {
                continue;
            };
            let tools = match self.deps.upstreams.tools(id) {
                Some(snap) => snap
                    .tools
                    .into_iter()
                    .map(|t| CoreToolDef {
                        name: t.name,
                        title: t.title,
                        description: t.description,
                        input_schema: t.input_schema,
                    })
                    .collect(),
                None => Vec::new(),
            };
            upstreams.push(UpstreamTools {
                server_id: rec.id,
                slug: rec.slug,
                tools,
            });
        }

        let all = visible_tools(&grants, &rules, &upstreams);
        if is_slug {
            all.into_iter()
                .filter(|t| matches!(t.source, ToolSource::Vmcp(_, _, _)))
                .collect()
        } else {
            all
        }
    }

    /// Live layer-2 session for `server_id`, opened lazily and reused
    /// for the rest of this inbound session.
    async fn layer2(&self, server_id: &str) -> Result<Arc<UpstreamConnection>, UpstreamError> {
        {
            let peers = self.relay.inner.peers.lock().await;
            if let Some(conn) = peers.get(server_id)
                && !conn.is_transport_closed()
            {
                return Ok(conn.clone());
            }
        }
        let relay_client = RelayClient::new();
        // T19 installs the client-peer delegate here; T17 declines
        // server-initiated requests cleanly via RelayClient default.
        let conn = self
            .deps
            .upstreams
            .session(&self.session_id(), server_id, relay_client)
            .await?;
        if let Some(peer) = self.relay.client_peer().await {
            conn.relay().set_inbound_peer(peer);
        }
        let conn = Arc::new(conn);
        let mut peers = self.relay.inner.peers.lock().await;
        match peers.entry(server_id.to_owned()) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(conn.clone());
                Ok(conn)
            }
            std::collections::hash_map::Entry::Occupied(mut e) => {
                let existing = e.get().clone();
                if !existing.is_transport_closed() {
                    Ok(existing)
                } else {
                    e.insert(conn.clone());
                    Ok(conn)
                }
            }
        }
    }

    fn session_id(&self) -> String {
        format!("inbound-{:p}", Arc::as_ptr(&self.relay.inner))
    }

    /// Close every layer-2 session (called when the transport ends).
    pub async fn close(&self) {
        self.relay.close_all().await;
    }
}

/// Map a layer-2 failure to the client wire error (T18 owns the full
/// abstraction + scan guard; messages here already fixed per category).
fn client_error(e: &UpstreamError) -> ErrorData {
    let message = match e {
        UpstreamError::Unavailable(_) => "upstream unavailable",
        UpstreamError::AuthRequired(_) => "upstream authorization required",
        UpstreamError::Protocol(_) => "upstream protocol error",
        UpstreamError::Config(_) => "upstream configuration error",
    };
    tracing::warn!(
        code = e.client_code(),
        detail = e.detail(),
        "inbound tool call failed"
    );
    ErrorData::new(ErrorCode::INTERNAL_ERROR, message, None)
}

impl<R> ServerHandler for InboundHandler<R>
where
    R: ServerRepo,
{
    async fn initialize(
        &self,
        request: rmcp::model::InitializeRequestParam,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::InitializeResult, ErrorData> {
        // Scope was resolved by the mounting middleware (fmcp-server)
        // and carried in the HTTP request parts the transport injected.
        // Without it, the static deps scope applies (tests).
        if let Some(scope) = context
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| p.extensions.get::<ResolvedScope>().cloned())
        {
            self.relay.set_scope(scope).await;
        }
        self.relay.set_client_peer(context.peer.clone()).await;
        self.relay.mark_active();
        if context.peer.peer_info().is_none() {
            context.peer.set_peer_info(request);
        }
        Ok(self.get_info())
    }

    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            protocol_version: rmcp::model::ProtocolVersion::LATEST,
            capabilities: rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
            server_info: Implementation {
                name: "fmcp".into(),
                title: None,
                version: env!("CARGO_PKG_VERSION").into(),
                icons: None,
                website_url: None,
            },
            instructions: None,
        }
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParam>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools: Vec<Tool> = self
            .visible()
            .await
            .into_iter()
            .map(|t| {
                let schema: JsonObject = match &t.tool_def.input_schema {
                    serde_json::Value::Object(o) => o.clone(),
                    _ => serde_json::Map::new(),
                };
                Tool {
                    name: t.exposed_name.into(),
                    title: t.tool_def.title.clone(),
                    description: t.tool_def.description.clone().map(Into::into),
                    input_schema: Arc::new(schema),
                    output_schema: None,
                    annotations: None,
                    icons: None,
                    meta: None,
                }
            })
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParam,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let exposed = request.name.as_ref();
        let visible = self.visible().await;
        let Some(tool) = visible.iter().find(|t| t.exposed_name == exposed) else {
            return Err(ErrorData::method_not_found::<
                rmcp::model::CallToolRequestMethod,
            >());
        };
        let (server_id, raw) = match &tool.source {
            ToolSource::Server(id, raw) => (id.clone(), raw.clone()),
            ToolSource::Vmcp(_, id, raw) => (id.clone(), raw.clone()),
        };
        let request_id = context.id.to_string();
        self.relay.note_request(&request_id, &server_id).await;

        let result = async {
            let conn = self.layer2(&server_id).await?;
            conn.call_tool(&raw, request.arguments).await
        }
        .await;

        self.relay.forget_request(&request_id).await;
        let outcome = result.map_err(|e| client_error(&e))?;
        let content: Vec<Content> = outcome
            .content
            .into_iter()
            .map(|v| {
                if let Some(s) = v.get("text").and_then(|t| t.as_str()) {
                    Content::text(s.to_owned())
                } else {
                    Content::text(v.to_string())
                }
            })
            .collect();
        Ok(CallToolResult {
            content,
            structured_content: outcome.structured,
            is_error: Some(outcome.is_error),
            meta: None,
        })
    }

    async fn on_cancelled(
        &self,
        notification: rmcp::model::CancelledNotificationParam,
        _context: rmcp::service::NotificationContext<RoleServer>,
    ) {
        let rid = notification.request_id.to_string();
        if let Some(server_id) = self.relay.server_for_request(&rid).await {
            let peers = self.relay.inner.peers.lock().await;
            if let Some(conn) = peers.get(&server_id) {
                let _ = conn
                    .relay()
                    .notify_cancelled(
                        notification.request_id.into_json_value(),
                        notification.reason.clone(),
                    )
                    .await;
            }
        }
        self.relay.forget_request(&rid).await;
    }

    async fn on_progress(
        &self,
        _notification: rmcp::model::ProgressNotificationParam,
        _context: rmcp::service::NotificationContext<RoleServer>,
    ) {
        // Client→server progress is informational here; upstream
        // progress forwarding is T19.
    }
}
