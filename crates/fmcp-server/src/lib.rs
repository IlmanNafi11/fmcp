//! `fmcp-server`: axum app — admin REST, auth extractors, error mapping, route mounting.

pub mod api_error;
pub mod boot;
pub mod handlers;
pub mod middleware;
pub mod state;

use axum::Router;

pub use state::{AppState, AppStateBuilder};

/// Full admin router; plan 02+ extends this with upstream/virtual routes.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", axum::routing::get(handlers::health::health))
        .route("/api/login", axum::routing::post(handlers::admin::login))
        .route(
            "/api/mcp-servers",
            axum::routing::get(handlers::mcp_servers::list).post(handlers::mcp_servers::create),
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
            "/api/mcp-servers/{id}/tools",
            axum::routing::get(handlers::mcp_servers::tools),
        )
        .route(
            "/api/mcp-servers/{id}/oauth/authorize",
            axum::routing::post(handlers::mcp_servers::oauth_authorize),
        )
        .route(
            "/api/mcp-servers/{id}/oauth/callback",
            axum::routing::get(handlers::mcp_servers::oauth_callback),
        )
        .route(
            "/api/mcp-servers/by-slug/{slug}",
            axum::routing::put(handlers::mcp_servers::update_by_slug),
        )
        .route("/api/catalog", axum::routing::get(handlers::catalog::list))
        .route("/api/me", axum::routing::get(handlers::admin::me))
        .route("/api/logout", axum::routing::post(handlers::admin::logout))
        .with_state(state)
}
