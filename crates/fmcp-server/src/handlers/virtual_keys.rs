//! REST handlers for virtual keys (`/api/virtual-keys`).
//!
//! The plaintext token is returned exactly once, in the create and rotate
//! responses; every other response serializes [`VirtualKeyView`], which has
//! no token field.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use fmcp_core::error::FmcpError;
use fmcp_core::grants::Pattern;
use fmcp_mcp::types::McpServerRecord;
use fmcp_store::VirtualRepo;
use fmcp_store::r#virtual::{
    Grant, GrantMode, GrantTarget, GrantsSummary, KeyStatus, NewKeyWithGrants, UpdateKey,
    VirtualKey, Vmcp,
};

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

/// The one `409 key_not_active` body (contracts §20/§21).
fn key_not_active() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "key_not_active",
        "This key is expired or revoked; its expiry and grants cannot be edited.",
    )
}

fn map_error(err: FmcpError) -> ApiError {
    match err {
        FmcpError::KeyNotActive => key_not_active(),
        other => other.into(),
    }
}

/// `expiry_preset` → absolute `expires_at` (UTC, computed server-side):
/// `30d` / `90d` / `1y` (365 days) or `null` for `never`. Unknown preset is
/// a `400 validation_error` naming the field. Exposed for route tests.
pub fn preset_expires_at(preset: &str, now: OffsetDateTime) -> Result<Option<String>, ApiError> {
    let days = match preset {
        "30d" => Some(30),
        "90d" => Some(90),
        "1y" => Some(365),
        "never" => None,
        _ => {
            return Err(validation(
                "expiry_preset",
                "must be 30d, 90d, 1y, or never",
            ));
        }
    };
    Ok(days.map(|days| {
        let at = (now + Duration::days(days))
            .replace_nanosecond(0)
            .unwrap_or(now);
        at.format(&Rfc3339).unwrap_or_default()
    }))
}

fn valid_name(name: &str) -> Result<String, ApiError> {
    let trimmed = name.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > 60 {
        return Err(validation("name", "must be 1-60 characters"));
    }
    Ok(trimmed.to_owned())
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
    pub status: KeyStatus,
    pub expiry_preset: Option<String>,
    pub created_by_email: Option<String>,
    pub rotation_count: i64,
    pub rotated_from_id: Option<String>,
    pub grants_summary: GrantsSummary,
}

