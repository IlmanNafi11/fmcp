//! `fmcp-server`: axum app — admin REST, auth extractors, error mapping, route mounting.

pub mod api_error;
pub mod boot;
#[cfg(feature = "test-fixtures")]
pub mod debug;
#[cfg(feature = "embed-ui")]
pub mod embed;
pub mod handlers;
pub mod middleware;
pub mod state;
pub mod telemetry;

use axum::Router;

pub use state::{AppState, AppStateBuilder};

/// Full admin router; plan 02+ extends this with upstream/virtual routes.
///
/// Route groups are built by the per-domain `*_routes()` functions below and
/// merged here; the layers stay in this function because in axum
/// `Router::layer` only wraps routes present at call time, so a route added
/// after a layer would silently bypass it (/ship B2).
pub fn router(state: AppState) -> Router {
    let router =
        domain_routes().nest_service("/mcp", handlers::mount::inbound_router(state.clone()));
    // Embedded admin UI (plan 04): `/` → `/workspace`, SPA fallback.
    // Compiled out without the feature so dev builds stay UI-free.
    // These routes are added BEFORE the layers below: in axum,
    // `Router::layer` only wraps routes present at call time, so routes
    // added afterwards would silently bypass the guard layers (/ship B2).
    #[cfg(feature = "test-fixtures")]
    let router = router.route("/api/debug/upstreams", axum::routing::get(debug::upstreams));
    #[cfg(feature = "embed-ui")]
    let router = router
        .route("/", axum::routing::get(embed::root))
        .route("/workspace", axum::routing::get(embed::workspace))
        // matchit treats `/workspace/` as a distinct route from `/workspace`
        // and `/workspace/{*path}` needs a non-empty tail; without this the
        // Google callback's default `next="/"` redirect (`/workspace/`) hit
        // the JSON 404 fallback.
        .route("/workspace/", axum::routing::get(embed::workspace))
        .route("/workspace/{*path}", axum::routing::get(embed::workspace));
    security_layers(router, &state)
        .fallback(crate::api_error::api_not_found_fallback)
        .with_state(state)
}

/// Every admin route group, merged. `/mcp` is nested by `router()` because it
/// needs the state, and the layers live there because their ordering against
/// the routes matters.
fn domain_routes() -> Router<AppState> {
    Router::new()
        .merge(health_routes())
        .merge(auth_routes())
        .merge(mcp_server_routes())
        .merge(oauth_routes())
        .merge(catalog_routes())
        .merge(events_routes())
        .merge(dashboard_routes())
        .merge(virtual_key_routes())
        .merge(virtual_mcp_routes())
        .merge(admin_session_routes())
}

/// The cross-cutting layer stack, applied once to the fully built router.
fn security_layers(router: Router<AppState>, state: &AppState) -> Router<AppState> {
    router
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::admin_host_origin_guard,
        ))
        // SEC-03: explicit body cap (mx. MCP JSON-RPC + admin JSON); the
        // axum 2 MiB default is implicit and version-dependent.
        .layer(axum::extract::DefaultBodyLimit::max(1024 * 1024))
        // SEC-05: HSTS on every response (harmless over loopback http;
        // browsers ignore it there, proxies/TLS terminators keep it).
        .layer(tower_http::set_header::SetResponseHeaderLayer::overriding(
            axum::http::HeaderName::from_static("strict-transport-security"),
            axum::http::HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        ))
        // Defense in depth: JSON/MCP responses elsewhere avoid sniffing
        // too. (Embed file responses set the same header themselves.)
        .layer(tower_http::set_header::SetResponseHeaderLayer::overriding(
            axum::http::HeaderName::from_static("x-content-type-options"),
            axum::http::HeaderValue::from_static("nosniff"),
        ))
}

/// `GET /health` — liveness only, no auth.
fn health_routes() -> Router<AppState> {
    Router::new().route("/health", axum::routing::get(handlers::health::health))
}

/// Login, logout and the Google-OAuth sign-in flow.
fn auth_routes() -> Router<AppState> {
    Router::new()
        .route("/api/login", axum::routing::post(handlers::admin::login))
        .route(
            "/api/auth/providers",
            axum::routing::get(handlers::auth_google::providers),
        )
        .route(
            "/api/auth/google/start",
            axum::routing::get(handlers::auth_google::start),
        )
        .route(
            "/api/auth/google/callback",
            axum::routing::get(handlers::auth_google::callback),
        )
        .route(
            "/api/password-reset/request",
            axum::routing::post(handlers::password_reset::request),
        )
        .route(
            "/api/password-reset/confirm",
            axum::routing::post(handlers::password_reset::confirm),
        )
}

