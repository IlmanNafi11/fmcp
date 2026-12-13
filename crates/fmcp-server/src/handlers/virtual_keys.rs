//! REST handlers for virtual keys (`/api/virtual-keys`).
//!
//! The plaintext token is returned exactly once, in the create response;
//! every other response serializes [`VirtualKeyView`], which has no token field.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use fmcp_core::error::FmcpError;
use fmcp_core::grants::Pattern;
use fmcp_store::VirtualRepo;
use fmcp_store::r#virtual::{Grant, GrantMode, GrantTarget, NewKey, VirtualKey};

use crate::api_error::ApiError;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

fn repo(state: &AppState) -> VirtualRepo {
    VirtualRepo::new(state.store.pool().clone())
}

fn validation(field: &str, reason: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "validation_error",
        format!("validation error: {field}: {reason}"),
    )
}

fn not_found(what: &str) -> ApiError {
    ApiError::from(FmcpError::NotFound(format!("{what} not found")))
}

/// Key fields safe to serialize; never carries the plaintext token.
#[derive(Debug, Clone, Serialize)]
pub struct VirtualKeyView {
    pub id: String,
    pub name: String,
    pub display_id: String,
    pub created_at: String,
    pub expires_at: Option<String>,
    pub revoked_at: Option<String>,
    pub last_used_at: Option<String>,
}

