//! REST handlers for the built-in catalog (`/api/catalog`).
//!
//! The catalog view serves the static [`fmcp_store::catalog::CATALOG`]
//! entries plus `configured`, read from the slug registry: true when an MCP
//! server or virtual MCP currently owns that slug. Nothing here writes.

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use fmcp_store::catalog::{CatalogReader, endpoint_label};

use crate::api_error::ApiError;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

/// Catalog entry + registry presence flag.
#[derive(Debug, Serialize)]
pub struct CatalogView {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub transport: fmcp_mcp::types::Transport,
    pub url: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub auth_mode: fmcp_mcp::types::AuthMode,
    /// Card group (`code | docs | design | issues | search`).
    pub category: &'static str,
    /// Display string for the implemented auth mode, never a value.
    pub auth_detail: &'static str,
    /// Card endpoint line: URL, or `command args` for STDIO entries.
    pub endpoint: String,
    pub doc_url: String,
    /// `null` when the entry was never probe-verified (ship#2 B4:
    /// Trello's discovery was 503, so no stamp is claimed — the UI
    /// must not render a bare "Verified " for it).
    pub verified_at: Option<String>,
    /// An MCP server or virtual MCP currently owns this slug.
    pub configured: bool,
}

/// `GET /api/catalog` — every built-in entry with its `configured` flag.
pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<Vec<CatalogView>>, ApiError> {
    let claimed = CatalogReader::new(state.store.pool().clone())
        .claimed_slugs()
        .await?;
    let mut views = Vec::with_capacity(fmcp_store::catalog::CATALOG.len());
    for entry in fmcp_store::catalog::CATALOG {
        let configured = claimed.contains(entry.slug);
        views.push(CatalogView {
            slug: entry.slug.to_owned(),
            name: entry.name.to_owned(),
            description: entry.description.to_owned(),
            transport: entry.transport,
            url: entry.url.map(str::to_owned),
            command: entry.command.map(str::to_owned),
            args: entry.args.iter().map(|s| (*s).to_owned()).collect(),
            auth_mode: entry.auth_mode,
            category: entry.category,
            auth_detail: entry.auth_detail,
            endpoint: endpoint_label(entry),
            doc_url: entry.doc_url.to_owned(),
            verified_at: entry.verified_at_opt(),
            configured,
        });
    }
    Ok(Json(views))
}