impl VirtualKeyView {
    fn new(key: &VirtualKey, summary: GrantsSummary, now: OffsetDateTime) -> Self {
        Self {
            id: key.id.clone(),
            name: key.name.clone(),
            display_id: key.display_id.clone(),
            created_at: key.created_at.clone(),
            expires_at: key.expires_at.clone(),
            revoked_at: key.revoked_at.clone(),
            last_used_at: key.last_used_at.clone(),
            status: key.status_at(now),
            expiry_preset: key.expiry_preset.clone(),
            created_by_email: key.created_by_email.clone(),
            rotation_count: key.rotation_count,
            rotated_from_id: key.rotated_from_id.clone(),
            grants_summary: summary,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateKeyInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub expiry_preset: Option<String>,
    /// Kept as raw JSON so malformed entries surface as field-named
    /// `validation_error` (`target_kind`, `target_id`, `server_id`,
    /// `mode`, `tool_pattern`) instead of an axum deserialization rejection.
    #[serde(default)]
    pub grants: Option<serde_json::Value>,
}

/// `POST /api/virtual-keys` response (and `POST /{id}/rotate`): the view
/// plus the one-time token.
#[derive(Debug, Serialize)]
pub struct CreatedKey {
    #[serde(flatten)]
    pub view: VirtualKeyView,
    pub token: String,
}

fn no_store_created(view: VirtualKeyView, token: String) -> Response {
    // `no-store`: these are the only responses carrying the plaintext
    // token; shared proxies/log layers must never retain them.
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        "no-store".parse().expect("static cache-control value"),
    );
    (
        StatusCode::CREATED,
        headers,
        Json(CreatedKey { view, token }),
    )
        .into_response()
}

/// Validate a grant array per the §22 rules (target exists, server target
/// scopes only to itself, VMCP scope is a member server, `mode` and
/// `tool_pattern` valid) with per-request existence caches (a grant set
/// often repeats one target across tool patterns). Empty is rejected.
async fn validate_grants(
    state: &AppState,
    vrepo: &VirtualRepo,
    raw: &serde_json::Value,
) -> Result<Vec<Grant>, ApiError> {
    let items = raw
        .as_array()
        .ok_or_else(|| validation("grants", "must be a list of grant entries"))?;
    if items.is_empty() {
        return Err(validation("grants", "at least one server or virtual mcp"));
    }
    let field_str = |item: &serde_json::Value, name: &str| -> Result<String, ApiError> {
        item.get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| validation(name, "must be a string"))
    };
    let opt_str = |item: &serde_json::Value, name: &str| -> Result<Option<String>, ApiError> {
        match item.get(name) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(validation(name, "must be a string")),
        }
    };
    let mut grants = Vec::with_capacity(items.len());
    let servers = state.mcp_servers_repo();
    let mut server_exists: std::collections::HashMap<String, bool> =
        std::collections::HashMap::new();
    let mut vmcp_exists: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    let mut vmcp_scope_ids: std::collections::HashMap<String, std::collections::HashSet<String>> =
        std::collections::HashMap::new();
    for item in items {
        let target_kind = field_str(item, "target_kind")?;
        let target_id = field_str(item, "target_id")?;
        let scope = opt_str(item, "server_id")?;
        let tool_pattern = opt_str(item, "tool_pattern")?;
        let mode_str = field_str(item, "mode")?;
        let target = match (target_kind.as_str(), target_id.as_str()) {
            ("server", target_id) => {
                let exists = match server_exists.get(target_id) {
                    Some(&e) => e,
                    None => {
                        let e = servers.get(target_id).await?.is_some();
                        server_exists.insert(target_id.to_owned(), e);
                        e
                    }
                };
                if !exists {
                    return Err(validation("target_id", "unknown server"));
                }
                // D2: a server target may only scope to itself.
                if let Some(scope) = &scope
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
                        vmcp_exists.insert(target_id.to_owned(), e);
                        e
                    }
                };
                if !exists {
                    return Err(validation("target_id", "unknown virtual mcp"));
                }
                // D2: a scoped VMCP grant may only address a server that
                // actually contributes rules to this VMCP.
                if let Some(scope) = &scope {
                    let scope_ids = match vmcp_scope_ids.get(target_id) {
                        Some(ids) => ids,
                        None => {
                            let rules = vrepo.tools_for_vmcp(target_id).await?;
                            let ids: std::collections::HashSet<String> =
                                rules.into_iter().map(|r| r.server_id).collect();
                            vmcp_scope_ids.entry(target_id.to_owned()).or_insert(ids)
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
        let mode = match mode_str.as_str() {
            "all" => GrantMode::All,
            "include" => GrantMode::Include,
            "exclude" => GrantMode::Exclude,
            _ => return Err(validation("mode", "must be all, include, or exclude")),
        };
        if let Some(pattern) = &tool_pattern {
            Pattern::parse(pattern)
                .map_err(|_| validation("tool_pattern", "invalid glob pattern"))?;
        }
        // Server-target grants are stored scoped to their own server (D2);
        // VMCP targets keep the caller's scope (None = legacy).
        let server_id = match &target {
            GrantTarget::Server(id) => Some(id.clone()),
            GrantTarget::Vmcp(_) => scope.clone(),
        };
        grants.push(Grant {
            target,
            server_id,
            tool_pattern,
            mode,
        });
    }
    Ok(grants)
}

fn valid_preset(preset: &str) -> Result<(), ApiError> {
    preset_expires_at(preset, OffsetDateTime::now_utc()).map(|_| ())
}

pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<Vec<VirtualKeyView>>, ApiError> {
    let now = OffsetDateTime::now_utc();
    let rows = repo(&state).list_keys_with_summary().await?;
    Ok(Json(
        rows.into_iter()
            .map(|row| VirtualKeyView::new(&row.key, row.summary, now))
            .collect(),
    ))
}

/// `POST /api/virtual-keys` — create the key, its expiry preset, its owner
/// (from the session) and its grants in one transaction.
pub async fn create(
    State(state): State<AppState>,
    admin: AuthedAdmin,
    Json(input): Json<CreateKeyInput>,
) -> Result<Response, ApiError> {
    let name = valid_name(
        input
            .name
            .as_deref()
            .ok_or_else(|| validation("name", "required"))?,
    )?;
    let preset = input
        .expiry_preset
        .as_deref()
        .filter(|p| !p.is_empty())
        .ok_or_else(|| validation("expiry_preset", "required"))?
        .to_owned();
    let expires_at = preset_expires_at(&preset, OffsetDateTime::now_utc())?;
    let vrepo = repo(&state);
    let raw_grants = input.grants.as_ref();
    let grants = match raw_grants {
        Some(raw) => validate_grants(&state, &vrepo, raw).await?,
        None => return Err(validation("grants", "at least one server or virtual mcp")),
    };
    let summary = GrantsSummary::from_grants(&grants);
    let (key, token) = vrepo
        .create_key_with_grants(&NewKeyWithGrants {
            name,
            expiry_preset: Some(preset),
            expires_at,
            created_by_email: Some(admin.email.to_lowercase()),
            grants,
        })
        .await
        .map_err(map_error)?;
    Ok(no_store_created(
        VirtualKeyView::new(&key, summary, OffsetDateTime::now_utc()),
        token,
    ))
}

/// One entry of `GET /api/virtual-keys/{id}`.
#[derive(Debug, Serialize)]
pub struct KeyDetail {
    pub key: VirtualKeyView,
    pub grants: Vec<Grant>,
}

/// `GET /api/virtual-keys/{id}` — the key view plus its stored grant rows.
pub async fn get(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<KeyDetail>, ApiError> {
    let vrepo = repo(&state);
    let key = vrepo
        .get_key(&id)
        .await?
        .ok_or_else(|| not_found("virtual key"))?;
    let grants = vrepo.grants_for_key(&id).await?;
    let summary = GrantsSummary::from_grants(&grants);
    Ok(Json(KeyDetail {
        key: VirtualKeyView::new(&key, summary, OffsetDateTime::now_utc()),
        grants,
    }))
}

#[derive(Debug, Clone, Serialize)]
pub struct ViewTools {
    pub all: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

/// One granted target resolved for the read-only View grants dialog.
/// A target row that no longer exists keeps its place with `name: null`,
/// `slug: null`, `enabled: false`.
#[derive(Debug, Clone, Serialize)]
pub struct ViewTarget {
    pub id: String,
    pub name: Option<String>,
    pub slug: Option<String>,
    pub enabled: bool,
    pub tools: ViewTools,
}

#[derive(Debug, Serialize)]
pub struct KeyViewResponse {
    pub key: VirtualKeyView,
    pub servers: Vec<ViewTarget>,
    pub vmcps: Vec<ViewTarget>,
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|v| v == value) {
        list.push(value.to_owned());
    }
}

/// `GET /api/virtual-keys/{id}/view` — read-only View grants: names, slugs,
/// enabled state and reach per distinct granted target in first-seen grant
/// order. Never writes and never carries a token.
pub async fn view(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<KeyViewResponse>, ApiError> {
    let vrepo = repo(&state);
    let key = vrepo
        .get_key(&id)
        .await?
        .ok_or_else(|| not_found("virtual key"))?;
    let grants = vrepo.grants_for_key(&id).await?;
    let summary = GrantsSummary::from_grants(&grants);
    // Target names come from two list reads, not one `get` per distinct
    // target, and the grant loop indexes the targets instead of scanning
    // them (audit N5).
    let servers: std::collections::HashMap<String, McpServerRecord> = state
        .mcp_servers_repo()
        .list()
        .await?
        .into_iter()
        .map(|rec| (rec.id.clone(), rec))
        .collect();
    let vmcps: std::collections::HashMap<String, Vmcp> = vrepo
        .list_vmcps()
        .await?
        .into_iter()
        .map(|vmcp| (vmcp.id.clone(), vmcp))
        .collect();
    let mut server_targets: Vec<ViewTarget> = Vec::new();
    let mut vmcp_targets: Vec<ViewTarget> = Vec::new();
    let mut server_index: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut vmcp_index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for grant in &grants {
        let (kind, target_id) = match &grant.target {
            GrantTarget::Server(id) => ("server", id.as_str()),
            GrantTarget::Vmcp(id) => ("vmcp", id.as_str()),
        };
        let (targets, index) = if kind == "server" {
            (&mut server_targets, &mut server_index)
        } else {
            (&mut vmcp_targets, &mut vmcp_index)
        };
        let at = match index.get(target_id) {
            Some(at) => *at,
            None => {
                let (name, slug, enabled) = if kind == "server" {
                    match servers.get(target_id) {
                        Some(rec) => (Some(rec.name.clone()), Some(rec.slug.clone()), rec.enabled),
                        None => (None, None, false),
                    }
                } else {
                    match vmcps.get(target_id) {
                        Some(vmcp) => (
                            Some(vmcp.name.clone()),
                            Some(vmcp.slug.clone()),
                            vmcp.enabled,
                        ),
                        None => (None, None, false),
                    }
                };
                targets.push(ViewTarget {
                    id: target_id.to_owned(),
                    name,
                    slug,
                    enabled,
                    tools: ViewTools {
                        all: false,
                        include: Vec::new(),
                        exclude: Vec::new(),
                    },
                });
                index.insert(target_id.to_owned(), targets.len() - 1);
                targets.len() - 1
            }
        };
        let entry = &mut targets[at];
        match grant.mode {
            GrantMode::All => {
                if grant.tool_pattern.is_none() {
                    entry.tools.all = true;
                }
            }
            GrantMode::Include => {
                if let Some(pattern) = &grant.tool_pattern {
                    push_unique(&mut entry.tools.include, pattern);
                }
            }
            GrantMode::Exclude => {
                if let Some(pattern) = &grant.tool_pattern {
                    push_unique(&mut entry.tools.exclude, pattern);
                }
            }
        }
    }
    for entry in server_targets.iter_mut().chain(vmcp_targets.iter_mut()) {
        // `all` is only honest when no pattern narrows the target.
        if !entry.tools.include.is_empty() || !entry.tools.exclude.is_empty() {
            entry.tools.all = false;
        }
    }
    Ok(Json(KeyViewResponse {
        key: VirtualKeyView::new(&key, summary, OffsetDateTime::now_utc()),
        servers: server_targets,
        vmcps: vmcp_targets,
    }))
}

#[derive(Debug, Deserialize)]
pub struct UpdateKeyInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub expiry_preset: Option<String>,
    #[serde(default)]
    pub grants: Option<serde_json::Value>,
    /// Accepted and ignored: the server computes `expires_at` from the
    /// preset and never lets a save extend a lifetime by absolute date.
    #[serde(default)]
    pub expires_at: Option<serde_json::Value>,
}

/// `PUT /api/virtual-keys/{id}` — atomic edit of name, expiry preset and
/// grants. Absent fields keep their stored value; `expires_at` is recomputed
/// only when the preset differs from the stored preset on an Active key.
pub async fn update(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
    Json(input): Json<UpdateKeyInput>,
) -> Result<Json<VirtualKeyView>, ApiError> {
    let name = match &input.name {
        Some(name) => Some(valid_name(name)?),
        None => None,
    };
    let expiry_preset = match &input.expiry_preset {
        Some(preset) => {
            valid_preset(preset)?;
            Some(preset.clone())
        }
        None => None,
    };
    let vrepo = repo(&state);
    let grants = match &input.grants {
        Some(raw) => Some(validate_grants(&state, &vrepo, raw).await?),
        None => None,
    };
    let expires_at = match &expiry_preset {
        Some(preset) => preset_expires_at(preset, OffsetDateTime::now_utc())?,
        None => None,
    };
    let updated = vrepo
        .update_key(
            &id,
            &UpdateKey {
                name,
                expiry_preset,
                expires_at,
                grants: grants.clone(),
            },
        )
        .await
        .map_err(map_error)?;
    let stored_grants = match grants {
        Some(grants) => grants,
        None => vrepo.grants_for_key(&id).await?,
    };
    let summary = GrantsSummary::from_grants(&stored_grants);
    Ok(Json(VirtualKeyView::new(
        &updated,
        summary,
        OffsetDateTime::now_utc(),
    )))
}

/// `POST /api/virtual-keys/{id}/rotate` — mint a replacement with the same
/// name, preset, absolute expiry and grant rows, and revoke the old key at
/// once in one transaction.
pub async fn rotate(
    State(state): State<AppState>,
    admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let vrepo = repo(&state);
    let (replacement, token) = vrepo
        .rotate_key(&id, Some(&admin.email.to_lowercase()))
        .await
        .map_err(map_error)?;
    let grants = vrepo.grants_for_key(&replacement.id).await?;
    let summary = GrantsSummary::from_grants(&grants);
    Ok(no_store_created(
        VirtualKeyView::new(&replacement, summary, OffsetDateTime::now_utc()),
        token,
    ))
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
