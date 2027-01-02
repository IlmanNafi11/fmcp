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
use fmcp_store::r#virtual::{
    Grant, GrantMode, GrantTarget, GrantsSummary, KeyStatus, NewKeyWithGrants, UpdateKey,
    VirtualKey, Vmcp,
};
use fmcp_store::{Account, VirtualRepo};

use crate::api_error::{ApiError, not_found, validation};
use crate::handlers::virtual_mcp::primary_account;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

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

/// Validate a grant array per the §22/§33 rules (target exists, server target
/// scopes only to itself, VMCP scope is a member server, account exists and
/// belongs to the target/member server, a multi-account server requires an
/// explicit account, `mode` and `tool_pattern` valid) with per-request
/// existence caches (a grant set often repeats one target across tool
/// patterns). Legacy target-wide VMCP grants fan out to the primary account
/// of every member server. Empty is rejected.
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
    let accounts = state.accounts_repo().list_all().await?;
    let accounts_by_id: std::collections::HashMap<String, &Account> =
        accounts.iter().map(|a| (a.id.clone(), a)).collect();
    let mut accounts_by_server: std::collections::HashMap<String, Vec<&Account>> =
        std::collections::HashMap::new();
    for account in &accounts {
        accounts_by_server
            .entry(account.server_id.clone())
            .or_default()
            .push(account);
    }
    let mut server_exists: std::collections::HashMap<String, bool> =
        std::collections::HashMap::new();
    let mut vmcp_exists: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    let mut vmcp_member_servers: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for item in items {
        let target_kind = field_str(item, "target_kind")?;
        let target_id = field_str(item, "target_id")?;
        let scope = opt_str(item, "server_id")?;
        let account_id = opt_str(item, "account_id")?;
        let tool_pattern = opt_str(item, "tool_pattern")?;
        let mode_str = field_str(item, "mode")?;
        match target_kind.as_str() {
            "server" => {
                let exists = match server_exists.get(&target_id) {
                    Some(&e) => e,
                    None => {
                        let e = servers.get(&target_id).await?.is_some();
                        server_exists.insert(target_id.clone(), e);
                        e
                    }
                };
                if !exists {
                    return Err(validation("target_id", "unknown server"));
                }
                // D2: a server target may only scope to itself.
                if let Some(scope) = &scope
                    && scope != &target_id
                {
                    return Err(validation(
                        "server_id",
                        "server grant must scope to its own target server",
                    ));
                }
                let server_accounts = accounts_by_server
                    .get(&target_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let resolved_account = match &account_id {
                    Some(id) => {
                        let Some(account) = accounts_by_id.get(id) else {
                            return Err(validation("account_id", "unknown account"));
                        };
                        if account.server_id != target_id {
                            return Err(validation(
                                "account_id",
                                "account does not belong to target server",
                            ));
                        }
                        Some(id.clone())
                    }
                    None if server_accounts.len() > 1 => {
                        return Err(validation(
                            "account_id",
                            "required for a multi-account server",
                        ));
                    }
                    None => Some(
                        primary_account(server_accounts.iter().copied())
                            .map(|a| a.id.clone())
                            .ok_or_else(|| {
                                validation("account_id", "target server has no accounts to grant")
                            })?,
                    ),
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
                grants.push(Grant {
                    target: GrantTarget::Server(target_id.clone()),
                    server_id: Some(target_id),
                    account_id: resolved_account,
                    tool_pattern,
                    mode,
                });
            }
            "vmcp" => {
                let exists = match vmcp_exists.get(&target_id) {
                    Some(&e) => e,
                    None => {
                        let e = vrepo.get_vmcp(&target_id).await?.is_some();
                        vmcp_exists.insert(target_id.clone(), e);
                        e
                    }
                };
                if !exists {
                    return Err(validation("target_id", "unknown virtual mcp"));
                }
                let member_servers = match vmcp_member_servers.get(&target_id) {
                    Some(ids) => ids,
                    None => {
                        let rules = vrepo.tools_for_vmcp(&target_id).await?;
                        let mut ids: Vec<String> = Vec::new();
                        for rule in rules {
                            if !ids.iter().any(|id| id == &rule.server_id) {
                                ids.push(rule.server_id);
                            }
                        }
                        vmcp_member_servers.entry(target_id.clone()).or_insert(ids)
                    }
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
                let target = GrantTarget::Vmcp(target_id);
                match (&account_id, &scope) {
                    (Some(id), _) => {
                        let Some(account) = accounts_by_id.get(id) else {
                            return Err(validation("account_id", "unknown account"));
                        };
                        if let Some(scope) = &scope
                            && scope != &account.server_id
                        {
                            return Err(validation(
                                "account_id",
                                "account does not belong to the scoped server",
                            ));
                        }
                        if !member_servers.contains(&account.server_id) {
                            return Err(validation(
                                "account_id",
                                "account does not belong to a server in this virtual mcp",
                            ));
                        }
                        grants.push(Grant {
                            target,
                            server_id: Some(account.server_id.clone()),
                            account_id: Some(id.clone()),
                            tool_pattern,
                            mode,
                        });
                    }
                    (None, Some(scope)) => {
                        // D2: a scoped VMCP grant may only address a server
                        // that actually contributes rules to this VMCP.
                        if !member_servers.contains(scope) {
                            return Err(validation(
                                "server_id",
                                "server is not part of this virtual mcp",
                            ));
                        }
                        let server_accounts = accounts_by_server
                            .get(scope)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        let resolved_account = if server_accounts.len() > 1 {
                            return Err(validation(
                                "account_id",
                                "required for a multi-account server",
                            ));
                        } else {
                            primary_account(server_accounts.iter().copied())
                                .map(|a| a.id.clone())
                                .ok_or_else(|| {
                                    validation(
                                        "account_id",
                                        "scoped server has no accounts to grant",
                                    )
                                })?
                        };
                        grants.push(Grant {
                            target,
                            server_id: Some(scope.clone()),
                            account_id: Some(resolved_account),
                            tool_pattern,
                            mode,
                        });
                    }
                    (None, None) => {
                        // A target-wide grant reaching a multi-account
                        // member server must name the account explicitly.
                        let has_multi_account_member = member_servers.iter().any(|server_id| {
                            accounts_by_server
                                .get(server_id)
                                .is_some_and(|accounts| accounts.len() > 1)
                        });
                        if has_multi_account_member {
                            return Err(validation(
                                "account_id",
                                "required for a multi-account server",
                            ));
                        }
                        // Legacy target-wide VMCP grant: fan out to each
                        // member server's primary account (Q5 primary_only).
                        let mut fanned_out = false;
                        for server_id in member_servers {
                            let server_accounts = accounts_by_server
                                .get(server_id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            if let Some(account) = primary_account(server_accounts.iter().copied())
                            {
                                grants.push(Grant {
                                    target: target.clone(),
                                    server_id: None,
                                    account_id: Some(account.id.clone()),
                                    tool_pattern: tool_pattern.clone(),
                                    mode,
                                });
                                fanned_out = true;
                            }
                        }
                        if !fanned_out {
                            return Err(validation(
                                "account_id",
                                "virtual mcp has no member accounts to grant",
                            ));
                        }
                    }
                }
            }
            _ => return Err(validation("target_kind", "must be server or vmcp")),
        }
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
    let rows = state.virtual_repo().list_keys_with_summary().await?;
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
    let vrepo = state.virtual_repo();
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
    let vrepo = state.virtual_repo();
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

/// One granted target+account resolved for the read-only View grants dialog.
/// A target row that no longer exists keeps its place with `name: null`,
/// `slug: null`, `enabled: false`.
#[derive(Debug, Clone, Serialize)]
pub struct ViewTarget {
    pub id: String,
    pub name: Option<String>,
    pub slug: Option<String>,
    pub enabled: bool,
    pub account_id: Option<String>,
    pub account_name: Option<String>,
    pub account_handle: Option<String>,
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
/// enabled state, account identity and reach per distinct granted
/// target+account in first-seen grant order. Never writes and never carries a
/// token.
pub async fn view(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<KeyViewResponse>, ApiError> {
    let vrepo = state.virtual_repo();
    let key = vrepo
        .get_key(&id)
        .await?
        .ok_or_else(|| not_found("virtual key"))?;
    let grants = vrepo.grants_for_key(&id).await?;
    let summary = GrantsSummary::from_grants(&grants);
    // Target and account names come from list reads, not one `get` per
    // distinct target, and the grant loop indexes them instead of scanning
    // (audit N5).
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
    let accounts: std::collections::HashMap<String, Account> = state
        .accounts_repo()
        .list_all()
        .await?
        .into_iter()
        .map(|account| (account.id.clone(), account))
        .collect();
    let mut server_targets: Vec<ViewTarget> = Vec::new();
    let mut vmcp_targets: Vec<ViewTarget> = Vec::new();
    let mut server_index: std::collections::HashMap<(String, String), usize> =
        std::collections::HashMap::new();
    let mut vmcp_index: std::collections::HashMap<(String, String), usize> =
        std::collections::HashMap::new();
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
        let entry_key = (
            target_id.to_owned(),
            grant.account_id.clone().unwrap_or_default(),
        );
        let at = match index.get(&entry_key) {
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
                let (account_name, account_handle) = match &grant.account_id {
                    Some(account_id) => match accounts.get(account_id) {
                        Some(account) => (Some(account.name.clone()), Some(account.handle.clone())),
                        None => (None, None),
                    },
                    None => (None, None),
                };
                targets.push(ViewTarget {
                    id: target_id.to_owned(),
                    name,
                    slug,
                    enabled,
                    account_id: grant.account_id.clone(),
                    account_name,
                    account_handle,
                    tools: ViewTools {
                        all: false,
                        include: Vec::new(),
                        exclude: Vec::new(),
                    },
                });
                index.insert(entry_key, targets.len() - 1);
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
        // `all` is only honest when no pattern narrows the account's target.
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
    let vrepo = state.virtual_repo();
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
    let vrepo = state.virtual_repo();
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
    state.virtual_repo().revoke_key(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}
