//! Per-session inbound handler: assembles the visible tool view from the
//! layer-1 cache + resolved scope, routes calls to lazy layer-2 sessions.
//!
//! Errors leaving toward the client never carry upstream detail: unlisted
//! tools are `-32601`; layer-2 failures go through `client_rpc_error`
//! (`inbound::errormap`, plan 03 T18) — the single client-path
//! constructor, guarded by a source-scan test.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use fmcp_core::events::{EventLevel, EventOutcome, GatewayContext, NewEvent};
use fmcp_core::grants::{
    ExposedTool, ResolvedGrant, ResolvedVmcpRule, ToolDef as CoreToolDef, ToolSource,
    UpstreamTools, visible_tools,
};
use rmcp::model::{
    CallToolRequestParam, CallToolResult, Content, ErrorData, Implementation, JsonObject,
    ListToolsResult, PaginatedRequestParam, ServerInfo, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{Peer, RoleServer, ServerHandler};
use tokio::sync::Mutex;

use super::errormap::{client_rpc_error, error_category};
use super::relay::client_relay_delegate;
use super::{InboundDeps, ResolvedScope, SlugScopeTarget};
use crate::connect::{RelayClient, RelaySink, UpstreamConnection};
use crate::error::UpstreamError;
use crate::manager::ServerRepo;

/// Per-request scope carried by the streamable-HTTP transport: rmcp
/// inserts the full HTTP `Parts` (extensions included) into each
/// request's extensions, and the mount middleware stamps a freshly
/// resolved `ResolvedScope` there on every request. Reading it here
/// (instead of only at `initialize`) lets a long-lived session track
/// handler-side grant changes. SSE transports never stamp `Parts`, so
/// they keep the initialize-time session scope.
fn request_scope(extensions: &rmcp::model::Extensions) -> Option<ResolvedScope> {
    extensions
        .get::<axum::http::request::Parts>()
        .and_then(|p| p.extensions.get::<ResolvedScope>().cloned())
}

/// Per-request gateway context stamped by the mount middleware. Streamable
/// HTTP nests the HTTP `Parts` in the request extensions; bare/SSE
/// transports either carry the value directly or fall back to the session
/// context stored on the relay.
fn request_gateway_context(extensions: &rmcp::model::Extensions) -> Option<GatewayContext> {
    extensions
        .get::<axum::http::request::Parts>()
        .and_then(|p| p.extensions.get::<GatewayContext>().cloned())
        .or_else(|| extensions.get::<GatewayContext>().cloned())
}

/// One gateway telemetry row outcome (contracts §25): source override,
/// severity, outcome and stable message.
struct GatewayReport {
    server_id: Option<String>,
    vmcp_id: Option<String>,
    account_id: Option<String>,
    account_label: Option<String>,
    level: EventLevel,
    outcome: EventOutcome,
    message: String,
}

/// Shared per-session state: lazy layer-2 upstream sessions, the inbound
/// client peer, and request routing for cancelled/progress forwarding.
#[derive(Clone)]
pub struct SessionRelay {
    inner: Arc<SessionRelayInner>,
}

/// Inbound-session-end hook: drops the relay's rows from the manager's
/// layer-2 session table (`UpstreamManager::deregister_session_sync`).
type DeregisterHook = Arc<dyn Fn(&str) + Send + Sync>;

struct SessionRelayInner {
    /// Stable per-session id (UUID); keys the manager's layer-2 session
    /// table and is deregistered on `close()`.
    id: String,
    /// account_id → live layer-2 session (shared; closed on drop).
    peers: Mutex<HashMap<String, Arc<UpstreamConnection>>>,
    /// Inbound request id (string form) → owning account id (keys `peers`).
    request_server: Mutex<HashMap<String, String>>,
    /// inbound client peer, installed at `initialize` (T19 relay).
    client_peer: Mutex<Option<Peer<RoleServer>>>,
    /// Resolved scope for this session (set at `initialize`).
    scope: Mutex<Option<super::ResolvedScope>>,
    /// Gateway context for this session (set by the transport from the
    /// mount middleware's extension; per-request extensions still win).
    gateway_context: Mutex<Option<GatewayContext>>,
    /// `sessions_active` counter shared with the SSE transport.
    #[cfg(feature = "test-fixtures")]
    sessions_active: Option<super::SessionsActive>,
    /// Drops this relay's rows from the manager's layer-2 session table
    /// when the last clone goes (session end, however it ends).
    deregister: Option<DeregisterHook>,
    /// Ensures the active mark is taken once per relay.
    #[cfg(feature = "test-fixtures")]
    marked: std::sync::atomic::AtomicBool,
    /// Cached assembled visible view, keyed by a fingerprint of EVERY
    /// input that shapes the view: scope grants/rules, per-server
    /// record (enabled + slug), manager status, and snapshot
    /// fetched_at. Any input flipping changes the fingerprint, so a
    /// disabled or renamed server never serves a stale view. The view
    /// is shared behind `Arc` so `call_tool` lookups never clone it.
    view_cache: Mutex<Option<(u64, Arc<Vec<ExposedTool>>)>>,
}

/// Keeps a client progress token registered on the exact `RelaySink` that
/// registered it for as long as the call is live, and forgets it through
/// that same handle on every exit — success, error, or a future dropped
/// mid-call (M3).
struct ProgressTokenGuard {
    sink: RelaySink,
    token: serde_json::Value,
}

impl Drop for ProgressTokenGuard {
    fn drop(&mut self) {
        self.sink.forget_progress_token(&self.token);
    }
}

/// Map one JSON-own outcome content block back to an rmcp `Content`.
/// Unknown/malformed shapes degrade to a text block carrying the JSON.
pub(crate) fn content_from_json(v: &serde_json::Value) -> Content {
    use rmcp::model::{RawContent, ResourceContents};
    let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let text_of = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
    match ty {
        "text" => {
            let raw = rmcp::model::RawTextContent {
                text: text_of("text"),
                meta: meta_of(v),
            };
            Content {
                raw: RawContent::Text(raw),
                annotations: annotations_of(v),
            }
        }
        "image" => {
            let raw = rmcp::model::RawImageContent {
                data: text_of("data"),
                mime_type: text_of("mimeType"),
                meta: meta_of(v),
            };
            Content {
                raw: RawContent::Image(raw),
                annotations: annotations_of(v),
            }
        }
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
                        meta: meta_of(v),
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

fn meta_of(v: &serde_json::Value) -> Option<rmcp::model::Meta> {
    v.get("_meta")
        .and_then(|m| serde_json::from_value(m.clone()).ok())
}

fn annotations_of(v: &serde_json::Value) -> Option<rmcp::model::Annotations> {
    v.get("annotations")
        .and_then(|a| serde_json::from_value(a.clone()).ok())
}

impl SessionRelay {
    fn new(
        #[cfg(feature = "test-fixtures")] sessions_active: Option<super::SessionsActive>,
        deregister: Option<DeregisterHook>,
    ) -> Self {
        Self {
            inner: Arc::new(SessionRelayInner {
                id: uuid::Uuid::new_v4().to_string(),
                peers: Mutex::new(HashMap::new()),
                request_server: Mutex::new(HashMap::new()),
                client_peer: Mutex::new(None),
                scope: Mutex::new(None),
                gateway_context: Mutex::new(None),
                #[cfg(feature = "test-fixtures")]
                sessions_active,
                deregister,
                #[cfg(feature = "test-fixtures")]
                marked: std::sync::atomic::AtomicBool::new(false),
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

    /// Store the authenticated gateway context for transports that do not
    /// stamp per-message HTTP extensions (legacy SSE).
    pub(crate) async fn set_gateway_context(&self, context: GatewayContext) {
        *self.inner.gateway_context.lock().await = Some(context);
    }

    async fn gateway_context(&self) -> Option<GatewayContext> {
        self.inner.gateway_context.lock().await.clone()
    }

    /// Idempotently mark this session active (counter +1).
    #[cfg(feature = "test-fixtures")]
    pub(crate) fn mark_active(&self) {
        if self
            .inner
            .marked
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        if let Some(c) = &self.inner.sessions_active {
            c.inc();
        }
    }

    /// Idempotently unmark (counter −1). Called on drop-equivalent paths.
    #[cfg(feature = "test-fixtures")]
    fn mark_inactive(&self) {
        if !self
            .inner
            .marked
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        if let Some(c) = &self.inner.sessions_active {
            c.dec();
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

    /// Live layer-2 session for `server_id`, if one is open.
    async fn session_for(&self, server_id: &str) -> Option<Arc<UpstreamConnection>> {
        self.inner.peers.lock().await.get(server_id).cloned()
    }

    /// The progress-notification sink installed on the live layer-2
    /// session for `account_id`, if any (test seam: M3 asserts a finished
    /// call leaves no token behind even when the session disappears
    /// mid-call). Production code reaches the sink through the
    /// connection it is calling.
    #[cfg(feature = "test-fixtures")]
    pub async fn debug_layer2_sink(&self, account_id: &str) -> Option<crate::connect::RelaySink> {
        self.session_for(account_id)
            .await
            .and_then(|conn| conn.relay().relay_client().inbound_sink())
    }

    /// Install a freshly opened layer-2 session under the peers lock and
    /// report (winner, loser-to-kill). A vacant slot or a closed existing
    /// session yields the fresh conn as winner and the stale entry (if
    /// any) as loser; a live existing session stays winner and the fresh
    /// conn is the loser. The loser is killed by the caller AFTER the
    /// lock is dropped (killing under the lock would stall contenders).
    async fn install_peer(
        &self,
        server_id: &str,
        conn: Arc<UpstreamConnection>,
    ) -> (Arc<UpstreamConnection>, Option<Arc<UpstreamConnection>>) {
        let mut peers = self.inner.peers.lock().await;
        match peers.entry(server_id.to_owned()) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(conn.clone());
                (conn, None)
            }
            std::collections::hash_map::Entry::Occupied(mut e) => {
                let existing = e.get().clone();
                if !existing.is_transport_closed() {
                    (existing, Some(conn))
                } else {
                    e.insert(conn.clone());
                    (conn, Some(existing))
                }
            }
        }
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
        #[cfg(feature = "test-fixtures")]
        self.mark_inactive();
    }
}

impl Drop for SessionRelayInner {
    fn drop(&mut self) {
        if let Some(deregister) = self.deregister.take() {
            deregister(&self.id);
        }
        #[cfg(feature = "test-fixtures")]
        {
            if self.marked.load(std::sync::atomic::Ordering::SeqCst)
                && let Some(c) = &self.sessions_active
            {
                c.dec();
            }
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
        // The relay's lifetime is the inbound session's lifetime on
        // every transport: the streamable service drops the handler when
        // rmcp closes the session (DELETE or transport error), and the
        // SSE path drops it after `close()`. Purging here is what keeps
        // the manager's session table bounded; `deregister_session` from
        // `close()` stays for the SSE path and is idempotent.
        let relay = SessionRelay::new(
            #[cfg(feature = "test-fixtures")]
            deps.sessions_active.clone(),
            Some({
                let upstreams = deps.upstreams.clone();
                Arc::new(move |id: &str| upstreams.deregister_session_sync(id))
            }),
        );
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
    #[cfg(test)]
    async fn visible(&self) -> Result<Arc<Vec<ExposedTool>>, UpstreamError> {
        self.visible_for(None).await
    }

    /// Visible tools under an explicit scope when one is supplied
    /// (per-request transport scope), falling back to the session
    /// scope resolved at `initialize`, then the static deps scope.
    async fn visible_for(
        &self,
        request_scope: Option<ResolvedScope>,
    ) -> Result<Arc<Vec<ExposedTool>>, UpstreamError> {
        // Session scope (resolved at initialize) is the fallback when
        // the transport stamps no per-request scope (SSE).
        let session_scope = if request_scope.is_none() {
            self.relay.scope().await
        } else {
            None
        };
        // By-reference scope: the hot path hashes and iterates without
        // cloning grants/rules per call (/ship perf).
        let scope: &ResolvedScope = match (&request_scope, &session_scope, &self.deps.scope) {
            (Some(s), _, _) => s,
            (None, Some(s), _) => s,
            (None, None, s) => s,
        };
        let grants: &[ResolvedGrant] = scope.grants();
        let rules: &[ResolvedVmcpRule] = scope.rules();
        let slug_target = scope.slug_target();
        let is_slug = slug_target.is_some();
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        // Structured fingerprint: hash every input that shapes the view.
        // `DefaultHasher` is not stable across Rust versions; the cache
        // is per-process and short-lived, so that is fine.
        let mut hasher = DefaultHasher::new();
        for g in grants {
            match &g.target {
                fmcp_core::grants::GrantTarget::Server(id) => {
                    0u8.hash(&mut hasher);
                    id.hash(&mut hasher);
                }
                fmcp_core::grants::GrantTarget::Vmcp(id) => {
                    1u8.hash(&mut hasher);
                    id.hash(&mut hasher);
                }
            }
            g.server_id.hash(&mut hasher);
            g.account_id.hash(&mut hasher);
            g.tool_pattern.hash(&mut hasher);
            (g.mode as u8).hash(&mut hasher);
        }
        for r in rules {
            r.vmcp_id.hash(&mut hasher);
            r.vmcp_slug.hash(&mut hasher);
            r.server_id.hash(&mut hasher);
            r.account_id.hash(&mut hasher);
            r.tool_pattern.hash(&mut hasher);
            (r.mode as u8).hash(&mut hasher);
        }
        is_slug.hash(&mut hasher);
        match slug_target {
            None => {}
            Some(SlugScopeTarget::Server(id)) => {
                2u8.hash(&mut hasher);
                id.hash(&mut hasher);
            }
            Some(SlugScopeTarget::Vmcp(id)) => {
                3u8.hash(&mut hasher);
                id.hash(&mut hasher);
            }
        }
        let mut ids: Vec<String> = Vec::new();
        for rule in rules {
            if !ids.contains(&rule.server_id) {
                ids.push(rule.server_id.clone());
            }
        }
        for g in grants {
            if let fmcp_core::grants::GrantTarget::Server(id) = &g.target
                && !ids.contains(id)
            {
                ids.push(id.clone());
            }
        }
        // Fast fingerprint from in-memory state only (no DB read, no
        // snapshot clone): view stamp covers enabled+slug+updated_at,
        // status folded by variant discriminant via the manager's
        // `status_stamp` (free-form error text and timestamps do not
        // shape the view; avoids the old per-call `format!("{status:?}")`
        // allocation and the full `ServerStatus` clone), snapshot folded
        // by the monotonic tools version. `fingerprint_now` is a closure
        // so the slow path can bracket its awaits with a before/after
        // pair: the built view is cached only when the fingerprint did
        // not change while it was being built — an entry always keys to
        // the state the view was actually built from, never to a later
        // state that would serve the stale view as fresh (/ship R1+B2).
        let fingerprint_scope = {
            // Hash the scope part once; per-server stamps are folded in
            // by `fingerprint_now` below.
            let mut h = DefaultHasher::new();
            hasher.finish().hash(&mut h);
            h
        };
        let fingerprint_now = |ids: &[String]| -> u64 {
            let mut h = fingerprint_scope.clone();
            for id in ids {
                id.hash(&mut h);
                self.deps.upstreams.view_stamp(id).hash(&mut h);
                self.deps.upstreams.status_stamp(id).hash(&mut h);
                self.deps.upstreams.tools_stamp(id).hash(&mut h);
                for account_id in self.deps.upstreams.account_ids_for_server(id) {
                    account_id.hash(&mut h);
                    self.deps
                        .upstreams
                        .account_status_stamp(&account_id)
                        .hash(&mut h);
                    self.deps
                        .upstreams
                        .tools_stamp_for_account(&account_id)
                        .hash(&mut h);
                    // Account metadata (enabled/is_primary/handle/name) as
                    // recorded by the manager when the account's supervisor
                    // was (re)spawned: a rename or primary switch flips the
                    // view even when status and tools do not change.
                    self.deps
                        .upstreams
                        .account_meta_stamp(&account_id)
                        .hash(&mut h);
                }
            }
            h.finish()
        };
        let fingerprint = fingerprint_now(&ids);
        {
            let cache = self.relay.inner.view_cache.lock().await;
            if let Some((stamp, view)) = cache.as_ref()
                && *stamp == fingerprint
            {
                return Ok(view.clone());
            }
        }
        // Slow path (cache miss only): read every record in ONE query — a
        // DB error propagates instead of silently degrading to an
        // empty/-32601 view; an unknown server contributes nothing — and
        // clone snapshots only here.
        let records = self
            .deps
            .upstreams
            .record_results(&ids)
            .await
            .map_err(|e| UpstreamError::Unavailable(e.to_string()))?;
        let mut upstreams: Vec<UpstreamTools> = Vec::new();
        for id in &ids {
            let Some(rec) = records.get(id) else { continue };
            if !rec.enabled {
                continue;
            }
            let accounts = self
                .deps
                .upstreams
                .accounts_for_server(id)
                .await
                .map_err(|e| UpstreamError::Unavailable(e.to_string()))?;
            if accounts.is_empty() {
                let status = self.deps.upstreams.status(id);
                if matches!(
                    status,
                    Some(crate::types::ServerStatus::Disabled)
                        | Some(crate::types::ServerStatus::NeedsReauth)
                ) {
                    continue;
                }
                let tools = self.tools_from_snapshot(self.deps.upstreams.tools(id));
                upstreams.push(UpstreamTools {
                    server_id: rec.id.clone(),
                    slug: rec.slug.clone(),
                    account_id: rec.id.clone(),
                    account_handle: rec.slug.clone(),
                    account_name: rec.name.clone(),
                    account_is_primary: true,
                    multi_account: false,
                    tools,
                });
                continue;
            }
            let multi_account = accounts.len() > 1;
            for account in accounts {
                if !account.enabled {
                    continue;
                }
                let status = self.deps.upstreams.status_for_account(&account.id);
                if matches!(
                    status,
                    Some(crate::types::ServerStatus::Disabled)
                        | Some(crate::types::ServerStatus::NeedsReauth)
                ) {
                    continue;
                }
                let tools =
                    self.tools_from_snapshot(self.deps.upstreams.tools_for_account(&account.id));
                upstreams.push(UpstreamTools {
                    server_id: rec.id.clone(),
                    slug: rec.slug.clone(),
                    account_id: account.id,
                    account_handle: account.handle,
                    account_name: account.name,
                    account_is_primary: account.is_primary,
                    multi_account,
                    tools,
                });
            }
        }
        let all = visible_tools(grants, rules, &upstreams);
        // A slug endpoint serves exactly one target: a server slug keeps
        // only that server's direct tools, a VMCP slug only that VMCP's
        // composed tools. `/mcp` (union) serves everything.
        let filtered = match slug_target {
            None => all,
            Some(SlugScopeTarget::Server(server_id)) => all
                .into_iter()
                .filter(|t| matches!(&t.source, ToolSource::Server(id, _, _) if id == server_id))
                .collect(),
            Some(SlugScopeTarget::Vmcp(vmcp_id)) => all
                .into_iter()
                .filter(|t| matches!(&t.source, ToolSource::Vmcp(id, _, _, _) if id == vmcp_id))
                .collect(),
        };
        let shared = Arc::new(filtered);
        // Cache ONLY when nothing changed while the view was being
        // built: the pre-read `fingerprint` is the state the snapshots
        // were read from. If a publish landed mid-build, the recomputed
        // fingerprint differs — the just-built view (possibly a mix of
        // old/new snapshots) is still correct to RETURN for this
        // request, but must not be stored under the new stamp, or the
        // next request would be served this stale view as current (B2).
        if fingerprint_now(&ids) == fingerprint {
            *self.relay.inner.view_cache.lock().await = Some((fingerprint, shared.clone()));
        }
        Ok(shared)
    }

    fn tools_from_snapshot(&self, snap: Option<crate::types::ToolSnapshot>) -> Vec<CoreToolDef> {
        match snap {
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
        }
    }

    /// Live layer-2 session for one account of `server_id`, opened lazily
    /// and reused for the rest of this inbound session.
    async fn layer2(
        &self,
        server_id: &str,
        account_id: &str,
    ) -> Result<Arc<UpstreamConnection>, UpstreamError> {
        {
            let peers = self.relay.inner.peers.lock().await;
            if let Some(conn) = peers.get(account_id)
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
            .session_for_account(&self.session_id(), server_id, account_id, relay_client)
            .await?;
        let conn = Arc::new(conn);
        let (winner, loser) = self.relay.install_peer(account_id, conn).await;
        if let Some(loser) = loser {
            loser.kill_child().await;
        }
        Ok(winner)
    }

    fn session_id(&self) -> String {
        self.relay.inner.id.clone()
    }

    /// Per-request scope when present, else the session scope, else the
    /// static deps scope: the same precedence `visible_for` uses.
    async fn current_slug_target(
        &self,
        extensions: &rmcp::model::Extensions,
    ) -> Option<SlugScopeTarget> {
        if let Some(scope) = request_scope(extensions) {
            return scope.slug_target().cloned();
        }
        if let Some(scope) = self.relay.scope().await {
            return scope.slug_target().cloned();
        }
        self.deps.scope.slug_target().cloned()
    }

    /// Resolve the gateway context for one request: per-request extension
    /// first, then the session context (legacy SSE), else `None` (bare
    /// handlers in unit tests emit no gateway rows).
    async fn gateway_ctx(&self, extensions: &rmcp::model::Extensions) -> Option<GatewayContext> {
        match request_gateway_context(extensions) {
            Some(context) => Some(context),
            None => self.relay.gateway_context().await,
        }
    }

    /// Emit one gateway telemetry row (contracts §25) without awaiting:
    /// the sink is a bounded queue and drops under pressure.
    fn emit_gateway(&self, base: &GatewayContext, report: GatewayReport, started: Instant) {
        let GatewayReport {
            server_id,
            vmcp_id,
            account_id,
            account_label,
            level,
            outcome,
            message,
        } = report;
        let context = GatewayContext {
            endpoint: base.endpoint,
            server_id,
            vmcp_id,
            key_id: base.key_id.clone(),
            key_display_id: base.key_display_id.clone(),
        };
        let elapsed = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
        let mut event = NewEvent::gateway(&context, level, elapsed, outcome, message);
        event.account_id = account_id;
        event.account_label = account_label;
        self.deps.gateway_sink.emit(event);
    }

    /// Report with the request's resolved source carried through unchanged.
    fn same_source_report(
        base: &GatewayContext,
        level: EventLevel,
        outcome: EventOutcome,
        message: String,
    ) -> GatewayReport {
        GatewayReport {
            server_id: base.server_id.clone(),
            vmcp_id: base.vmcp_id.clone(),
            account_id: None,
            account_label: None,
            level,
            outcome,
            message,
        }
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
        let started = Instant::now();
        let gateway = self.gateway_ctx(&context.extensions).await;
        if let Some(entry) = &gateway {
            self.relay.set_gateway_context(entry.clone()).await;
        }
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
        #[cfg(feature = "test-fixtures")]
        self.relay.mark_active();
        if context.peer.peer_info().is_none() {
            context.peer.set_peer_info(request);
        }
        let result = self.get_info();
        if let Some(ctx) = &gateway {
            self.emit_gateway(
                ctx,
                Self::same_source_report(
                    ctx,
                    EventLevel::Debug,
                    EventOutcome::Ok,
                    "initialize".into(),
                ),
                started,
            );
        }
        Ok(result)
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
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let started = Instant::now();
        let gateway = self.gateway_ctx(&context.extensions).await;
        // Per-request scope when the transport carries one (streamable
        // HTTP stamps it per request; SSE/systemd does not) — a
        // long-lived session then tracks handler-side grant changes
        // instead of freezing its initialize-time scope (/ship Medium).
        let visible = match self.visible_for(request_scope(&context.extensions)).await {
            Ok(visible) => visible,
            Err(err) => {
                if let Some(ctx) = &gateway {
                    self.emit_gateway(
                        ctx,
                        Self::same_source_report(
                            ctx,
                            EventLevel::Error,
                            EventOutcome::Error,
                            format!("tools/list failed: {}", error_category(&err)),
                        ),
                        started,
                    );
                }
                return Err(client_rpc_error(&err));
            }
        };
        let tools: Vec<Tool> = visible
            .iter()
            .map(|t| {
                let schema: JsonObject = match &t.tool_def.input_schema {
                    serde_json::Value::Object(o) => o.clone(),
                    _ => serde_json::Map::new(),
                };
                Tool {
                    name: t.exposed_name.clone().into(),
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
        if let Some(ctx) = &gateway {
            self.emit_gateway(
                ctx,
                Self::same_source_report(
                    ctx,
                    EventLevel::Debug,
                    EventOutcome::Ok,
                    format!("tools/list ({} tools)", tools.len()),
                ),
                started,
            );
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParam,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let gateway = self.gateway_ctx(&context.extensions).await;
        let exposed = request.name.as_ref();
        let visible_tools_list = match self.visible_for(request_scope(&context.extensions)).await {
            Ok(visible) => visible,
            Err(err) => {
                if let Some(ctx) = &gateway {
                    self.emit_gateway(
                        ctx,
                        Self::same_source_report(
                            ctx,
                            EventLevel::Error,
                            EventOutcome::Error,
                            format!("tools/call failed: {}", error_category(&err)),
                        ),
                        started,
                    );
                }
                return Err(client_rpc_error(&err));
            }
        };
        let Some(tool) = visible_tools_list
            .iter()
            .find(|t| t.exposed_name == exposed)
            .or_else(|| {
                visible_tools_list
                    .iter()
                    .find(|t| t.legacy_aliases.iter().any(|alias| alias == exposed))
            })
        else {
            if let Some(ctx) = &gateway {
                let (server_id, vmcp_id, message) =
                    match self.current_slug_target(&context.extensions).await {
                        Some(SlugScopeTarget::Vmcp(id)) => {
                            (None, Some(id), format!("tool excluded by rules: {exposed}"))
                        }
                        Some(SlugScopeTarget::Server(id)) => {
                            (Some(id), None, format!("tool not listed: {exposed}"))
                        }
                        None => (
                            ctx.server_id.clone(),
                            ctx.vmcp_id.clone(),
                            format!("tool not listed: {exposed}"),
                        ),
                    };
                self.emit_gateway(
                    ctx,
                    GatewayReport {
                        server_id,
                        vmcp_id,
                        account_id: None,
                        account_label: None,
                        level: EventLevel::Warn,
                        outcome: EventOutcome::Error,
                        message,
                    },
                    started,
                );
            }
            return Err(ErrorData::method_not_found::<
                rmcp::model::CallToolRequestMethod,
            >());
        };
        let (server_id, account_id, raw) = match &tool.source {
            ToolSource::Server(id, account_id, raw) => {
                (id.clone(), account_id.clone(), raw.clone())
            }
            ToolSource::Vmcp(_, id, account_id, raw) => {
                (id.clone(), account_id.clone(), raw.clone())
            }
        };
        // The visible list freezes the account's display name at view-build
        // time; the view fingerprint covers the account metadata (manager
        // `account_meta_stamp`), so a rename rebuilds the view and the next
        // event freezes the new label without a per-call database read.
        let account_label = gateway.as_ref().map(|_| tool.account_label.clone());
        let request_id = context.id.to_string();
        self.relay.note_request(&request_id, &account_id).await;
        // Preserve the client's progress token verbatim (T19): register it
        // for filtering and pass it upstream unchanged.
        let client_token = context.meta.get_progress_token();
        let client_token_value = client_token
            .as_ref()
            .and_then(|t| serde_json::to_value(t).ok());

        let result = async {
            let conn = self.layer2(&server_id, &account_id).await?;
            // Bind the sink that registered the token so cleanup goes
            // through the same handle: the post-call session lookup could
            // miss when the session disappears mid-call (M3), and a
            // dropped/cancelled future skips post-await cleanup entirely.
            let _progress_guard = client_token_value.as_ref().and_then(|value| {
                let sink = conn.relay().relay_client().inbound_sink()?;
                sink.register_progress_token(value.clone());
                Some(ProgressTokenGuard {
                    sink,
                    token: value.clone(),
                })
            });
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
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(err) => {
                if let Some(ctx) = &gateway {
                    self.emit_gateway(
                        ctx,
                        GatewayReport {
                            server_id: Some(server_id.clone()),
                            vmcp_id: None,
                            account_id: Some(account_id.clone()),
                            account_label: account_label.clone(),
                            level: EventLevel::Error,
                            outcome: EventOutcome::Error,
                            message: format!("tools/call failed: {}", error_category(&err)),
                        },
                        started,
                    );
                }
                return Err(client_rpc_error(&err));
            }
        };
        if let Some(ctx) = &gateway {
            self.emit_gateway(
                ctx,
                GatewayReport {
                    server_id: Some(server_id.clone()),
                    vmcp_id: None,
                    account_id: Some(account_id.clone()),
                    account_label: account_label.clone(),
                    level: EventLevel::Info,
                    outcome: EventOutcome::Ok,
                    message: format!("tools/call {exposed} completed"),
                },
                started,
            );
        }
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
        if let Some(account_id) = self.relay.server_for_request(&rid).await {
            // Clone the connection out, drop the peers guard, THEN await
            // the upstream notification (never await under the lock).
            let conn = self.relay.session_for(&account_id).await;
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
    use crate::fixture::test_support;
    use crate::types::McpServerRecord;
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

    /// Build a real (echo-backed) `UpstreamConnection` for install_peer
    /// tests. Returns the conn and its cancellation token handle.
    async fn fake_conn(
        url: &str,
        server_id: &str,
    ) -> (Arc<UpstreamConnection>, tokio_util::sync::CancellationToken) {
        use rmcp::ServiceExt;
        use rmcp::transport::streamable_http_client::{
            StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
        };
        let ct = tokio_util::sync::CancellationToken::new();
        let transport = StreamableHttpClientTransport::with_client(
            reqwest::Client::new(),
            StreamableHttpClientTransportConfig::with_uri(url),
        );
        let service = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            RelayClient::new().serve_with_ct(transport, ct.clone()),
        )
        .await
        .expect("fake conn serve timed out")
        .expect("fake conn serve failed");
        (
            Arc::new(UpstreamConnection::new(
                service,
                server_id.to_owned(),
                ct.clone(),
            )),
            ct,
        )
    }

    #[tokio::test]
    async fn install_peer_concurrent_loser_killed_deterministically() {
        // I-1: two layer2() racers both miss the fast-path cache and open
        // fresh sessions; exactly one installs as winner, the other is
        // returned as loser and killed AFTER the peers lock drops.
        let url =
            crate::fixture::spawn_echo_http(tokio_util::sync::CancellationToken::new(), None).await;
        let relay = SessionRelay::new(
            #[cfg(feature = "test-fixtures")]
            None,
            None,
        );
        let (c1, ct1) = fake_conn(&url, "srv-1").await;
        let (c2, ct2) = fake_conn(&url, "srv-1").await;
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let r1 = relay.clone();
        let b1 = barrier.clone();
        let c1m = c1.clone();
        let t1 = tokio::spawn(async move {
            b1.wait().await;
            r1.install_peer("srv-1", c1m).await
        });
        let r2 = relay.clone();
        let b2 = barrier.clone();
        let c2m = c2.clone();
        let t2 = tokio::spawn(async move {
            b2.wait().await;
            r2.install_peer("srv-1", c2m).await
        });
        let (w1, l1) = t1.await.unwrap();
        let (w2, l2) = t2.await.unwrap();
        // Exactly one loser across both racers.
        let losers: Vec<_> = [l1, l2].into_iter().flatten().collect();
        assert_eq!(losers.len(), 1, "exactly one loser must be killed");
        // Both racers converge on the same winner, installed in peers.
        assert!(Arc::ptr_eq(&w1, &w2), "racers must agree on the winner");
        let installed = relay.session_for("srv-1").await.expect("winner installed");
        assert!(Arc::ptr_eq(&installed, &w1));
        // Winner stays alive; loser is killed (its ct cancels) — the
        // production caller does this after install_peer returns.
        for loser in &losers {
            loser.kill_child().await;
        }
        let (winner_ct, loser_ct) = if Arc::ptr_eq(&losers[0], &c1) {
            (ct2.clone(), ct1.clone())
        } else {
            (ct1.clone(), ct2.clone())
        };
        assert!(loser_ct.is_cancelled(), "loser ct must be cancelled");
        assert!(!winner_ct.is_cancelled(), "winner ct must stay live");
    }

    /// Minimal in-crate `ServerRepo` fake for the `layer2()` race test:
    /// serves one fixed record, no secrets.
    #[derive(Clone)]
    struct OneRepo(std::sync::Arc<McpServerRecord>);

    impl crate::manager::ServerRepo for OneRepo {
        async fn get(
            &self,
            id: &str,
        ) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok((self.0.id == id).then(|| (*self.0).clone()))
        }

        async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok(vec![(*self.0).clone()])
        }

        async fn secrets(
            &self,
            _rec: &McpServerRecord,
        ) -> Result<crate::connect::AuthSecrets, fmcp_core::error::FmcpError> {
            Ok(crate::connect::AuthSecrets::default())
        }
    }

    #[tokio::test]
    async fn layer2_concurrent_racers_converge_and_loser_is_killed() {
        // I-1 (full path): two `layer2()` racers on clones of one handler
        // (shared relay) both miss the fast-path cache and open fresh
        // upstream sessions via the manager. Exactly one installs as
        // winner; the loser's transport ct is cancelled by `layer2()`
        // itself (not by the test double-calling kill_child).
        use std::collections::BTreeMap;

        let url =
            crate::fixture::spawn_echo_http(tokio_util::sync::CancellationToken::new(), None).await;
        let rec = McpServerRecord {
            id: "srv-1".into(),
            slug: "echo".into(),
            name: "Echo".into(),
            transport: crate::types::Transport::StreamableHttp,
            url: Some(url),
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            auth_mode: crate::types::AuthMode::None,
            auth_config: crate::types::AuthConfig::default(),
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        };
        let manager = Arc::new(test_support::upstream_manager(
            OneRepo(Arc::new(rec)),
            Arc::new(fmcp_core::crypto::Crypto::from_raw_key([3u8; 32])),
            Arc::new(test_support::oauth_flow(
                crate::auth::InMemoryBackend::default(),
                crate::auth::PendingAuthRegistry::new(),
                None,
            )),
        ));
        let handler = InboundHandler::new(super::super::InboundDeps {
            upstreams: manager,
            scope: super::super::ResolvedScope::Union {
                grants: vec![],
                rules: vec![],
            },
            sessions_active: None,
            gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
        });

        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let h1 = handler.clone();
        let b1 = barrier.clone();
        let t1 = tokio::spawn(async move {
            b1.wait().await;
            h1.layer2("srv-1", "srv-1").await
        });
        let h2 = handler.clone();
        let b2 = barrier.clone();
        let t2 = tokio::spawn(async move {
            b2.wait().await;
            h2.layer2("srv-1", "srv-1").await
        });
        let w1 = t1.await.unwrap().expect("racer 1 layer2");
        let w2 = t2.await.unwrap().expect("racer 2 layer2");
        assert!(
            Arc::ptr_eq(&w1, &w2),
            "racers must converge on the same installed winner"
        );
        assert!(
            !w1.session_ct().is_cancelled(),
            "winner must stay live after the race"
        );
        // The loser (if a second session was opened at all) must have
        // been killed by layer2(): poll its ct via the manager session
        // table is indirect, so instead assert the installed peer is
        // the live winner and a follow-up fast-path call returns it.

        let again = handler
            .layer2("srv-1", "srv-1")
            .await
            .expect("fast-path layer2");
        assert!(Arc::ptr_eq(&again, &w1), "fast path must reuse the winner");
        handler.close().await;
    }
    /// Counting repo: proves the `visible()` hot path serves repeat
    /// calls from the view cache without touching the DB (the fix for
    /// the per-call SQL read + snapshot clone on every tool call).
    struct CountingRepo {
        rec: std::sync::Arc<McpServerRecord>,
        gets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl crate::manager::ServerRepo for CountingRepo {
        async fn get(
            &self,
            id: &str,
        ) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
            self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok((self.rec.id == id).then(|| (*self.rec).clone()))
        }

        async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok(vec![(*self.rec).clone()])
        }

        async fn secrets(
            &self,
            _rec: &McpServerRecord,
        ) -> Result<crate::connect::AuthSecrets, fmcp_core::error::FmcpError> {
            Ok(crate::connect::AuthSecrets::default())
        }
    }

    fn scope_with_grants(grants: Vec<super::super::ResolvedGrant>) -> super::super::ResolvedScope {
        super::super::ResolvedScope::Union {
            grants,
            rules: Vec::new(),
        }
    }

    #[test]
    fn request_scope_reads_parts_nested_scope() {
        // Streamable shape: outer extensions hold the HTTP Parts; the
        // mount middleware's ResolvedScope lives inside Parts.
        let parts_req = axum::http::Request::builder()
            .extension(scope_with_grants(vec![super::super::ResolvedGrant {
                target: fmcp_core::grants::GrantTarget::Server("srv-1".into()),
                server_id: None,
                account_id: None,
                tool_pattern: None,
                mode: fmcp_core::grants::GrantMode::All,
            }]))
            .body(())
            .expect("request builds");
        let mut outer = rmcp::model::Extensions::new();
        outer.insert(parts_req.into_parts().0);
        let got = request_scope(&outer).expect("nested scope must resolve");
        assert_eq!(got.grants().len(), 1);
        assert!(matches!(
            &got.grants()[0].target,
            fmcp_core::grants::GrantTarget::Server(id) if id == "srv-1"
        ));
    }

    #[test]
    fn request_scope_absent_without_parts() {
        // SSE shape: no Parts stamped -> caller falls back to the
        // initialize-time session scope.
        let outer = rmcp::model::Extensions::new();
        assert!(request_scope(&outer).is_none());
        let mut parts_only = rmcp::model::Extensions::new();
        let req = axum::http::Request::builder().body(()).expect("builds");
        parts_only.insert(req.into_parts().0);
        assert!(request_scope(&parts_only).is_none());
    }

    #[tokio::test]
    async fn visible_second_call_hits_cache_without_db_read() {
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let url =
            crate::fixture::spawn_echo_http(tokio_util::sync::CancellationToken::new(), None).await;
        let rec = McpServerRecord {
            id: "srv-1".into(),
            slug: "echo".into(),
            name: "Echo".into(),
            transport: crate::types::Transport::StreamableHttp,
            url: Some(url),
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            auth_mode: crate::types::AuthMode::None,
            auth_config: crate::types::AuthConfig::default(),
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        };
        let gets = Arc::new(AtomicUsize::new(0));
        let manager = Arc::new(test_support::upstream_manager(
            CountingRepo {
                rec: Arc::new(rec),
                gets: gets.clone(),
            },
            Arc::new(fmcp_core::crypto::Crypto::from_raw_key([5u8; 32])),
            Arc::new(test_support::oauth_flow(
                crate::auth::InMemoryBackend::default(),
                crate::auth::PendingAuthRegistry::new(),
                None,
            )),
        ));
        let ct = tokio_util::sync::CancellationToken::new();
        manager.start_all(ct.clone()).await;
        // Wait for the layer-1 snapshot so the view is non-trivial.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while manager.tools_stamp("srv-1").is_none() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            manager.tools_stamp("srv-1").is_some(),
            "snapshot never arrived"
        );

        let handler = InboundHandler::new(super::super::InboundDeps {
            upstreams: manager,
            scope: super::super::ResolvedScope::Union {
                grants: vec![super::super::ResolvedGrant {
                    target: fmcp_core::grants::GrantTarget::Server("srv-1".into()),
                    server_id: None,
                    account_id: None,
                    tool_pattern: None,
                    mode: fmcp_core::grants::GrantMode::All,
                }],
                rules: vec![],
            },
            sessions_active: None,
            gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
        });

        let first = handler.visible().await.expect("first visible");
        assert!(!first.is_empty(), "echo tools must be visible");
        let after_first = gets.load(Ordering::SeqCst);

        let second = handler.visible().await.expect("second visible");
        assert!(
            Arc::ptr_eq(&first, &second),
            "second call must reuse the view"
        );
        assert_eq!(
            gets.load(Ordering::SeqCst),
            after_first,
            "cache-hit visible() must not read the DB"
        );
        handler.close().await;
        ct.cancel();
    }

    /// Multi-record counting repo for the fingerprint pin test below:
    /// `get` resolves by id from a fixed record set.
    struct MultiCountingRepo {
        recs: std::sync::Arc<std::collections::BTreeMap<String, McpServerRecord>>,
        gets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl crate::manager::ServerRepo for MultiCountingRepo {
        async fn get(
            &self,
            id: &str,
        ) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
            self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.recs.get(id).cloned())
        }

        async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok(self.recs.values().cloned().collect())
        }

        async fn secrets(
            &self,
            _rec: &McpServerRecord,
        ) -> Result<crate::connect::AuthSecrets, fmcp_core::error::FmcpError> {
            Ok(crate::connect::AuthSecrets::default())
        }
    }

    /// D2 fingerprint pin: changing ONLY a grant's `server_id` must
    /// invalidate the cached view. Deleting the `g.server_id.hash`
    /// line from the fingerprint (handler.rs /ship) would serve the
    /// stale cross-server view forever — every fixture in the cache
    /// tests used `server_id: None`, leaving that hash line unpinned.
    #[tokio::test]
    async fn visible_rebuilds_when_only_grant_server_id_changes() {
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let ct = tokio_util::sync::CancellationToken::new();
        let url =
            crate::fixture::spawn_echo_http(tokio_util::sync::CancellationToken::clone(&ct), None)
                .await;
        let mk_rec = |id: &str, slug: &str| McpServerRecord {
            id: id.into(),
            slug: slug.into(),
            name: slug.into(),
            transport: crate::types::Transport::StreamableHttp,
            url: Some(url.clone()),
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            auth_mode: crate::types::AuthMode::None,
            auth_config: crate::types::AuthConfig::default(),
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        };
        let recs: BTreeMap<String, McpServerRecord> = [
            ("srv-1", mk_rec("srv-1", "echo1")),
            ("srv-2", mk_rec("srv-2", "echo2")),
        ]
        .into_iter()
        .map(|(id, r)| (id.to_string(), r))
        .collect();
        let gets = Arc::new(AtomicUsize::new(0));
        let manager = Arc::new(test_support::upstream_manager(
            MultiCountingRepo {
                recs: Arc::new(recs),
                gets: gets.clone(),
            },
            Arc::new(fmcp_core::crypto::Crypto::from_raw_key([5u8; 32])),
            Arc::new(test_support::oauth_flow(
                crate::auth::InMemoryBackend::default(),
                crate::auth::PendingAuthRegistry::new(),
                None,
            )),
        ));
        manager.start_all(ct.clone()).await;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while (manager.tools_stamp("srv-1").is_none() || manager.tools_stamp("srv-2").is_none())
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            manager.tools_stamp("srv-1").is_some() && manager.tools_stamp("srv-2").is_some(),
            "both snapshots must arrive"
        );

        let scoped = |srv: &str| super::super::ResolvedScope::Union {
            grants: vec![super::super::ResolvedGrant {
                target: fmcp_core::grants::GrantTarget::Vmcp("v1".into()),
                server_id: Some(srv.into()),
                account_id: None,
                tool_pattern: Some("echo".into()),
                mode: fmcp_core::grants::GrantMode::Include,
            }],
            rules: vec![
                super::super::ResolvedVmcpRule {
                    vmcp_id: "v1".into(),
                    vmcp_slug: "vm1".into(),
                    server_id: "srv-1".into(),
                    account_id: None,
                    tool_pattern: Some("*".into()),
                    mode: fmcp_core::grants::GrantMode::Include,
                },
                super::super::ResolvedVmcpRule {
                    vmcp_id: "v1".into(),
                    vmcp_slug: "vm1".into(),
                    server_id: "srv-2".into(),
                    account_id: None,
                    tool_pattern: Some("*".into()),
                    mode: fmcp_core::grants::GrantMode::Include,
                },
            ],
        };

        let handler = InboundHandler::new(super::super::InboundDeps {
            upstreams: manager,
            scope: scoped("srv-1"),
            sessions_active: None,
            gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
        });

        let first = handler.visible().await.expect("first visible");
        assert_eq!(first.len(), 1, "only srv-1's echo is granted: {first:?}");
        assert_eq!(
            first[0].source,
            ToolSource::Vmcp("v1".into(), "srv-1".into(), "srv-1".into(), "echo".into())
        );
        let second = handler.visible().await.expect("second visible");
        assert!(Arc::ptr_eq(&first, &second), "unchanged scope hits cache");

        let gets_before = gets.load(Ordering::SeqCst);
        // Scope differs ONLY in the grant's server_id (same target,
        // pattern, mode, rules, stamps) — the fingerprint hash of
        // server_id is the sole invalidation trigger.
        handler.relay().set_scope(scoped("srv-2")).await;
        let third = handler.visible().await.expect("visible after scope flip");
        assert!(
            !Arc::ptr_eq(&first, &third),
            "server_id-only change must rebuild, not serve the cached view"
        );
        assert!(
            gets.load(Ordering::SeqCst) > gets_before,
            "rebuild must re-read server records"
        );
        assert_eq!(third.len(), 1, "only srv-2's echo now: {third:?}");
        assert_eq!(
            third[0].source,
            ToolSource::Vmcp("v1".into(), "srv-2".into(), "srv-2".into(), "echo".into())
        );
        handler.close().await;
        ct.cancel();
    }

    /// Two-record repo that counts record reads by shape: `batches` is
    /// one `get_many` call, `gets` one per-id `get`. A union scope over
    /// two servers must cost ONE batch on a cold `visible()`, never two
    /// per-id reads (N6).
    struct BatchedRepo {
        recs: std::sync::Arc<std::collections::BTreeMap<String, McpServerRecord>>,
        gets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        batches: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl crate::manager::ServerRepo for BatchedRepo {
        async fn get(
            &self,
            id: &str,
        ) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
            self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.recs.get(id).cloned())
        }

        async fn get_many(
            &self,
            ids: &[String],
        ) -> Result<std::collections::HashMap<String, McpServerRecord>, fmcp_core::error::FmcpError>
        {
            self.batches
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(ids
                .iter()
                .filter_map(|id| self.recs.get(id).map(|r| (id.clone(), r.clone())))
                .collect())
        }

        async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok(self.recs.values().cloned().collect())
        }

        async fn secrets(
            &self,
            _rec: &McpServerRecord,
        ) -> Result<crate::connect::AuthSecrets, fmcp_core::error::FmcpError> {
            Ok(crate::connect::AuthSecrets::default())
        }
    }

    #[tokio::test]
    async fn union_scope_reads_records_in_one_batch() {
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mk_rec = |id: &str| McpServerRecord {
            id: id.into(),
            slug: id.into(),
            name: id.into(),
            transport: crate::types::Transport::StreamableHttp,
            url: Some("http://127.0.0.1:1/mcp".into()),
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            auth_mode: crate::types::AuthMode::None,
            auth_config: crate::types::AuthConfig::default(),
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        };
        let recs: BTreeMap<String, McpServerRecord> = ["srv-1", "srv-2"]
            .into_iter()
            .map(|id| (id.to_string(), mk_rec(id)))
            .collect();
        let gets = Arc::new(AtomicUsize::new(0));
        let batches = Arc::new(AtomicUsize::new(0));
        let manager = Arc::new(test_support::upstream_manager(
            BatchedRepo {
                recs: Arc::new(recs),
                gets: gets.clone(),
                batches: batches.clone(),
            },
            Arc::new(fmcp_core::crypto::Crypto::from_raw_key([5u8; 32])),
            Arc::new(test_support::oauth_flow(
                crate::auth::InMemoryBackend::default(),
                crate::auth::PendingAuthRegistry::new(),
                None,
            )),
        ));
        let grants = ["srv-1", "srv-2"]
            .into_iter()
            .map(|id| super::super::ResolvedGrant {
                target: fmcp_core::grants::GrantTarget::Server(id.into()),
                server_id: None,
                account_id: None,
                tool_pattern: None,
                mode: fmcp_core::grants::GrantMode::All,
            })
            .collect();
        let handler = InboundHandler::new(super::super::InboundDeps {
            upstreams: manager,
            scope: super::super::ResolvedScope::Union {
                grants,
                rules: Vec::new(),
            },
            sessions_active: None,
            gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
        });
        handler.visible().await.expect("cold visible");
        assert_eq!(
            batches.load(Ordering::SeqCst),
            1,
            "a two-server union must read records in one batch"
        );
        assert_eq!(
            gets.load(Ordering::SeqCst),
            0,
            "the slow path must not fall back to per-id reads"
        );
        handler.close().await;
    }

    /// Repo that parks inside `get()` when armed — the test then bumps
    /// the manager's tools version (a publish landing mid-build, B2)
    /// and releases it. Deterministic: no sleeps, no races.
    struct FlippingRepo {
        rec: std::sync::Arc<McpServerRecord>,
        gets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        gate_at_get: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        entered: std::sync::Arc<tokio::sync::Notify>,
        release: std::sync::Arc<tokio::sync::Notify>,
    }

    impl crate::manager::ServerRepo for FlippingRepo {
        async fn get(
            &self,
            id: &str,
        ) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
            use std::sync::atomic::Ordering;
            let n = self.gets.fetch_add(1, Ordering::SeqCst) + 1;
            if n == self.gate_at_get.load(Ordering::SeqCst) {
                self.entered.notify_one();
                self.release.notified().await;
            }
            Ok((self.rec.id == id).then(|| (*self.rec).clone()))
        }

        async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok(vec![(*self.rec).clone()])
        }

        async fn secrets(
            &self,
            _rec: &McpServerRecord,
        ) -> Result<crate::connect::AuthSecrets, fmcp_core::error::FmcpError> {
            Ok(crate::connect::AuthSecrets::default())
        }
    }

    /// B2 (G2): when the fingerprint changes while `visible()` is
    /// building (a publish landed mid-build), the just-built view must
    /// still be RETURNED for this request but must NOT be cached under
    /// the new stamp — otherwise the next request would be served the
    /// stale view as current. The following call rebuilds (DB read)
    /// and only then caches.
    #[tokio::test]
    async fn visible_mid_build_publish_is_returned_but_not_cached() {
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let url =
            crate::fixture::spawn_echo_http(tokio_util::sync::CancellationToken::new(), None).await;
        let rec = McpServerRecord {
            id: "srv-1".into(),
            slug: "echo".into(),
            name: "Echo".into(),
            transport: crate::types::Transport::StreamableHttp,
            url: Some(url),
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            auth_mode: crate::types::AuthMode::None,
            auth_config: crate::types::AuthConfig::default(),
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        };
        let gets = Arc::new(AtomicUsize::new(0));
        // Never park (usize::MAX) until armed below.
        let gate_at_get = Arc::new(AtomicUsize::new(usize::MAX));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let manager = Arc::new(test_support::upstream_manager(
            FlippingRepo {
                rec: Arc::new(rec),
                gets: gets.clone(),
                gate_at_get: gate_at_get.clone(),
                entered: entered.clone(),
                release: release.clone(),
            },
            Arc::new(fmcp_core::crypto::Crypto::from_raw_key([5u8; 32])),
            Arc::new(test_support::oauth_flow(
                crate::auth::InMemoryBackend::default(),
                crate::auth::PendingAuthRegistry::new(),
                None,
            )),
        ));
        let ct = tokio_util::sync::CancellationToken::new();
        manager.start_all(ct.clone()).await;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while manager.tools_stamp("srv-1").is_none() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            manager.tools_stamp("srv-1").is_some(),
            "snapshot never arrived"
        );

        // Arm the gate on the next repo get (inside visible()'s slow
        // path), keep a handle on the manager for the concurrent bump.
        gate_at_get.store(gets.load(Ordering::SeqCst) + 1, Ordering::SeqCst);
        let manager2 = manager.clone();

        let handler = InboundHandler::new(super::super::InboundDeps {
            upstreams: manager,
            scope: super::super::ResolvedScope::Union {
                grants: vec![super::super::ResolvedGrant {
                    target: fmcp_core::grants::GrantTarget::Server("srv-1".into()),
                    server_id: None,
                    account_id: None,
                    tool_pattern: None,
                    mode: fmcp_core::grants::GrantMode::All,
                }],
                rules: vec![],
            },
            sessions_active: None,
            gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
        });

        // First call runs on a task: it parks inside the repo get while
        // the slow path is mid-build. Bump the tools version (a publish
        // landing mid-build) and release it — fingerprint_now must now
        // differ from the pre-build fingerprint.
        let handler_task = handler.clone();
        let first_task =
            tokio::spawn(async move { handler_task.visible().await.expect("first visible") });
        entered.notified().await;
        manager2.bump_tools_version_for_test("srv-1");
        release.notify_one();
        let first = first_task.await.expect("first visible task");
        assert!(!first.is_empty(), "the built view is still returned");
        let after_first = gets.load(Ordering::SeqCst);

        let second = handler.visible().await.expect("second visible");
        assert!(
            !Arc::ptr_eq(&first, &second),
            "mid-build-changed view must not be served from cache"
        );
        assert!(
            gets.load(Ordering::SeqCst) > after_first,
            "second call must rebuild from the DB (no cache entry)"
        );
        let after_second = gets.load(Ordering::SeqCst);

        // Now stable: the rebuilt view caches and the third call hits.
        let third = handler.visible().await.expect("third visible");
        assert!(Arc::ptr_eq(&second, &third), "stable view must cache");
        assert_eq!(
            gets.load(Ordering::SeqCst),
            after_second,
            "cache-hit visible() must not read the DB"
        );
        handler.close().await;
        ct.cancel();
    }
    // Regression (/ship R2): _meta and annotations must survive the
    // connect->handler round-trip for EVERY variant that can carry
    // them. (Audio has no meta field in rmcp 0.9.1; annotations still
    // round-trip there.)
    #[test]
    fn meta_and_annotations_survive_roundtrip_per_variant() {
        use rmcp::model::{Annotations, Meta};

        fn meta_with(key: &str) -> Meta {
            let mut m = Meta::new();
            m.insert(key.to_string(), serde_json::json!("v"));
            m
        }
        let ann = || Annotations {
            audience: None,
            priority: Some(0.5),
            last_modified: None,
        };

        // Text
        let text = Content {
            raw: RawContent::Text(rmcp::model::RawTextContent {
                text: "hello".into(),
                meta: Some(meta_with("trace")),
            }),
            annotations: Some(ann()),
        };
        let wire = crate::connect::content_to_json(&text);
        assert_eq!(wire["_meta"]["trace"], "v", "text _meta encoded");
        assert_eq!(wire["annotations"]["priority"], 0.5, "text ann encoded");
        let back = content_from_json(&wire);
        match &back.raw {
            RawContent::Text(t) => {
                assert_eq!(t.text, "hello");
                assert_eq!(
                    t.meta.as_ref().and_then(|m| m.get("trace")),
                    Some(&serde_json::json!("v")),
                    "text _meta decoded"
                );
            }
            other => panic!("expected text, got {other:?}"),
        }
        assert_eq!(
            back.annotations.as_ref().and_then(|a| a.priority),
            Some(0.5)
        );

        // Image
        let image = Content {
            raw: RawContent::Image(rmcp::model::RawImageContent {
                data: "AA==".into(),
                mime_type: "image/png".into(),
                meta: Some(meta_with("trace")),
            }),
            annotations: Some(ann()),
        };
        let wire = crate::connect::content_to_json(&image);
        assert_eq!(wire["_meta"]["trace"], "v", "image _meta encoded");
        let back = content_from_json(&wire);
        match &back.raw {
            RawContent::Image(i) => {
                assert_eq!(
                    i.meta.as_ref().and_then(|m| m.get("trace")),
                    Some(&serde_json::json!("v")),
                    "image _meta decoded"
                );
            }
            other => panic!("expected image, got {other:?}"),
        }
        assert_eq!(
            back.annotations.as_ref().and_then(|a| a.priority),
            Some(0.5)
        );

        // Embedded resource
        let resource = Content {
            raw: RawContent::Resource(rmcp::model::RawEmbeddedResource {
                meta: Some(meta_with("trace")),
                resource: rmcp::model::ResourceContents::TextResourceContents {
                    uri: "file:///a.txt".into(),
                    text: "hello".into(),
                    mime_type: Some("text/plain".into()),
                    meta: None,
                },
            }),
            annotations: Some(ann()),
        };
        let wire = crate::connect::content_to_json(&resource);
        assert_eq!(wire["_meta"]["trace"], "v", "resource _meta encoded");
        assert_eq!(wire["annotations"]["priority"], 0.5);
        let back = content_from_json(&wire);
        match &back.raw {
            RawContent::Resource(r) => {
                assert_eq!(
                    r.meta.as_ref().and_then(|m| m.get("trace")),
                    Some(&serde_json::json!("v")),
                    "resource _meta decoded (was hardcoded None pre-fix)"
                );
            }
            other => panic!("expected resource, got {other:?}"),
        }
        assert_eq!(
            back.annotations.as_ref().and_then(|a| a.priority),
            Some(0.5)
        );

        // Audio: no meta field in rmcp; annotations must still survive.
        let audio = Content {
            raw: RawContent::Audio(rmcp::model::RawAudioContent {
                data: "AA==".into(),
                mime_type: "audio/wav".into(),
            }),
            annotations: Some(ann()),
        };
        let wire = crate::connect::content_to_json(&audio);
        assert_eq!(wire["annotations"]["priority"], 0.5, "audio ann encoded");
        let back = content_from_json(&wire);
        assert_eq!(
            back.annotations.as_ref().and_then(|a| a.priority),
            Some(0.5)
        );

        // Resource link: annotations survive; resource fields intact.
        let link = Content {
            raw: RawContent::ResourceLink(rmcp::model::RawResource {
                uri: "file:///x".into(),
                name: "x".into(),
                title: None,
                description: None,
                mime_type: None,
                size: None,
                icons: None,
            }),
            annotations: Some(ann()),
        };
        let wire = crate::connect::content_to_json(&link);
        assert_eq!(wire["annotations"]["priority"], 0.5, "link ann encoded");
        let back = content_from_json(&wire);
        assert_eq!(
            back.annotations.as_ref().and_then(|a| a.priority),
            Some(0.5)
        );
    }
}
