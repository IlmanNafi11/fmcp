//! Inbound MCP mounting (plan 03 T17).
//!
//! Middleware authenticates the virtual key (401 `invalid_api_key` on any
//! failure) and, for per-slug routes, checks the key grants that VMCP
//! (403 `ApiError` otherwise); the resolved scope travels in request
//! extensions into the rmcp transport's `RequestContext.extensions`
//! (the streamable service inserts the full request `Parts`, extensions
//! included). Union routes additionally load rules for every granted
//! VMCP so the matcher can compose union views.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::Router;
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use fmcp_auth::virtual_key::AuthenticatedKey;
use fmcp_core::grants::{
    GrantMode as CoreMode, GrantTarget as CoreTarget, ResolvedGrant, ResolvedVmcpRule,
};
use fmcp_mcp::inbound::{
    InboundDeps, InboundHandler, ResolvedScope, SseInbound, SseInboundDeps, streamable_service,
};
use fmcp_store::VirtualRepo;
use fmcp_store::r#virtual::{GrantTarget as StoreTarget, VmcpToolRule};

use crate::api_error::ApiError;
use crate::middleware::AuthedVirtualKey;
use crate::state::AppState;

/// Shared `sessions_active` counter for inbound sessions.
pub type SessionsActive = Arc<AtomicUsize>;

fn vrepo(state: &AppState) -> VirtualRepo {
    VirtualRepo::new(state.store.pool().clone())
}

fn core_grants(grants: Vec<fmcp_store::r#virtual::Grant>) -> Vec<ResolvedGrant> {
    grants
        .into_iter()
        .map(|g| ResolvedGrant {
            target: match g.target {
                StoreTarget::Server(id) => CoreTarget::Server(id),
                StoreTarget::Vmcp(id) => CoreTarget::Vmcp(id),
            },
            tool_pattern: g.tool_pattern,
            mode: match g.mode {
                fmcp_store::r#virtual::GrantMode::All => CoreMode::All,
                fmcp_store::r#virtual::GrantMode::Include => CoreMode::Include,
                fmcp_store::r#virtual::GrantMode::Exclude => CoreMode::Exclude,
            },
        })
        .collect()
}

fn core_rules(vmcp_id: &str, vmcp_slug: &str, rules: Vec<VmcpToolRule>) -> Vec<ResolvedVmcpRule> {
    rules
        .into_iter()
        .map(|r| ResolvedVmcpRule {
            vmcp_id: vmcp_id.to_owned(),
            vmcp_slug: vmcp_slug.to_owned(),
            server_id: r.server_id,
            tool_pattern: Some(r.tool_pattern),
            mode: match r.mode {
                fmcp_store::r#virtual::RuleMode::Include => CoreMode::Include,
                fmcp_store::r#virtual::RuleMode::Exclude => CoreMode::Exclude,
            },
        })
        .collect()
}

/// Rules for every VMCP the key grants (union view composition).
async fn union_rules(
    state: &AppState,
    key: &AuthenticatedKey,
) -> Result<Vec<ResolvedVmcpRule>, ApiError> {
    let repo = vrepo(state);
    let mut out: Vec<ResolvedVmcpRule> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for g in &key.grants {
        if let StoreTarget::Vmcp(vmcp_id) = &g.target {
            if seen.contains(vmcp_id) {
                continue;
            }
            seen.push(vmcp_id.clone());
            if let Some(vmcp) = repo.get_vmcp(vmcp_id).await? {
                let rules = repo.tools_for_vmcp(vmcp_id).await?;
                out.extend(core_rules(&vmcp.id, &vmcp.slug, rules));
            }
        }
    }
    Ok(out)
}

fn forbidden() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "forbidden", "Forbidden.")
}

/// Union middleware: authenticate + resolve union scope into extensions.
/// DNS-rebinding guard for the MCP inbound surface (RUSTSEC-2026-0189
/// mitigation for the pinned `rmcp 0.9.1`, whose fixed 1.4.0 host check
/// cannot be adopted without dropping the V1 legacy-SSE/sampling surface).
/// Mirrors that fix's default: only loopback hostnames/IPs and the
/// configured listen IP are accepted (any port) — a rebound public
/// hostname resolving to loopback is rejected before virtual-key auth.
/// When the listener is unspecified (`0.0.0.0`/`::`, e.g. Docker) any
/// IP-literal `Host` is accepted (container-IP access) while DNS names
/// stay rejected; front such deployments with a validating proxy.
fn host_allowed(state: &AppState, req: &Request) -> bool {
    let Some(host) = req.headers().get(axum::http::header::HOST) else {
        return false;
    };
    let Ok(host) = host.to_str() else {
        return false;
    };
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    // Strip `:port` (bracketed IPv6 keeps its brackets handled below).
    let bare: &str = match host.rfind(']') {
        Some(end) => &host[..=end],
        None => host.split(':').next().unwrap_or(&host),
    };
    let listen_ip = state.cfg.http_listen.ip();
    if bare == "localhost" || bare == "127.0.0.1" || bare == "[::1]" || bare == "::1" {
        return true;
    }
    if listen_ip.is_unspecified() {
        return bare.parse::<std::net::IpAddr>().is_ok() || bare.starts_with('[');
    }
    bare == listen_ip.to_string() || bare == format!("[{listen_ip}]")
}
async fn union_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if !host_allowed(&state, &req) {
        return Err(forbidden());
    }
    let mut parts = axum::http::Request::builder()
        .body(axum::body::Body::empty())
        .unwrap()
        .into_parts()
        .0;
    parts.headers = req.headers().clone();
    let key = AuthedVirtualKey::from_request_parts(&mut parts, &state).await?;
    let authenticated = key.0;
    let rules = union_rules(&state, &authenticated).await?;
    req.extensions_mut().insert(ResolvedScope::Union {
        grants: core_grants(authenticated.grants.clone()),
        rules,
    });
    Ok(next.run(req).await)
}

