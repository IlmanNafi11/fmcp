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
use axum::extract::{Extension, FromRequestParts, Path, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use fmcp_auth::virtual_key::AuthenticatedKey;
use fmcp_core::events::{
    EndpointKind, EventLevel, EventOutcome, GatewayContext, GatewaySink, NewEvent,
};
use fmcp_core::grants::{
    GrantMode as CoreMode, GrantTarget as CoreTarget, ResolvedGrant, ResolvedVmcpRule,
};
use fmcp_mcp::inbound::{
    InboundDeps, InboundHandler, ResolvedScope, SlugScopeTarget, SseInbound, SseInboundDeps,
    streamable_service_reaping,
};
use fmcp_store::slug_registry::TargetKind as StoreKind;
use fmcp_store::r#virtual::{GrantTarget as StoreTarget, VmcpToolRule};
use fmcp_store::{SlugRegistryRepo, VirtualRepo};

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
            server_id: g.server_id,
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
            if let Some(vmcp) = repo.get_vmcp(vmcp_id).await?
                && vmcp.enabled
            {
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

/// Emit the one `warn` gateway row for a post-auth `403 forbidden`
/// (contracts §25). An unresolved slug route uses the `server` endpoint
/// kind with no target id, which keeps the gateway-row endpoint non-null
/// and lands in the `gateway` source bucket.
fn emit_rejection(
    state: &AppState,
    key: &AuthenticatedKey,
    endpoint: EndpointKind,
    server_id: Option<String>,
    vmcp_id: Option<String>,
    started: std::time::Instant,
) {
    let ctx = GatewayContext {
        endpoint,
        server_id,
        vmcp_id,
        key_id: key.key_id.clone(),
        key_display_id: key.display_id.clone(),
    };
    let elapsed = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
    state.telemetry.emit(NewEvent::gateway(
        &ctx,
        EventLevel::Warn,
        elapsed,
        EventOutcome::Error,
        "request rejected: forbidden",
    ));
}

/// DNS-rebinding guard delegating to the shared
/// [`crate::middleware::host_str_allowed`] allowlist (single definition,
/// also used by the admin-API Host/Origin guard). A missing `Host` is
/// rejected here (inbound MCP always arrives over HTTP with one).
fn host_allowed(state: &AppState, req: &Request) -> bool {
    let Some(host) = req.headers().get(axum::http::header::HOST) else {
        return false;
    };
    let Ok(host) = host.to_str() else {
        return false;
    };
    crate::middleware::host_str_allowed(
        state.cfg.http_listen.ip(),
        host,
        &state.cfg.trusted_host_allowlist(),
    )
}

/// Request `Parts` carrying only the headers, for the
/// `AuthedVirtualKey` extractor (which reads headers only).
fn auth_parts(req: &Request) -> axum::http::request::Parts {
    let mut parts = axum::http::Request::builder()
        .body(axum::body::Body::empty())
        .expect("static empty request")
        .into_parts()
        .0;
    parts.headers = req.headers().clone();
    parts
}

async fn union_middleware(
    State(state): State<AppState>,
    Extension(owners): Extension<OwnerBinder>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if !host_allowed(&state, &req) {
        return Err(forbidden());
    }
    let mut parts = auth_parts(&req);
    let key = AuthedVirtualKey::from_request_parts(&mut parts, &state).await?;
    let authenticated = key.0;
    let rules = union_rules(&state, &authenticated).await?;
    let key_id = authenticated.key_id.clone();
    req.extensions_mut()
        .insert(fmcp_mcp::inbound::sse::SessionOwnerKey(key_id.clone()));
    req.extensions_mut().insert(ResolvedScope::Union {
        grants: core_grants(authenticated.grants.clone()),
        rules,
    });
    req.extensions_mut().insert(GatewayContext {
        endpoint: EndpointKind::Union,
        server_id: None,
        vmcp_id: None,
        key_id: key_id.clone(),
        key_display_id: authenticated.display_id.clone(),
    });
    let resp = next.run(req).await;
    if let Some(sid) = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        owners.bind(sid, &key_id).await;
    }
    Ok(resp)
}

/// Both SSE transports' owner binders, delivered to the auth
/// middlewares as an `Extension` layer (see `inbound_router`).
/// `SseInbound` is not `Clone`, so the binder holds `Arc`s sharing
/// the same owner maps as the routed transports.
///
/// `bind` deliberately writes to BOTH binders (union + slug maps are
/// disjoint): a session created on either transport must be owned in
/// the map its owner-check will consult. Do not "optimize" this to one.
#[derive(Clone)]
pub struct OwnerBinder {
    union: Arc<SseInbound<fmcp_store::McpServersRepo>>,
    slug: Arc<SseInbound<fmcp_store::McpServersRepo>>,
}

impl OwnerBinder {
    async fn bind(&self, session_id: &str, key_id: &str) {
        self.union.bind_session_owner(session_id, key_id).await;
        self.slug.bind_session_owner(session_id, key_id).await;
    }

    async fn owner_of(&self, session_id: &str) -> Option<String> {
        if let Some(owner) = self.union.session_owner(session_id).await {
            return Some(owner);
        }
        self.slug.session_owner(session_id).await
    }

    /// Drop both bindings (session ended on either transport).
    async fn unbind(&self, session_id: &str) {
        self.union.unbind_session_owner(session_id).await;
        self.slug.unbind_session_owner(session_id).await;
    }
}

/// Streamable session-owner enforcement, fail-closed. Runs inside the
/// auth middleware (which inserted `SessionOwnerKey`): any request that
/// carries an `mcp-session-id` names a running session, so a recorded
/// owner must exist and must equal the caller. Requests without the
/// header are session-creating (initialize) — the auth middleware binds
/// the owner from the response header right after this check would
/// have run, which is the single point where a session has no owner yet.
async fn streamable_owner_check(
    Extension(owners): Extension<OwnerBinder>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let Some(session_id) = req
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
    else {
        return Ok(next.run(req).await);
    };
    let caller = req
        .extensions()
        .get::<fmcp_mcp::inbound::sse::SessionOwnerKey>()
        .map(|k| k.0.clone());
    let owned = match (&caller, owners.owner_of(&session_id).await) {
        (Some(caller), Some(owner)) => &owner == caller,
        _ => false,
    };
    if !owned {
        return Err(forbidden());
    }
    Ok(next.run(req).await)
}

/// Per-slug middleware: authenticate, resolve the slug through the
/// registry (the single authority for `/mcp/{slug}`), require the key's
/// grant for exactly that target, then narrow the scope to it.
///
/// An unknown slug and an ungranted one answer the same generic 403, so
/// the endpoint never reveals which slugs exist.
async fn slug_middleware(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Extension(owners): Extension<OwnerBinder>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let started = std::time::Instant::now();
    if !host_allowed(&state, &req) {
        return Err(forbidden());
    }
    let mut parts = auth_parts(&req);
    let key = AuthedVirtualKey::from_request_parts(&mut parts, &state).await?;
    let authenticated = key.0;
    let registry = SlugRegistryRepo::new(state.store.pool().clone());
    let Some(target) = registry.resolve_slug(&slug).await? else {
        emit_rejection(
            &state,
            &authenticated,
            EndpointKind::Server,
            None,
            None,
            started,
        );
        return Err(forbidden());
    };
    let repo = vrepo(&state);
    let (scope_target, rules) = match target.kind {
        // A server slug needs the key's direct grant for that server and
        // serves only its own tools.
        StoreKind::Server => {
            let granted = authenticated
                .grants
                .iter()
                .any(|g| matches!(&g.target, StoreTarget::Server(id) if *id == target.id));
            if !granted {
                emit_rejection(
                    &state,
                    &authenticated,
                    EndpointKind::Server,
                    Some(target.id),
                    None,
                    started,
                );
                return Err(forbidden());
            }
            (SlugScopeTarget::Server(target.id), Vec::new())
        }
        // A VMCP slug needs the key's grant for that VMCP and an enabled
        // VMCP; a disabled VMCP answers the same generic 403 as an unknown
        // slug (ADR-006). The VMCP's own rules then narrow which member
        // tools it composes.
        StoreKind::Vmcp => {
            let granted = authenticated
                .grants
                .iter()
                .any(|g| matches!(&g.target, StoreTarget::Vmcp(id) if *id == target.id));
            let Some(vmcp) = repo.get_vmcp(&target.id).await? else {
                emit_rejection(
                    &state,
                    &authenticated,
                    EndpointKind::Vmcp,
                    None,
                    Some(target.id),
                    started,
                );
                return Err(forbidden());
            };
            if !granted || !vmcp.enabled {
                emit_rejection(
                    &state,
                    &authenticated,
                    EndpointKind::Vmcp,
                    None,
                    Some(vmcp.id.clone()),
                    started,
                );
                return Err(forbidden());
            }
            let rules = repo.tools_for_vmcp(&vmcp.id).await?;
            (
                SlugScopeTarget::Vmcp(vmcp.id.clone()),
                core_rules(&vmcp.id, &vmcp.slug, rules),
            )
        }
    };
    let key_id = authenticated.key_id.clone();
    let (ctx_endpoint, ctx_server_id, ctx_vmcp_id) = match &scope_target {
        SlugScopeTarget::Server(id) => (EndpointKind::Server, Some(id.clone()), None),
        SlugScopeTarget::Vmcp(id) => (EndpointKind::Vmcp, None, Some(id.clone())),
    };
    req.extensions_mut()
        .insert(fmcp_mcp::inbound::sse::SessionOwnerKey(key_id.clone()));
    req.extensions_mut().insert(ResolvedScope::Slug {
        target: scope_target,
        grants: core_grants(authenticated.grants.clone()),
        rules,
    });
    req.extensions_mut().insert(GatewayContext {
        endpoint: ctx_endpoint,
        server_id: ctx_server_id,
        vmcp_id: ctx_vmcp_id,
        key_id: key_id.clone(),
        key_display_id: authenticated.display_id.clone(),
    });
    let resp = next.run(req).await;
    if let Some(sid) = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        owners.bind(sid, &key_id).await;
    }
    Ok(resp)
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
        gateway_sink: Arc::clone(&state.telemetry) as Arc<dyn GatewaySink>,
    }
}

