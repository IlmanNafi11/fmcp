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

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use fmcp_core::grants::{ResolvedGrant, ResolvedVmcpRule};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};

use crate::manager::{ServerRepo, UpstreamManager};

pub use handler::InboundHandler;
pub use sse::{SessionOwnerKey, SseInbound, SseInboundDeps};

/// Per-session visibility scope, resolved by the caller.
#[derive(Debug, Clone)]
pub enum ResolvedScope {
    /// `tools/list` = union of the key's direct server grants and its
    /// granted VMCP views. `rules` covers every granted VMCP.
    Union {
        grants: Vec<ResolvedGrant>,
        rules: Vec<ResolvedVmcpRule>,
    },
    /// Per-slug endpoint: the VMCP's rules narrowed by the key's grants
    /// for that VMCP. The key is guaranteed granted (caller 403s otherwise).
    Slug {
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

    pub fn is_slug(&self) -> bool {
        matches!(self, ResolvedScope::Slug { .. })
    }
}

/// Dependencies shared by every inbound session handler.
pub struct InboundDeps<R: ServerRepo> {
    pub upstreams: Arc<UpstreamManager<R>>,
    pub grants: Vec<ResolvedGrant>,
    pub vmcp_rules: Vec<ResolvedVmcpRule>,
    pub scope: ResolvedScope,
    pub sessions_active: Option<Arc<AtomicUsize>>,
    pub slug: Option<String>,
}

impl<R: ServerRepo> Clone for InboundDeps<R> {
    fn clone(&self) -> Self {
        Self {
            upstreams: self.upstreams.clone(),
            grants: self.grants.clone(),
            vmcp_rules: self.vmcp_rules.clone(),
            scope: self.scope.clone(),
            sessions_active: self.sessions_active.clone(),
            slug: self.slug.clone(),
        }
    }
}

/// Streamable HTTP service for one scope: stateful, 15 s keep-alive.
/// `factory` must build a fresh [`InboundHandler`] per session.
pub fn streamable_service<R, F>(
    factory: F,
) -> StreamableHttpService<InboundHandler<R>, LocalSessionManager>
where
    R: ServerRepo,
    F: Fn() -> Result<InboundHandler<R>, std::io::Error> + Send + Sync + 'static,
{
    StreamableHttpService::new(
        factory,
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig {
            stateful_mode: true,
            sse_keep_alive: Some(Duration::from_secs(15)),
        },
    )
}
