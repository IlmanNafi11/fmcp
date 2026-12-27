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
pub fn router(state: AppState) -> Router {
    let router = Router::new()
        .route("/health", axum::routing::get(handlers::health::health))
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
            "/api/mcp-servers/{id}/tools",
            axum::routing::get(handlers::mcp_servers::tools),
        )
        .route(
            "/api/mcp-servers/{id}/icon",
            axum::routing::get(handlers::mcp_servers::icon),
        )
        .route(
            "/api/mcp-servers/{id}/oauth/authorize",
            axum::routing::post(handlers::mcp_servers::oauth_authorize),
        )
        .route(
            "/api/oauth/callback",
            axum::routing::get(handlers::mcp_servers::oauth_callback),
        )
        .route(
            "/api/oauth/complete",
            axum::routing::post(handlers::mcp_servers::oauth_complete),
        )
        .route(
            "/api/mcp-servers/by-slug/{slug}",
            axum::routing::put(handlers::mcp_servers::update_by_slug),
        )
        .route("/api/catalog", axum::routing::get(handlers::catalog::list))
        .route("/api/events", axum::routing::get(handlers::events::list))
        .route(
            "/api/dashboard/summary",
            axum::routing::get(handlers::dashboard::summary),
        )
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
        .route("/api/me", axum::routing::get(handlers::admin::me))
        .route("/api/logout", axum::routing::post(handlers::admin::logout))
        .nest_service(
            "/mcp",
            handlers::mount::inbound_router(state.clone(), handlers::mount::new_sessions_active()),
        );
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
        .route("/workspace/{*path}", axum::routing::get(embed::workspace));
    let router = router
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
        .fallback(crate::api_error::api_not_found_fallback);
    router.with_state(state)
}
