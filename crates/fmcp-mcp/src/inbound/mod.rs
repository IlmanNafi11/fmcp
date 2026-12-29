//! Inbound MCP server (plan 03 T17): one `InboundHandler` per client
//! session, tool view assembled from the pure matcher (`fmcp-core::grants`)
//! over layer-1 cached tool snapshots, calls routed through lazy layer-2
//! upstream sessions (`UpstreamManager::session`).
//!
//! Scope is resolved by `fmcp-server` (it owns the store + key auth) into
//! core matcher types ([`ResolvedGrant`] / [`ResolvedVmcpRule`]); this
//! crate depends only on `fmcp-core` for scope data — `fmcp-store`
//! depends on `fmcp-mcp`, so store types must never appear here. The
//! handler is generic over the manager's registry repo (`R: ServerRepo`)
//! and cloned per session by the streamable service factory / the SSE
//! transport loop.

pub mod errormap;
pub mod handler;
pub mod relay;
pub mod sse;

use fmcp_core::events::GatewaySink;
use std::sync::Arc;
#[cfg(feature = "test-fixtures")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use fmcp_core::grants::{ResolvedGrant, ResolvedVmcpRule};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};

use crate::manager::{ServerRepo, UpstreamManager};

pub use handler::InboundHandler;
pub use sse::{SessionOwnerKey, SseInbound, SseInboundDeps};

/// Which table a per-slug endpoint resolved to (`endpoint_slugs`
/// target kind), carrying the target id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlugScopeTarget {
    /// An MCP server slug: only that server's directly granted tools.
    Server(String),
    /// A virtual MCP slug: only that VMCP's composed tools.
    Vmcp(String),
}

/// Per-session visibility scope, resolved by the caller
/// (`fmcp-server`, which owns the store + key auth) at `initialize`
/// and carried on the session relay for the handler's whole life.
///
/// - `Union` — the key's full grant set: direct server grants plus
///   its granted VMCP views. `tools/list` is the union of both;
///   `rules` covers every granted VMCP.
/// - `Slug` — one per-slug endpoint (e.g. `/mcp/{slug}`): the same
///   key grants, but `target` names the one server or VMCP the slug
///   owns and the matcher keeps only that target's tools. The caller
///   guarantees the key is granted for the slug (it 403s otherwise) —
///   the handler never re-checks membership.
///
/// The handler holds a static `deps.scope` fallback (direct-
/// construction tests); a session-installed scope always wins over
/// it. Scope data is core matcher types only — this crate never sees
/// store rows (see module docs).
#[derive(Debug, Clone)]
pub enum ResolvedScope {
    /// `tools/list` = union of the key's direct server grants and its
    /// granted VMCP views. `rules` covers every granted VMCP.
    Union {
        grants: Vec<ResolvedGrant>,
        rules: Vec<ResolvedVmcpRule>,
    },
    /// Per-slug endpoint: exactly one target. A VMCP carries its rules;
    /// a server target carries none (its tools come from direct grants).
    /// The key is guaranteed granted for the slug (caller 403s otherwise).
    Slug {
        target: SlugScopeTarget,
        grants: Vec<ResolvedGrant>,
        rules: Vec<ResolvedVmcpRule>,
    },
}

impl ResolvedScope {
    pub fn grants(&self) -> &[ResolvedGrant] {
        match self {
            ResolvedScope::Union { grants, .. } => grants,
            ResolvedScope::Slug { grants, .. } => grants,
        }
    }

    pub fn rules(&self) -> &[ResolvedVmcpRule] {
        match self {
            ResolvedScope::Union { rules, .. } => rules,
            ResolvedScope::Slug { rules, .. } => rules,
        }
    }

    /// The target a per-slug scope narrows to, `None` for the union.
    pub fn slug_target(&self) -> Option<&SlugScopeTarget> {
        match self {
            ResolvedScope::Union { .. } => None,
            ResolvedScope::Slug { target, .. } => Some(target),
        }
    }
}

/// Shared counter of live inbound sessions.
///
/// `test-fixtures` seam: the atomic and its RMW sites exist only when
/// the feature is enabled (the `.verify` harness and the inbound tests
/// read it to prove sessions return to zero). Without the feature this
/// is a zero-sized no-op, so a release binary carries no counter and
/// no allocation.
#[derive(Clone, Debug, Default)]
pub struct SessionsActive {
    #[cfg(feature = "test-fixtures")]
    count: Arc<AtomicUsize>,
}

/// Compile-time proof that a release build carries no counter state.
#[cfg(not(feature = "test-fixtures"))]
const _: () = assert!(std::mem::size_of::<SessionsActive>() == 0);