/// Inbound router (mount at `/mcp`):
/// - `ANY /mcp` union streamable; `GET /mcp/sse`, `POST /mcp/messages`
/// - `ANY /mcp/{slug}` per-slug streamable; `GET /mcp/{slug}/sse`,
///   `POST /mcp/{slug}/messages`
pub fn inbound_router(state: AppState, sessions_active: SessionsActive) -> Router {
    let deps = Arc::new(factory_deps(&state, sessions_active.clone()));

    // Owner check (below) wraps each streamable service. Layer order per
    // request: Extension(OwnerBinder) → auth middleware (inserts
    // SessionOwnerKey) → owner check → streamable handler. The auth
    // middleware therefore always runs first and its extensions are
    let empty_scope = || ResolvedScope::Union {
        grants: Vec::new(),
        rules: Vec::new(),
    };
    let sse_union = SseInbound::new(
        SseInboundDeps {
            upstreams: state.upstreams.clone(),
            scope: empty_scope(),
            sessions_active: sessions_active.clone(),
            gateway_sink: Arc::clone(&state.telemetry) as Arc<dyn GatewaySink>,
        },
        "/mcp",
    );
    let sse_slug = SseInbound::new(
        SseInboundDeps {
            upstreams: state.upstreams.clone(),
            scope: empty_scope(),
            sessions_active: sessions_active.clone(),
            gateway_sink: Arc::clone(&state.telemetry) as Arc<dyn GatewaySink>,
        },
        "/mcp/{slug}",
    );
    let owners = OwnerBinder {
        union: Arc::new(sse_union),
        slug: Arc::new(sse_slug),
    };
    // Streamable sessions now reap their owner binding on close
    // (DELETE or transport error both funnel through
    // `close_session`); without this the maps grew without bound on
    // a long-lived process. The reaper is sync, so spawn the async
    // unbind.
    let reaper_for = |owners: &OwnerBinder| -> Arc<dyn Fn(String) + Send + Sync> {
        let owners = owners.clone();
        Arc::new(move |session_id: String| {
            let owners = owners.clone();
            tokio::spawn(async move {
                owners.unbind(&session_id).await;
            });
        })
    };
    let union_streamable = {
        let d = deps.clone();
        streamable_service_reaping(
            move || Ok(InboundHandler::new((*d).clone())),
            reaper_for(&owners),
        )
    };
    let slug_streamable = {
        let d = deps.clone();
        streamable_service_reaping(
            move || Ok(InboundHandler::new((*d).clone())),
            reaper_for(&owners),
        )
    };

    // Union sub-router owns `/` streamable + its SSE pair; slug
    // sub-router owns `/{slug}` streamable + its SSE pair. Each carries
    // only its own auth middleware, so union requests never hit the
    // slug grant check (and vice versa). Streamable services are nested
    // so the mounted prefix strips cleanly. An outer `Extension` layer
    // delivers the `OwnerBinder` (request extension) to the auth
    // middlewares, which bind `Mcp-Session-Id` -> key id after `next.run`.
    // Layer order: `Extension` is outermost (runs first), then the
    // per-sub-router auth middleware.
    let union_streamable = Router::new()
        .route_service("/", union_streamable)
        .layer(axum::middleware::from_fn(streamable_owner_check));
    let slug_streamable = Router::new()
        .route_service("/{slug}", slug_streamable)
        .layer(axum::middleware::from_fn(streamable_owner_check));
    let union = union_streamable.merge(owners.union.routes_at("")).layer(
        axum::middleware::from_fn_with_state(state.clone(), union_middleware),
    );
    let slug = slug_streamable
        .merge(owners.slug.routes_at("/{slug}"))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            slug_middleware,
        ));

    union.merge(slug).layer(Extension(owners))
}

/// Sessions counter shared by one inbound router instance.
pub fn new_sessions_active() -> SessionsActive {
    Arc::new(AtomicUsize::new(0))
}
