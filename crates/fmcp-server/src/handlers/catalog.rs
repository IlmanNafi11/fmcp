//! REST handlers for the built-in catalog (`/api/catalog`).
//!
//! The catalog view joins the static [`fmcp_store::catalog::CATALOG`] entries
//! with registry presence: `configured: true` when a record with that slug
//! exists (enabled or disabled — a disabled row is still admin-configured).

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use fmcp_store::catalog::CatalogSeeder;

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
    pub doc_url: String,
    pub verified_at: String,
    /// A registry record with this slug exists (enabled or disabled).
    pub configured: bool,
}

/// `GET /api/catalog` — every built-in entry with its `configured` flag.
pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<Vec<CatalogView>>, ApiError> {
    let seeder = CatalogSeeder::new(state.store.pool().clone(), state.crypto.clone());
    let mut views = Vec::with_capacity(fmcp_store::catalog::CATALOG.len());
    for entry in fmcp_store::catalog::CATALOG {
        let configured = seeder.slug_configured(entry.slug).await?;
        views.push(CatalogView {
            slug: entry.slug.to_owned(),
            name: entry.name.to_owned(),
            description: entry.description.to_owned(),
            transport: entry.transport,
            url: entry.url.map(str::to_owned),
            command: entry.command.map(str::to_owned),
            args: entry.args.iter().map(|s| (*s).to_owned()).collect(),
            auth_mode: entry.auth_mode,
            doc_url: entry.doc_url.to_owned(),
            verified_at: entry.verified_at.to_owned(),
            configured,
        });
    }
    Ok(Json(views))
}