impl SessionsActive {
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "test-fixtures")]
            count: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Current number of live inbound sessions (test seam).
    #[cfg(feature = "test-fixtures")]
    pub fn load(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }

    #[cfg(feature = "test-fixtures")]
    pub(crate) fn inc(&self) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }

    #[cfg(feature = "test-fixtures")]
    pub(crate) fn dec(&self) {
        self.count.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Dependencies shared by every inbound session handler.
pub struct InboundDeps<R: ServerRepo> {
    pub upstreams: Arc<UpstreamManager<R>>,
    pub scope: ResolvedScope,
    pub sessions_active: Option<SessionsActive>,
    pub gateway_sink: Arc<dyn GatewaySink>,
}

impl<R: ServerRepo> Clone for InboundDeps<R> {
    fn clone(&self) -> Self {
        Self {
            upstreams: self.upstreams.clone(),
            scope: self.scope.clone(),
            sessions_active: self.sessions_active.clone(),
            gateway_sink: self.gateway_sink.clone(),
        }
    }
}

/// Session manager that delegates to rmcp's [`LocalSessionManager`]
/// and, on every `close_session`, invokes the registered reaper with
/// the session id. The mount layer registers its owner-map cleanup
/// here: without it the streamable `session_id → key_id` bindings
/// accumulated forever (the SSE transport already removed its rows
/// on disconnect; streamable had no equivalent once the session
/// ended). `close_session` is the single funnel: DELETE-triggered
/// closes and transport-error closes both pass through it.
pub struct ReapingSessionManager {
    inner: LocalSessionManager,
    reaper: Arc<dyn Fn(String) + Send + Sync>,
}

impl ReapingSessionManager {
    /// Wrap a fresh local manager; `reaper` runs (synchronously, must
    /// be cheap/non-blocking — spawn if it needs to await) with the
    /// session id every time a session closes.
    pub fn new(reaper: Arc<dyn Fn(String) + Send + Sync>) -> Self {
        Self {
            inner: LocalSessionManager::default(),
            reaper,
        }
    }
}

impl rmcp::transport::streamable_http_server::session::SessionManager for ReapingSessionManager {
    type Error = rmcp::transport::streamable_http_server::session::local::LocalSessionManagerError;
    type Transport = rmcp::transport::streamable_http_server::session::local::SessionTransport;

    async fn create_session(
        &self,
    ) -> Result<
        (
            rmcp::transport::common::server_side_http::SessionId,
            Self::Transport,
        ),
        Self::Error,
    > {
        self.inner.create_session().await
    }

    async fn initialize_session(
        &self,
        id: &rmcp::transport::common::server_side_http::SessionId,
        message: rmcp::model::ClientJsonRpcMessage,
    ) -> Result<rmcp::model::ServerJsonRpcMessage, Self::Error> {
        self.inner.initialize_session(id, message).await
    }

    async fn has_session(
        &self,
        id: &rmcp::transport::common::server_side_http::SessionId,
    ) -> Result<bool, Self::Error> {
        self.inner.has_session(id).await
    }

    async fn close_session(
        &self,
        id: &rmcp::transport::common::server_side_http::SessionId,
    ) -> Result<(), Self::Error> {
        let out = self.inner.close_session(id).await;
        (self.reaper)(id.to_string());
        out
    }

    async fn create_stream(
        &self,
        id: &rmcp::transport::common::server_side_http::SessionId,
        message: rmcp::model::ClientJsonRpcMessage,
    ) -> Result<
        impl futures_util::Stream<Item = rmcp::transport::common::server_side_http::ServerSseMessage>
        + Send
        + 'static,
        Self::Error,
    > {
        self.inner.create_stream(id, message).await
    }

    async fn accept_message(
        &self,
        id: &rmcp::transport::common::server_side_http::SessionId,
        message: rmcp::model::ClientJsonRpcMessage,
    ) -> Result<(), Self::Error> {
        self.inner.accept_message(id, message).await
    }

    async fn create_standalone_stream(
        &self,
        id: &rmcp::transport::common::server_side_http::SessionId,
    ) -> Result<
        impl futures_util::Stream<Item = rmcp::transport::common::server_side_http::ServerSseMessage>
        + Send
        + 'static,
        Self::Error,
    > {
        self.inner.create_standalone_stream(id).await
    }

    async fn resume(
        &self,
        id: &rmcp::transport::common::server_side_http::SessionId,
        last_event_id: String,
    ) -> Result<
        impl futures_util::Stream<Item = rmcp::transport::common::server_side_http::ServerSseMessage>
        + Send
        + 'static,
        Self::Error,
    > {
        self.inner.resume(id, last_event_id).await
    }
}

/// Streamable HTTP service whose session manager reaps owner bindings
/// on [`SessionManager::close_session`](rmcp::transport::streamable_http_server::session::SessionManager::close_session):
/// `on_close` receives the closing session id (spawn cleanup there).
pub fn streamable_service_reaping<R, F>(
    factory: F,
    on_close: Arc<dyn Fn(String) + Send + Sync>,
) -> StreamableHttpService<InboundHandler<R>, ReapingSessionManager>
where
    R: ServerRepo,
    F: Fn() -> Result<InboundHandler<R>, std::io::Error> + Send + Sync + 'static,
{
    StreamableHttpService::new(
        factory,
        Arc::new(ReapingSessionManager::new(on_close)),
        StreamableHttpServerConfig {
            stateful_mode: true,
            sse_keep_alive: Some(Duration::from_secs(15)),
        },
    )
}
