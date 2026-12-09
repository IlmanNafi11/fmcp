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
        .route("/api/logout", axum::routing::post(handlers::admin::logout))
        .route("/api/me", axum::routing::get(handlers::admin::me))
        .with_state(state)
}
