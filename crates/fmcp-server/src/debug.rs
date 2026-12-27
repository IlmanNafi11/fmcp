//! Verify-harness seam (`test-fixtures` feature): the observable runtime
//! state the leak drives assert on. Admin-authenticated like every other
//! `/api` route, and compiled out of the default build (plan K3).

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use crate::api_error::ApiError;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct UpstreamDebug {
    /// Size of the pooled static-auth client cache.
    pub clients: usize,
    pub servers: Vec<ServerDebug>,
}

#[derive(Debug, Serialize)]
pub struct ServerDebug {
    pub id: String,
    pub slug: String,
    /// Registered layer-2 (inbound session × server) tokens.
    pub sessions: usize,
    /// `<data_dir>/stdio-homes/<id>` exists (managed stdio home).
    pub stdio_home: bool,
}

/// `GET /api/debug/upstreams`
pub async fn upstreams(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<UpstreamDebug>, ApiError> {
    let records = state.mcp_servers_repo().list().await?;
    let servers = records
        .into_iter()
        .map(|rec| {
            let (sessions, stdio_home) = state.upstreams.debug_server_state(&rec.id);
            ServerDebug {
                id: rec.id,
                slug: rec.slug,
                sessions,
                stdio_home,
            }
        })
        .collect();
    Ok(Json(UpstreamDebug {
        clients: state.upstreams.debug_client_count(),
        servers,
    }))
}