/// The signed-in admin's own session: `me` and `logout`.
fn admin_session_routes() -> Router<AppState> {
    Router::new()
        .route("/api/me", axum::routing::get(handlers::admin::me))
        .route("/api/logout", axum::routing::post(handlers::admin::logout))
}

/// Managed upstream MCP servers: CRUD, probe, tools, icons and disconnect.
fn mcp_server_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/mcp-servers",
            axum::routing::get(handlers::mcp_servers::list).post(handlers::mcp_servers::create),
        )
        .route(
            "/api/mcp-servers/command-status",
            axum::routing::post(handlers::mcp_servers::command_status),
        )
        .route(
            "/api/mcp-servers/{id}",
            axum::routing::get(handlers::mcp_servers::get)
                .put(handlers::mcp_servers::update)
                .delete(handlers::mcp_servers::delete),
        )
        .route(
            "/api/mcp-servers/{id}/test",
            axum::routing::post(handlers::mcp_servers::test_connection),
        )
        .route(
            "/api/mcp-servers/{id}/disconnect",
            axum::routing::post(handlers::mcp_servers::disconnect),
        )
        .route(
            "/api/mcp-servers/{id}/accounts",
            axum::routing::get(handlers::mcp_servers::accounts::list)
                .post(handlers::mcp_servers::accounts::create),
        )
        .route(
            "/api/mcp-servers/{id}/accounts/{account_id}",
            axum::routing::get(handlers::mcp_servers::accounts::get)
                .put(handlers::mcp_servers::accounts::update)
                .delete(handlers::mcp_servers::accounts::delete),
        )
        .route(
            "/api/mcp-servers/{id}/tools",
            axum::routing::get(handlers::mcp_servers::tools),
        )
        .route(
            "/api/mcp-servers/{id}/icon",
            axum::routing::get(handlers::mcp_servers::icon),
        )
        .route(
            "/api/mcp-servers/by-slug/{slug}",
            axum::routing::put(handlers::mcp_servers::update_by_slug),
        )
}

/// Upstream OAuth: authorize, callback and paste-completion.
fn oauth_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/mcp-servers/{id}/oauth/authorize",
            axum::routing::post(handlers::mcp_servers::oauth_authorize),
        )
        .route(
            "/api/mcp-servers/{id}/accounts/{account_id}/oauth/authorize",
            axum::routing::post(handlers::mcp_servers::oauth_authorize_account),
        )
        .route(
            "/api/oauth/callback",
            axum::routing::get(handlers::mcp_servers::oauth_callback),
        )
        .route(
            "/api/oauth/complete",
            axum::routing::post(handlers::mcp_servers::oauth_complete),
        )
}

/// The catalog of installable servers.
fn catalog_routes() -> Router<AppState> {
    Router::new().route("/api/catalog", axum::routing::get(handlers::catalog::list))
}

/// The event feed.
fn events_routes() -> Router<AppState> {
    Router::new().route("/api/events", axum::routing::get(handlers::events::list))
}

/// Dashboard aggregates.
fn dashboard_routes() -> Router<AppState> {
    Router::new().route(
        "/api/dashboard/summary",
        axum::routing::get(handlers::dashboard::summary),
    )
}

/// Virtual keys: CRUD, one-time view and rotate.
fn virtual_key_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/virtual-keys",
            axum::routing::get(handlers::virtual_keys::list).post(handlers::virtual_keys::create),
        )
        .route(
            "/api/virtual-keys/{id}",
            axum::routing::get(handlers::virtual_keys::get)
                .put(handlers::virtual_keys::update)
                .delete(handlers::virtual_keys::revoke),
        )
        .route(
            "/api/virtual-keys/{id}/view",
            axum::routing::get(handlers::virtual_keys::view),
        )
        .route(
            "/api/virtual-keys/{id}/rotate",
            axum::routing::post(handlers::virtual_keys::rotate),
        )
}

/// Virtual MCP groups: CRUD, tool set, detail view and preview.
fn virtual_mcp_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/virtual-mcp",
            axum::routing::get(handlers::virtual_mcp::list).post(handlers::virtual_mcp::create),
        )
        .route(
            "/api/virtual-mcp/{id}",
            axum::routing::get(handlers::virtual_mcp::get)
                .put(handlers::virtual_mcp::update)
                .delete(handlers::virtual_mcp::delete),
        )
        .route(
            "/api/virtual-mcp/{id}/tools",
            axum::routing::put(handlers::virtual_mcp::set_tools),
        )
        .route(
            "/api/virtual-mcp/{id}/view",
            axum::routing::get(handlers::virtual_mcp::view_detail),
        )
        .route(
            "/api/virtual-mcp/{id}/preview-tools",
            axum::routing::get(handlers::virtual_mcp::preview_tools),
        )
}
