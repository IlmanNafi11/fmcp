//! Per-session inbound handler: assembles the visible tool view from the
//! layer-1 cache + resolved scope, routes calls to lazy layer-2 sessions.
//!
//! Errors leaving toward the client never carry upstream detail: unlisted
//! tools are `-32601`; layer-2 failures go through `client_rpc_error`
//! (`inbound::errormap`, plan 03 T18) — the single client-path
//! constructor, guarded by a source-scan test.

use std::collections::HashMap;
use std::sync::Arc;

use fmcp_core::grants::{
    ExposedTool, ToolDef as CoreToolDef, ToolSource, UpstreamTools, visible_tools,
};
use rmcp::model::{
    CallToolRequestParam, CallToolResult, Content, ErrorData, Implementation, JsonObject,
    ListToolsResult, PaginatedRequestParam, ServerInfo, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{Peer, RoleServer, ServerHandler};
use tokio::sync::Mutex;

use super::errormap::client_rpc_error;
use super::relay::client_relay_delegate;
use super::{InboundDeps, ResolvedScope};
use crate::connect::{RelayClient, RelaySink, UpstreamConnection};
use crate::error::UpstreamError;
use crate::manager::ServerRepo;

/// Shared per-session state: lazy layer-2 upstream sessions, the inbound
/// client peer, and request routing for cancelled/progress forwarding.
#[derive(Clone)]
pub struct SessionRelay {
    inner: Arc<SessionRelayInner>,
}

struct SessionRelayInner {
    /// Stable per-session id (UUID); keys the manager's layer-2 session
    /// table and is deregistered on `close()`.
    id: String,
    /// server_id → live layer-2 session (shared; closed on drop).
    peers: Mutex<HashMap<String, Arc<UpstreamConnection>>>,
    /// inbound request id (string form) → owning upstream server id.
    request_server: Mutex<HashMap<String, String>>,
    /// inbound client peer, installed at `initialize` (T19 relay).
    client_peer: Mutex<Option<Peer<RoleServer>>>,
    /// Resolved scope for this session (set at `initialize`).
    scope: Mutex<Option<super::ResolvedScope>>,
    /// `sessions_active` counter shared with the SSE transport.
    sessions_active: Option<Arc<std::sync::atomic::AtomicUsize>>,
    /// Ensures the active mark is taken once per relay.
    marked: std::sync::atomic::AtomicBool,
    /// Client progress tokens (serialized) registered per inbound request.
    /// Forwarded progress from upstreams must carry one of these tokens:
    /// never remapped, dropped when unknown (T19).
    progress_tokens: Mutex<HashMap<String, serde_json::Value>>,
    /// Cached assembled visible view, keyed by a fingerprint of
    /// (scope grants/rules, per-server status + snapshot fetched_at).
    /// Reused while the fingerprint matches; recomputed otherwise.
    view_cache: Mutex<Option<(String, Vec<ExposedTool>)>>,
}

/// Map one JSON-own outcome content block back to an rmcp `Content`.
/// Unknown/malformed shapes degrade to a text block carrying the JSON.
pub(crate) fn content_from_json(v: &serde_json::Value) -> Content {
    use rmcp::model::{RawContent, ResourceContents};
    let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let text_of = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
    match ty {
        "text" => Content::text(text_of("text")),
        "image" => Content::image(text_of("data"), text_of("mimeType")),
        "audio" => {
            let raw = rmcp::model::RawAudioContent {
                data: text_of("data"),
                mime_type: text_of("mimeType"),
            };
            Content {
                raw: RawContent::Audio(raw),
                annotations: annotations_of(v),
            }
        }
        "resource" => {
            let resource = v
                .get("resource")
                .and_then(|r| serde_json::from_value::<ResourceContents>(r.clone()).ok());
            match resource {
                Some(resource) => Content {
                    raw: RawContent::Resource(rmcp::model::RawEmbeddedResource {
                        meta: None,
                        resource,
                    }),
                    annotations: annotations_of(v),
                },
                None => Content::text(v.to_string()),
            }
        }
        "resource_link" => match serde_json::from_value::<rmcp::model::RawResource>(v.clone()) {
            Ok(link) => Content {
                raw: RawContent::ResourceLink(link),
                annotations: annotations_of(v),
            },
            Err(_) => Content::text(v.to_string()),
        },
        _ => Content::text(v.to_string()),
    }
}

fn annotations_of(v: &serde_json::Value) -> Option<rmcp::model::Annotations> {
    v.get("annotations")
        .and_then(|a| serde_json::from_value(a.clone()).ok())
}

impl SessionRelay {
    fn new(sessions_active: Option<Arc<std::sync::atomic::AtomicUsize>>) -> Self {
        Self {
            inner: Arc::new(SessionRelayInner {
                id: uuid::Uuid::new_v4().to_string(),
                peers: Mutex::new(HashMap::new()),
                request_server: Mutex::new(HashMap::new()),
                client_peer: Mutex::new(None),
                scope: Mutex::new(None),
                sessions_active,
                marked: std::sync::atomic::AtomicBool::new(false),
                progress_tokens: Mutex::new(HashMap::new()),
                view_cache: Mutex::new(None),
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

    async fn note_progress_token(&self, request_id: &str, token: serde_json::Value) {
        self.inner
            .progress_tokens
            .lock()
            .await
            .insert(request_id.to_owned(), token);
    }

    async fn forget_progress_token(&self, request_id: &str) {
        self.inner.progress_tokens.lock().await.remove(request_id);
    }

    /// Live layer-2 session for `server_id`, if one is open.
    async fn session_for(&self, server_id: &str) -> Option<Arc<UpstreamConnection>> {
        self.inner.peers.lock().await.get(server_id).cloned()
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
    ///
    /// Servers that are `Disabled`/`NeedsReauth` or `!enabled` are
    /// excluded entirely; `Disconnected`/`Reconnecting`/`Failed` keep
    /// serving their cached snapshot stale (SPEC failure semantics).
    /// A DB error propagates (mapped via `client_rpc_error` by callers)
    /// instead of silently degrading to an empty/-32601 view; an unknown
    /// server (`Ok(None)`) contributes nothing.
    async fn visible(&self) -> Result<Vec<ExposedTool>, UpstreamError> {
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
        let mut fingerprint = format!("{grants:?}|{rules:?}|slug={is_slug}");
        for id in &ids {
            let rec = match self.deps.upstreams.record_result(id).await {
                Ok(Some(rec)) => rec,
                Ok(None) => continue,
                Err(e) => return Err(UpstreamError::Unavailable(e.to_string())),
            };
            let status = self.deps.upstreams.status(id);
            fingerprint.push_str(&format!("|{id}:{status:?}"));
            if !rec.enabled
                || matches!(
                    status,
                    Some(crate::types::ServerStatus::Disabled)
                        | Some(crate::types::ServerStatus::NeedsReauth)
                )
            {
                continue;
            }
            let snap = self.deps.upstreams.tools(id);
            fingerprint.push_str(&match &snap {
                Some(s) => format!(":{}", s.fetched_at),
                None => ":none".to_string(),
            });
            let tools = match snap {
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

        {
            let cache = self.relay.inner.view_cache.lock().await;
            if let Some((stamp, view)) = cache.as_ref()
                && stamp == &fingerprint
            {
                return Ok(view.clone());
            }
        }
        let all = visible_tools(&grants, &rules, &upstreams);
        let filtered = if is_slug {
            all.into_iter()
                .filter(|t| matches!(t.source, ToolSource::Vmcp(_, _, _)))
                .collect()
        } else {
            all
        };
        *self.relay.inner.view_cache.lock().await = Some((fingerprint, filtered.clone()));
        Ok(filtered)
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
        if let Some(peer) = self.relay.client_peer().await {
            relay_client.set_delegate(client_relay_delegate(peer.clone()));
            relay_client.set_inbound_sink(RelaySink::new(peer));
        }
        let conn = self
            .deps
            .upstreams
            .session(&self.session_id(), server_id, relay_client)
            .await?;
        let conn = Arc::new(conn);
        let winner: Arc<UpstreamConnection>;
        let loser: Option<Arc<UpstreamConnection>>;
        {
            let mut peers = self.relay.inner.peers.lock().await;
            match peers.entry(server_id.to_owned()) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(conn.clone());
                    winner = conn.clone();
                    loser = None;
                }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    let existing = e.get().clone();
                    if !existing.is_transport_closed() {
                        // Live existing session wins; our fresh conn loses
                        // and is closed AFTER the peers lock is dropped.
                        winner = existing;
                        loser = Some(conn.clone());
                    } else {
                        e.insert(conn.clone());
                        winner = conn.clone();
                        loser = Some(existing);
                    }
                }
            }
        }
        if let Some(loser) = loser {
            loser.kill_child().await;
        }
        Ok(winner)
    }

    fn session_id(&self) -> String {
        self.relay.inner.id.clone()
    }

    /// Close every layer-2 session (called when the transport ends) and
    /// deregister this session from the manager's session table.
    pub async fn close(&self) {
        self.relay.close_all().await;
        self.deps
            .upstreams
            .deregister_session(&self.session_id())
            .await;
    }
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
            .map_err(|e| client_rpc_error(&e))?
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
        let visible_tools_list = self.visible().await.map_err(|e| client_rpc_error(&e))?;
        let Some(tool) = visible_tools_list
            .iter()
            .find(|t| t.exposed_name == exposed)
        else {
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
        // Preserve the client's progress token verbatim (T19): register it
        // for filtering and pass it upstream unchanged.
        let client_token = context.meta.get_progress_token();
        let client_token_value = client_token
            .as_ref()
            .and_then(|t| serde_json::to_value(t).ok());
        if let Some(value) = &client_token_value {
            self.relay
                .note_progress_token(&request_id, value.clone())
                .await;
        }

        let result = async {
            let conn = self.layer2(&server_id).await?;
            if let Some(value) = &client_token_value
                && let Some(sink) = conn.relay().relay_client().inbound_sink()
            {
                sink.register_progress_token(value.clone());
            }
            match &client_token {
                Some(token) => {
                    conn.call_tool_with_progress(&raw, request.arguments, token.clone())
                        .await
                }
                None => conn.call_tool(&raw, request.arguments).await,
            }
        }
        .await;

        self.relay.forget_request(&request_id).await;
        self.relay.forget_progress_token(&request_id).await;
        if let Some(value) = &client_token_value
            && let Some(conn) = self.relay.session_for(&server_id).await
            && let Some(sink) = conn.relay().relay_client().inbound_sink()
        {
            sink.forget_progress_token(value);
        }
        let outcome = result.map_err(|e| client_rpc_error(&e))?;
        let content: Vec<Content> = outcome.content.iter().map(content_from_json).collect();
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
            // Clone the connection out, drop the peers guard, THEN await
            // the upstream notification (never await under the lock).
            let conn = self.relay.session_for(&server_id).await;
            if let Some(conn) = conn {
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
        notification: rmcp::model::ProgressNotificationParam,
        _context: rmcp::service::NotificationContext<RoleServer>,
    ) {
        // Client-originated progress reaches us here. Upstream→client
        // progress is forwarded by the connector sink (`RelaySink`),
        // which only forwards tokens registered in `call_tool`; tokens
        // arriving here are logged and dropped.
        tracing::debug!(
            token = ?notification.progress_token,
            progress = notification.progress,
            "client progress notification"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::RawContent;

    #[test]
    fn image_content_roundtrips_connect_to_handler() {
        // connect-side shape
        let outcome = crate::connect::call_outcome_from_rmcp(rmcp::model::CallToolResult {
            content: vec![Content::image("aGVsbG8=", "image/png")],
            structured_content: None,
            is_error: Some(false),
            meta: None,
        });
        assert_eq!(outcome.content.len(), 1);
        // handler-side mapping back
        let back = content_from_json(&outcome.content[0]);
        match &back.raw {
            RawContent::Image(img) => {
                assert_eq!(img.data, "aGVsbG8=");
                assert_eq!(img.mime_type, "image/png");
            }
            other => panic!("expected image content, got {other:?}"),
        }
        let wire = serde_json::to_value(&back).unwrap();
        assert_eq!(wire["type"], "image");
        assert_eq!(wire["data"], "aGVsbG8=");
        assert_eq!(wire["mimeType"], "image/png");
    }

    #[test]
    fn text_and_unknown_content_fallbacks() {
        let back = content_from_json(&serde_json::json!({"type": "text", "text": "hi"}));
        assert_eq!(serde_json::to_value(&back).unwrap()["text"], "hi");
        let unknown = content_from_json(&serde_json::json!({"type": "mystery", "x": 1}));
        match &unknown.raw {
            RawContent::Text(t) => assert!(t.text.contains("mystery"), "{}", t.text),
            other => panic!("expected text fallback, got {other:?}"),
        }
    }

    #[test]
    fn resource_and_audio_content_roundtrip() {
        let audio = content_from_json(
            &serde_json::json!({"type": "audio", "data": "AA==", "mimeType": "audio/wav"}),
        );
        assert!(matches!(audio.raw, RawContent::Audio(_)), "{audio:?}");
        let res = content_from_json(&serde_json::json!({
            "type": "resource",
            "resource": {"uri": "file:///a.txt", "text": "hello", "mimeType": "text/plain"}
        }));
        match &res.raw {
            RawContent::Resource(r) => match &r.resource {
                rmcp::model::ResourceContents::TextResourceContents { uri, text, .. } => {
                    assert_eq!(uri, "file:///a.txt");
                    assert_eq!(text, "hello");
                }
                other => panic!("expected text resource, got {other:?}"),
            },
            other => panic!("expected resource content, got {other:?}"),
        }
    }
}