/// Per-slug middleware: authenticate + grant check + resolve slug scope.
async fn slug_middleware(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if !host_allowed(&state, &req) {
        return Err(forbidden());
    }
    let mut parts = axum::http::Request::builder()
        .body(axum::body::Body::empty())
        .unwrap()
        .into_parts()
        .0;
    parts.headers = req.headers().clone();
    let key = AuthedVirtualKey::from_request_parts(&mut parts, &state).await?;
    let authenticated = key.0;
    let repo = vrepo(&state);
    let Some(vmcp) = repo.get_vmcp_by_slug(&slug).await? else {
        return Err(forbidden());
    };
    let granted = authenticated
        .grants
        .iter()
        .any(|g| matches!(&g.target, StoreTarget::Vmcp(id) if *id == vmcp.id));
    if !granted {
        return Err(forbidden());
    }
    let rules = repo.tools_for_vmcp(&vmcp.id).await?;
    req.extensions_mut().insert(ResolvedScope::Slug {
        grants: core_grants(authenticated.grants.clone()),
        rules: core_rules(&vmcp.id, &vmcp.slug, rules),
    });
    Ok(next.run(req).await)
}

/// Static deps for factory-built handlers: empty scope (the real scope
/// arrives via extensions at initialize). Manager + counter are shared.
fn factory_deps(
    state: &AppState,
    sessions_active: SessionsActive,
) -> InboundDeps<fmcp_store::McpServersRepo> {
    InboundDeps {
        upstreams: state.upstreams.clone(),
        grants: Vec::new(),
        vmcp_rules: Vec::new(),
        scope: ResolvedScope::Union {
            grants: Vec::new(),
            rules: Vec::new(),
        },
        sessions_active: Some(sessions_active),
        slug: None,
    }
}

/// Inbound router (mount at `/mcp`):
/// - `ANY /mcp` union streamable; `GET /mcp/sse`, `POST /mcp/messages`
/// - `ANY /mcp/{slug}` per-slug streamable; `GET /mcp/{slug}/sse`,
///   `POST /mcp/{slug}/messages`
pub fn inbound_router(state: AppState, sessions_active: SessionsActive) -> Router {
    let deps = Arc::new(factory_deps(&state, sessions_active.clone()));

    let union_streamable = {
        let d = deps.clone();
        streamable_service(move || Ok(InboundHandler::new((*d).clone())))
    };
    let slug_streamable = {
        let d = deps.clone();
        streamable_service(move || Ok(InboundHandler::new((*d).clone())))
    };

    let empty_scope = || ResolvedScope::Union {
        grants: Vec::new(),
        rules: Vec::new(),
    };
    let sse_union = SseInbound::new(
        SseInboundDeps {
            upstreams: state.upstreams.clone(),
            scope: empty_scope(),
            sessions_active: sessions_active.clone(),
        },
        "/mcp",
    );
    let sse_slug = SseInbound::new(
        SseInboundDeps {
            upstreams: state.upstreams.clone(),
            scope: empty_scope(),
            sessions_active: sessions_active.clone(),
        },
        "/mcp/{slug}",
    );

    // Union sub-router owns `/` streamable + its SSE pair; slug
    // sub-router owns `/{slug}` streamable + its SSE pair. Each carries
    // only its own auth middleware, so union requests never hit the
    // slug grant check (and vice versa). Streamable services are nested
    // so the mounted prefix strips cleanly.
    let union = Router::new()
        .route_service("/", union_streamable)
        .merge(sse_union.routes_at(""))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            union_middleware,
        ));
    let slug = Router::new()
        .route_service("/{slug}", slug_streamable)
        .merge(sse_slug.routes_at("/{slug}"))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            slug_middleware,
        ));

    union.merge(slug)
}

/// Sessions counter shared by one inbound router instance.
pub fn new_sessions_active() -> SessionsActive {
    Arc::new(AtomicUsize::new(0))
}