impl From<&VirtualKey> for VirtualKeyView {
    fn from(key: &VirtualKey) -> Self {
        Self {
            id: key.id.clone(),
            name: key.name.clone(),
            display_id: key.display_id.clone(),
            created_at: key.created_at.clone(),
            expires_at: key.expires_at.clone(),
            revoked_at: key.revoked_at.clone(),
            last_used_at: key.last_used_at.clone(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateKeyInput {
    pub name: String,
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// `POST /api/virtual-keys` — the only response that ever carries `token`.
#[derive(Debug, Serialize)]
pub struct CreatedKey {
    #[serde(flatten)]
    pub view: VirtualKeyView,
    pub token: String,
}

pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<Vec<VirtualKeyView>>, ApiError> {
    let keys = repo(&state).list_keys().await?;
    Ok(Json(keys.iter().map(VirtualKeyView::from).collect()))
}

pub async fn create(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Json(input): Json<CreateKeyInput>,
) -> Result<Response, ApiError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(validation("name", "required"));
    }
    if let Some(expires_at) = &input.expires_at {
        OffsetDateTime::parse(expires_at, &Rfc3339)
            .map_err(|_| validation("expires_at", "must be an RFC3339 timestamp"))?;
    }
    let (key, token) = repo(&state)
        .create_key(&NewKey {
            name: name.to_owned(),
            expires_at: input.expires_at.clone(),
        })
        .await?;
    // `no-store`: this is the only response carrying the plaintext
    // token; shared proxies/log layers must never retain it.
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        "no-store".parse().expect("static cache-control value"),
    );
    Ok((
        StatusCode::CREATED,
        headers,
        Json(CreatedKey {
            view: VirtualKeyView::from(&key),
            token,
        }),
    )
        .into_response())
}

/// `DELETE /api/virtual-keys/:id` — revoke in place (record kept for audit).
pub async fn revoke(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    repo(&state).revoke_key(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct GrantInput {
    pub target_kind: String,
    pub target_id: String,
    /// Originating upstream server scope (D2): for `server` targets it
    /// must equal `target_id` when present; for `vmcp` targets it must
    /// name a server that has rules in that VMCP. Omitted = target-wide
    /// legacy grant.
    #[serde(default)]
    pub server_id: Option<String>,
    #[serde(default)]
    pub tool_pattern: Option<String>,
    pub mode: String,
}

/// `GET /api/virtual-keys/:id/grants` — the stored grant set, so the
/// editor seeds from reality (scoped grants, legacy patterns) instead
/// of starting blank (D1).
pub async fn get_grants(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<Vec<Grant>>, ApiError> {
    let vrepo = repo(&state);
    if vrepo.get_key(&id).await?.is_none() {
        return Err(not_found("virtual key"));
    }
    Ok(Json(vrepo.grants_for_key(&id).await?))
}

#[derive(Debug, Deserialize)]
pub struct GrantsInput {
    #[serde(default)]
    pub grants: Vec<GrantInput>,
}

/// `PUT /api/virtual-keys/:id/grants` — replace the key's grant set.
pub async fn set_grants(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
    Json(input): Json<GrantsInput>,
) -> Result<Json<Vec<Grant>>, ApiError> {
    let vrepo = repo(&state);
    if vrepo.get_key(&id).await?.is_none() {
        return Err(not_found("virtual key"));
    }
    let mut grants = Vec::with_capacity(input.grants.len());
    // Existence/rule lookups are cached per request: a grant set often
    // repeats the same target (one per tool pattern), and re-querying
    // per grant was pure N+1 on the admin path. Lookups still happen
    // at the same point in each iteration, so error precedence — and
    // the first failing grant — is unchanged.
    let servers = state.mcp_servers_repo();
    let mut server_exists: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
    let mut vmcp_exists: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
    let mut vmcp_scope_ids: std::collections::HashMap<&str, std::collections::HashSet<String>> =
        std::collections::HashMap::new();
    for g in &input.grants {
        let target = match (g.target_kind.as_str(), g.target_id.as_str()) {
            ("server", target_id) => {
                let exists = match server_exists.get(target_id) {
                    Some(&e) => e,
                    None => {
                        let e = servers.get(target_id).await?.is_some();
                        server_exists.insert(target_id, e);
                        e
                    }
                };
                if !exists {
                    return Err(validation("target_id", "unknown server"));
                }
                // D2: a server target may only scope to itself.
                if let Some(scope) = &g.server_id
                    && scope != target_id
                {
                    return Err(validation(
                        "server_id",
                        "server grant must scope to its own target server",
                    ));
                }
                GrantTarget::Server(target_id.to_owned())
            }
            ("vmcp", target_id) => {
                let exists = match vmcp_exists.get(target_id) {
                    Some(&e) => e,
                    None => {
                        let e = vrepo.get_vmcp(target_id).await?.is_some();
                        vmcp_exists.insert(target_id, e);
                        e
                    }
                };
                if !exists {
                    return Err(validation("target_id", "unknown virtual mcp"));
                }
                // D2: a scoped VMCP grant may only address a server that
                // actually contributes rules to this VMCP, so a scoped
                // include can never silently mean nothing — or another
                // server's tool.
                if let Some(scope) = &g.server_id {
                    let scope_ids = match vmcp_scope_ids.get(target_id) {
                        Some(ids) => ids,
                        None => {
                            let rules = vrepo.tools_for_vmcp(target_id).await?;
                            let ids: std::collections::HashSet<String> =
                                rules.into_iter().map(|r| r.server_id).collect();
                            vmcp_scope_ids.entry(target_id).or_insert(ids)
                        }
                    };
                    if !scope_ids.contains(scope) {
                        return Err(validation(
                            "server_id",
                            "server is not part of this virtual mcp",
                        ));
                    }
                }
                GrantTarget::Vmcp(target_id.to_owned())
            }
            _ => return Err(validation("target_kind", "must be server or vmcp")),
        };
        let mode = match g.mode.as_str() {
            "all" => GrantMode::All,
            "include" => GrantMode::Include,
            "exclude" => GrantMode::Exclude,
            _ => return Err(validation("mode", "must be all, include, or exclude")),
        };
        if let Some(pattern) = &g.tool_pattern {
            Pattern::parse(pattern)
                .map_err(|_| validation("tool_pattern", "invalid glob pattern"))?;
        }
        // Server-target grants are stored scoped to their own server
        // (D2); VMCP targets keep the caller's scope (None = legacy).
        let server_id = match &target {
            GrantTarget::Server(id) => Some(id.clone()),
            GrantTarget::Vmcp(_) => g.server_id.clone(),
        };
        grants.push(Grant {
            target,
            server_id,
            tool_pattern: g.tool_pattern.clone(),
            mode,
        });
    }
    vrepo.set_grants(&id, &grants).await?;
    Ok(Json(grants))
}
