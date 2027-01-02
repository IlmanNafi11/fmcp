//! REST handlers for the upstream registry (`/api/mcp-servers`).
//!
//! Write path: DB first, then `upstreams.apply_change` (the supervisor
//! re-reads the record). When the DB write succeeded but the supervisor
//! notify failed, the response is 500 `saved_not_applied` — the config
//! change is kept, the UI tells the admin to restart/retry.
//!
//! Secrets never leave this module's write path: responses serialize
//! [`McpServerSummary`], which carries flags and names only.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use fmcp_core::error::FmcpError;
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};
use fmcp_store::{Account, IconChange, IconMeta, McpServerSummary, McpServersRepo, UpdateAccount};

use crate::api_error::{ApiError, validate_slug, validation};
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

pub mod accounts;
pub mod icon;
pub mod oauth;

pub use icon::IconInput;
pub use oauth::{oauth_authorize, oauth_authorize_account, oauth_callback, oauth_complete};

/// Full upstream-URL policy (SEC-01 + SEC-02): scheme must be http(s);
/// plain http only for loopback hosts; IP-literal hosts must be global
/// or allowlisted. DNS names are NOT resolved here (TOCTOU-prone); the
/// same policy is enforced authoritatively at connect time by the
/// guarded DNS resolver on every upstream client (see fmcp-mcp), which
/// refuses names resolving only to non-global addresses.
fn validate_upstream_url(
    url: &str,
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<(), ApiError> {
    validate_upstream_url_field("url", url, allow_cidrs)
}

/// Secret-bearing URLs (OAuth token/authorize endpoints) follow the same
/// policy as upstream URLs, reported under their own field name: http(s)
/// scheme, https unless loopback/allowlisted, global host unless allowlisted.
fn validate_secret_url(
    field: &str,
    url: Option<&str>,
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<(), ApiError> {
    // Trim first: `" http://evil"` must not slip past the scheme check
    // (downstream reqwest clients trim/parse it as plain http anyway).
    let Some(url) = url.map(str::trim).filter(|u| !u.is_empty()) else {
        return Ok(());
    };
    validate_upstream_url_field(field, url, allow_cidrs)
}

fn validate_upstream_url_field(
    field: &str,
    url: &str,
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<(), ApiError> {
    // Single canonical policy in fmcp-core (`validate_endpoint_url`):
    // the same SEC-A1/SEC-A2 checks OAuth discovery endpoints get.
    // Reasons are static strings from core; map the two API-facing ones
    // to this module's historical wording, pass the rest through.
    fmcp_core::net::validate_endpoint_url(url, allow_cidrs).map_err(|reason| {
        let reason = match reason {
            "endpoint must use the http(s) scheme" => "must use the http(s) scheme",
            "endpoint must use https (http allowed only on loopback hosts \
             or allowlisted IP literals)" => {
                "must use https (http allowed only on loopback hosts)"
            }
            "endpoint host must be a global address (private/link-local/metadata ranges rejected)" => {
                "host must be a global address (private/link-local/metadata ranges rejected; use upstream_allow_cidrs for LAN upstreams)"
            }
            "endpoint missing host" => "missing host",
            other => other,
        };
        validation(field, reason)
    })
}

/// Wire shape of `POST`/`PUT` bodies: `{ slug, name, transport, url?,
/// command?, args?, env?, auth_mode, auth, enabled? }`. Secret-bearing
/// values ride in `auth` (`AuthConfig`); absent on PUT = unchanged.
#[derive(Debug, Deserialize)]
pub struct ServerInput {
    pub slug: Option<String>,
    pub name: Option<String>,
    pub transport: Option<Transport>,
    pub url: Option<Option<String>>,
    pub command: Option<Option<String>>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
    pub auth_mode: Option<AuthMode>,
    #[serde(default)]
    pub auth: Option<AuthConfig>,
    /// Explicit "forget the stored OAuth client" signal (update only).
    /// Absent/false keeps today's merge exactly (absent `auth` preserves
    /// the stored client), so a blank-field edit never wipes it.
    #[serde(default)]
    pub clear_oauth2: Option<bool>,
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Optional icon: absent = keep (update) / none (create), `null` =
    /// clear, object = validate and replace.
    #[serde(default, deserialize_with = "double_option")]
    pub icon: Option<Option<IconInput>>,
}

/// Distinguish an absent JSON field (`None`) from an explicit `null`
/// (`Some(None)`) for tri-state input semantics.
fn double_option<'de, D, T>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}

/// Secret-free per-account row inside `ServerView` (contracts §31).
#[derive(Debug, Clone, Serialize)]
pub struct AccountSummary {
    pub id: String,
    pub name: String,
    pub handle: String,
    pub is_primary: bool,
    pub enabled: bool,
    pub status: &'static str,
}

/// `McpServerSummary` + runtime supervisor status (plan 02 Task 6).
/// STDIO records also carry the non-fetching command probe
/// (`command_status`/`command_detail`); HTTP/SSE records omit both.
#[derive(Debug, Clone, Serialize)]
pub struct ServerView {
    #[serde(flatten)]
    pub summary: McpServerSummary,
    pub status: fmcp_mcp::types::ServerStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_status: Option<fmcp_mcp::connect::runtime::CommandAvailability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_detail: Option<String>,
    /// Gateway endpoint for this server (`<public_base_url>/mcp/<slug>`);
    /// `null` when the deployment has no `public_base_url`, and the UI
    /// falls back to the page origin. Never the upstream URL.
    pub base_url: Option<String>,
    /// Authenticated icon URL carrying a sha256 cache-buster; `null` when
    /// the server has no icon.
    pub icon_url: Option<String>,
    pub account_count: usize,
    pub accounts: Vec<AccountSummary>,
}

/// Probe a record's STDIO command (non-fetching). `None` fields for
/// HTTP/SSE records, which have no command to resolve.
fn command_probe(
    state: &AppState,
    transport: Transport,
    command: Option<&str>,
    path_dirs: &[std::path::PathBuf],
) -> (
    Option<fmcp_mcp::connect::runtime::CommandAvailability>,
    Option<String>,
) {
    if transport != Transport::Stdio {
        return (None, None);
    }
    match command.filter(|c| !c.trim().is_empty()) {
        Some(command) => {
            let probe = state
                .upstreams
                .runtime()
                .check_command_in_dirs(command, path_dirs);
            (Some(probe.status), Some(probe.detail))
        }
        None => (None, None),
    }
}

/// SPA mount point for the console (mirrors `embed.rs` and the UI's
/// `APP_BASENAME`); icon URLs are absolute so both agree.
const APP_BASENAME: &str = "/workspace";

/// Gateway endpoint shown as the row's Base URL, or `None` when the
/// deployment has no `public_base_url` (the UI then uses the page origin).
pub(crate) fn gateway_base_url(state: &AppState, slug: &str) -> Option<String> {
    let base = state
        .cfg
        .public_base_url
        .as_deref()?
        .trim()
        .trim_end_matches('/');
    (!base.is_empty()).then(|| format!("{base}/mcp/{slug}"))
}

fn icon_url(id: &str, icon: Option<&IconMeta>) -> Option<String> {
    let icon = icon?;
    Some(format!(
        "{APP_BASENAME}/api/mcp-servers/{id}/icon?v={}",
        &icon.sha256[..icon.sha256.len().min(12)]
    ))
}

/// Effective status for a record: the manager's live status, or the
/// enabled→Connecting / disabled→Disabled fallback when no supervisor
/// holds it (DR7). The list, get, create, update, disconnect and
/// dashboard paths all go through this one definition.
pub(crate) fn effective_status(
    state: &AppState,
    rec: &McpServerRecord,
) -> fmcp_mcp::types::ServerStatus {
    state.upstreams.status(&rec.id).unwrap_or(if rec.enabled {
        fmcp_mcp::types::ServerStatus::Connecting
    } else {
        fmcp_mcp::types::ServerStatus::Disabled
    })
}

async fn server_view(
    state: &AppState,
    rec: &McpServerRecord,
    status: fmcp_mcp::types::ServerStatus,
    icon: Option<&IconMeta>,
) -> Result<ServerView, ApiError> {
    let dirs = fmcp_mcp::connect::runtime::RuntimeService::host_path_dirs();
    let accounts = state.accounts_repo().list_for_server(&rec.id).await?;
    Ok(server_view_with_dirs(
        state, rec, status, &dirs, icon, &accounts,
    ))
}

fn server_view_with_dirs(
    state: &AppState,
    rec: &McpServerRecord,
    status: fmcp_mcp::types::ServerStatus,
    path_dirs: &[std::path::PathBuf],
    icon: Option<&IconMeta>,
    accounts: &[Account],
) -> ServerView {
    let summary = McpServersRepo::redacted(rec);
    let (command_status, command_detail) = command_probe(
        state,
        summary.transport,
        summary.command.as_deref(),
        path_dirs,
    );
    let account_summaries: Vec<AccountSummary> = accounts
        .iter()
        .map(|account| AccountSummary {
            id: account.id.clone(),
            name: account.name.clone(),
            handle: account.handle.clone(),
            is_primary: account.is_primary,
            enabled: account.enabled,
            status: accounts::account_status(state, rec, account),
        })
        .collect();
    ServerView {
        base_url: gateway_base_url(state, &rec.slug),
        icon_url: icon_url(&rec.id, icon),
        summary,
        status,
        command_status,
        command_detail,
        account_count: account_summaries.len(),
        accounts: account_summaries,
    }
}

/// Transport + wiring cross-checks (plan 02 Task 6 validation rules).
///
/// Takes the record, not the DTO: both `create` and `update` validate the
/// merged values they are about to store, so a partial PUT cannot be
/// checked against a DTO that still carries `None` for unchanged fields.
fn validate_wiring(
    rec: &McpServerRecord,
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<(), ApiError> {
    match rec.transport {
        Transport::Stdio => {
            let has_command = rec.command.as_deref().is_some_and(|c| !c.trim().is_empty());
            if !has_command {
                return Err(validation("command", "stdio transport requires a command"));
            }
            if rec.url.is_some() {
                return Err(validation("url", "stdio transport must not carry a url"));
            }
        }
        Transport::StreamableHttp | Transport::Sse => {
            let url = rec.url.as_deref().filter(|u| !u.trim().is_empty());
            let Some(url) = url else {
                return Err(validation("url", "http(s) transport requires a url"));
            };
            validate_upstream_url(url, allow_cidrs)?;
            // Only a non-empty command contradicts an http(s) transport.
            if rec.command.as_deref().is_some_and(|c| !c.trim().is_empty()) {
                return Err(validation(
                    "command",
                    "http(s) transport must not carry a command",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_auth(
    state: &AppState,
    auth_mode: AuthMode,
    auth: &AuthConfig,
) -> Result<(), ApiError> {
    match auth_mode {
        AuthMode::None => Ok(()),
        AuthMode::ApiKey => {
            let k = auth.api_key.as_ref().filter(|k| !k.value.is_empty());
            if k.is_none() {
                return Err(validation(
                    "auth.api_key",
                    "api_key auth requires an api key",
                ));
            }
            if k.is_some_and(|k| k.name.trim().is_empty()) {
                return Err(validation(
                    "auth.api_key.name",
                    "header/query name required",
                ));
            }
            Ok(())
        }
        AuthMode::OAuth2ClientCredentials => {
            let Some(o) = &auth.oauth2 else {
                return Err(validation("auth.oauth2", "oauth2 config required"));
            };
            if o.client_id.trim().is_empty() {
                return Err(validation("auth.oauth2.client_id", "client_id required"));
            }
            if o.client_secret.as_deref().unwrap_or("").is_empty() {
                return Err(validation(
                    "auth.oauth2.client_secret",
                    "client_credentials requires a client secret",
                ));
            }
            if o.token_url.as_deref().unwrap_or("").is_empty() {
                return Err(validation(
                    "auth.oauth2.token_url",
                    "client_credentials requires a token_url",
                ));
            }
            validate_secret_url(
                "auth.oauth2.token_url",
                o.token_url.as_deref(),
                &state.cfg.upstream_allow_cidrs,
            )?;
            validate_secret_url(
                "auth.oauth2.authorize_url",
                o.authorize_url.as_deref(),
                &state.cfg.upstream_allow_cidrs,
            )?;
            Ok(())
        }
        AuthMode::OAuth2Code => {
            // The oauth2 block and its client_id are OPTIONAL: absent or
            // blank means "register automatically (DCR) at authorize
            // time". The deployment origin stays mandatory because it is
            // the origin of the global callback URL.
            if state
                .cfg
                .public_base_url
                .as_deref()
                .unwrap_or("")
                .trim()
                .is_empty()
            {
                return Err(validation(
                    "public_base_url",
                    "oauth2_code requires a configured public_base_url",
                ));
            }
            if let Some(o) = &auth.oauth2 {
                validate_secret_url(
                    "auth.oauth2.token_url",
                    o.token_url.as_deref(),
                    &state.cfg.upstream_allow_cidrs,
                )?;
                validate_secret_url(
                    "auth.oauth2.authorize_url",
                    o.authorize_url.as_deref(),
                    &state.cfg.upstream_allow_cidrs,
                )?;
            }
            Ok(())
        }
    }
}

/// Notify the supervisor; DB writes persist even when this fails, so the
/// failure is reported as `saved_not_applied` (500) instead of a silent
/// divergence.
async fn apply_change(
    state: &AppState,
    id: &str,
    change: fmcp_mcp::manager::Change,
) -> Result<(), ApiError> {
    let upstreams = state.upstreams.clone();
    match upstreams.apply_change(id, change).await {
        Ok(()) => Ok(()),
        Err(e) => {
            tracing::error!(server_id = %id, error = %e, "apply_change failed after DB write");
            Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "saved_not_applied",
                "Saved but not applied; retry or restart.",
            ))
        }
    }
}

/// Notify the supervisor of one account change; a failure after the DB
/// write surfaces as `500 saved_not_applied` (contracts §28/§29/§30).
pub(super) async fn apply_account_change(
    state: &AppState,
    account_id: &str,
    change: fmcp_mcp::manager::Change,
) -> Result<(), ApiError> {
    let upstreams = state.upstreams.clone();
    match upstreams.apply_account_change(account_id, change).await {
        Ok(()) => Ok(()),
        Err(e) => {
            tracing::error!(account_id = %account_id, error = %e, "apply_account_change failed after DB write");
            Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "saved_not_applied",
                "Saved but not applied; retry or restart.",
            ))
        }
    }
}

pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<Vec<ServerView>>, ApiError> {
    let records = state.mcp_servers_repo().list().await?;
    // One PATH snapshot for the whole list: probing each record must
    // not re-split the process PATH per row. Icons load in one metadata
    // query that never reads the BLOBs.
    let dirs = fmcp_mcp::connect::runtime::RuntimeService::host_path_dirs();
    let icons = state.server_icons_repo().meta_all().await?;
    let mut accounts_by_server: std::collections::HashMap<String, Vec<Account>> =
        std::collections::HashMap::new();
    for account in state.accounts_repo().list_all().await? {
        accounts_by_server
            .entry(account.server_id.clone())
            .or_default()
            .push(account);
    }
    let views: Vec<ServerView> = records
        .iter()
        .map(|rec| {
            server_view_with_dirs(
                &state,
                rec,
                effective_status(&state, rec),
                &dirs,
                icons.get(&rec.id),
                accounts_by_server
                    .get(&rec.id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
            )
        })
        .collect();
    Ok(Json(views))
}

pub async fn get(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<ServerView>, ApiError> {
    let rec = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    let status = effective_status(&state, &rec);
    let icons = state.server_icons_repo().meta_all().await?;
    Ok(Json(
        server_view(&state, &rec, status, icons.get(&id)).await?,
    ))
}

pub async fn create(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Json(input): Json<ServerInput>,
) -> Result<Response, ApiError> {
    let slug = input
        .slug
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| validation("slug", "required"))?
        .to_owned();
    validate_slug(&slug)?;
    let name = input
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| validation("name", "required"))?
        .to_owned();
    let transport = input
        .transport
        .ok_or_else(|| validation("transport", "required"))?;
    let auth_mode = input
        .auth_mode
        .ok_or_else(|| validation("auth_mode", "required"))?;
    if input.clear_oauth2 == Some(true) {
        return Err(validation("clear_oauth2", "only valid on update"));
    }
    let auth = input.auth.clone().unwrap_or_default();
    validate_auth(&state, auth_mode, &auth)?;
    // On create, absent and explicit null both mean "no icon".
    let icon = input
        .icon
        .as_ref()
        .and_then(|i| i.as_ref())
        .map(icon::parse)
        .transpose()?;

    let now = fmcp_core::datetime::now_rfc3339();
    let rec = McpServerRecord {
        id: Uuid::new_v4().to_string(),
        slug,
        name,
        transport,
        url: input.url.clone().flatten(),
        command: input.command.clone().flatten(),
        args: input.args.clone().unwrap_or_default(),
        env: input.env.clone().unwrap_or_default(),
        auth_mode,
        auth_config: auth,
        enabled: input.enabled.unwrap_or(false),
        created_at: now.clone(),
        updated_at: now,
        verified_at: None,
    };
    validate_wiring(&rec, &state.cfg.upstream_allow_cidrs)?;
    let id = rec.id.clone();
    let icon_change = match &icon {
        Some(icon) => IconChange::Set(icon),
        None => IconChange::Keep,
    };
    state
        .mcp_servers_repo()
        .insert_with_icon(&rec, icon_change)
        .await?;
    apply_change(&state, &id, fmcp_mcp::manager::Change::Added).await?;
    let stored = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| FmcpError::Internal("record vanished after insert".into()))?;
    let meta = icon_meta(&state, &id).await?;
    Ok((
        StatusCode::CREATED,
        Json(
            server_view(
                &state,
                &stored,
                effective_status(&state, &stored),
                meta.as_ref(),
            )
            .await?,
        ),
    )
        .into_response())
}

/// Icon metadata for one server (never its bytes).
async fn icon_meta(state: &AppState, id: &str) -> Result<Option<IconMeta>, ApiError> {
    Ok(state.server_icons_repo().meta_all().await?.remove(id))
}

pub async fn update(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
    Json(input): Json<ServerInput>,
) -> Result<Json<ServerView>, ApiError> {
    let existing = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;

    let slug = match &input.slug {
        Some(s) => {
            validate_slug(s)?;
            s.clone()
        }
        None => existing.slug.clone(),
    };
    let name = input.name.clone().unwrap_or_else(|| existing.name.clone());
    let transport = input.transport.unwrap_or(existing.transport);
    let auth_mode = input.auth_mode.unwrap_or(existing.auth_mode);
    // Secret semantics: an absent `auth` keeps the stored one; a present
    // `auth` replaces it wholesale. Values are never read back to the client.
    let mut auth = input
        .auth
        .clone()
        .unwrap_or_else(|| existing.auth_config.clone());
    // Explicit clear wins over both the supplied and the stored block;
    // token credentials live outside auth_config and stay untouched.
    if input.clear_oauth2 == Some(true) {
        auth.oauth2 = None;
    }
    let url = match &input.url {
        Some(u) => u.clone(),
        None => existing.url.clone(),
    };
    let command = match &input.command {
        Some(c) => c.clone(),
        None => existing.command.clone(),
    };
    let args = input.args.clone().unwrap_or_else(|| existing.args.clone());
    let env = input.env.clone().unwrap_or_else(|| existing.env.clone());
    let enabled = input.enabled.unwrap_or(existing.enabled);
    // Icon tri-state: absent keeps the stored icon, `null` clears it, an
    // object validates and replaces it. Validated before any write.
    let icon_change = match &input.icon {
        None => IconChange::Keep,
        Some(None) => IconChange::Clear,
        Some(Some(input_icon)) => IconChange::Set(&icon::parse(input_icon)?),
    };

    validate_auth(&state, auth_mode, &auth)?;

    let now = fmcp_core::datetime::now_rfc3339();
    let rec = McpServerRecord {
        id: id.clone(),
        slug,
        name,
        transport,
        url,
        command,
        args,
        env,
        auth_mode,
        auth_config: auth,
        enabled,
        created_at: existing.created_at,
        updated_at: now,
        verified_at: existing.verified_at,
    };
    validate_wiring(&rec, &state.cfg.upstream_allow_cidrs)?;
    state
        .mcp_servers_repo()
        .update_with_expected_auth_and_icon(&rec, &existing.auth_config, icon_change)
        .await?;
    apply_change(&state, &id, fmcp_mcp::manager::Change::Updated).await?;
    let stored = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| FmcpError::Internal("record vanished after update".into()))?;
    let meta = icon_meta(&state, &id).await?;
    Ok(Json(
        server_view(
            &state,
            &stored,
            effective_status(&state, &stored),
            meta.as_ref(),
        )
        .await?,
    ))
}

/// `PUT /api/mcp-servers/by-slug/{slug}` — catalog-facing update that
/// resolves the record by slug (the catalog's stable key) and applies the
/// same partial-update semantics as `update`.
pub async fn update_by_slug(
    State(state): State<AppState>,
    admin: AuthedAdmin,
    Path(slug): Path<String>,
    input: Json<ServerInput>,
) -> Result<Json<ServerView>, ApiError> {
    let existing = state
        .mcp_servers_repo()
        .get_by_slug(&slug)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {slug}"))))?;
    update(State(state), admin, Path(existing.id), input).await
}

/// Wire shape of `POST /api/mcp-servers/command-status` (preview probe
/// for a form that has not been saved yet).
#[derive(Debug, Deserialize)]
pub struct CommandStatusInput {
    pub transport: Option<Transport>,
    pub command: Option<String>,
}

/// `POST /api/mcp-servers/command-status` — non-fetching resolvability
/// probe for unsaved form input. A STDIO request without a command is a
/// `validation_error` 400, mirroring `validate_wiring`; any other
/// transport (or an absent one) probes the command when one is given
/// and otherwise reports `missing` without a command name. Never
/// downloads: the probe is stat/PATH only (`RuntimeService::check_command`).
pub async fn command_status(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Json(body): Json<CommandStatusInput>,
) -> Result<Json<fmcp_mcp::connect::runtime::CommandStatus>, ApiError> {
    let command = body.command.as_deref().filter(|c| !c.trim().is_empty());
    if body.transport == Some(Transport::Stdio) && command.is_none() {
        return Err(validation("command", "stdio transport requires a command"));
    }
    Ok(Json(match command {
        Some(command) => state.upstreams.runtime().check_command(command),
        None => fmcp_mcp::connect::runtime::CommandStatus {
            status: fmcp_mcp::connect::runtime::CommandAvailability::Missing,
            detail: "no command given".to_owned(),
        },
    }))
}

pub async fn delete(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let existing = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    state.mcp_servers_repo().delete(&id).await?;
    apply_change(&state, &existing.id, fmcp_mcp::manager::Change::Removed).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Upper bound on the supervisor ack after a disconnect respawn: the
/// status is re-read right after, so a stuck reconnect must not hold
/// the request. The ack only means "accepted", not "connected".
const DISCONNECT_ACK_TIMEOUT: Duration = Duration::from_secs(15);

/// `POST /api/mcp-servers/{id}/disconnect` - drop the stored credential
/// (OAuth token or API key value) and reconnect so the server parks in
/// `needs_reauth`. The server, its grants and its other auth config stay.
pub async fn disconnect(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<ServerView>, ApiError> {
    let existing = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    if existing.auth_mode == AuthMode::None {
        return Err(validation(
            "auth_mode",
            "server has no credential to disconnect",
        ));
    }

    // Stop the pending flow and the reconnect loop before touching the
    // credential, so neither can write it back (the generation fence in
    // OAuthFlow covers a save already in flight).
    state.oauth_flow().cancel_pending(&id).await;
    state.upstreams.quiesce(&id).await;

    match existing.auth_mode {
        AuthMode::OAuth2Code | AuthMode::OAuth2ClientCredentials => {
            let accounts = state.accounts_repo().list_for_server(&id).await?;
            for account in accounts {
                state
                    .oauth_flow()
                    .clear_account_credentials(&id, &account.id)
                    .await
                    .map_err(FmcpError::from)?;
            }
            state
                .oauth_flow()
                .clear_credentials(&id)
                .await
                .map_err(FmcpError::from)?;
        }
        AuthMode::ApiKey => {
            let mut cleared = existing.clone();
            cleared.auth_config.api_key = None;
            cleared.updated_at = fmcp_core::datetime::now_rfc3339();
            state
                .mcp_servers_repo()
                .update_with_expected_auth(&cleared, &existing.auth_config)
                .await?;
            let accounts = state.accounts_repo().list_for_server(&id).await?;
            for account in accounts {
                let mut secrets = state
                    .accounts_repo()
                    .secrets_for_account(&account.id)
                    .await?;
                if secrets.auth_config.api_key.is_some() {
                    secrets.auth_config.api_key = None;
                    state
                        .accounts_repo()
                        .update(
                            &account.id,
                            &UpdateAccount {
                                auth_config: Some(secrets.auth_config),
                                ..UpdateAccount::default()
                            },
                        )
                        .await?;
                }
            }
        }
        AuthMode::None => unreachable!("rejected above"),
    }

    // Re-register: a disabled record stays disabled; an enabled one
    // reconnects without the credential and parks in needs_reauth.
    apply_change(&state, &id, fmcp_mcp::manager::Change::Updated).await?;
    if existing.enabled {
        // Best effort: the status below is read regardless.
        let _ = state
            .upstreams
            .ack_reconnect(&id, DISCONNECT_ACK_TIMEOUT)
            .await;
    }
    let stored = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| FmcpError::Internal("record vanished after disconnect".into()))?;
    let status = effective_status(&state, &stored);
    let meta = icon_meta(&state, &id).await?;
    Ok(Json(
        server_view(&state, &stored, status, meta.as_ref()).await?,
    ))
}

/// `POST /:id/test` — force a fresh connect + list, report tool count.
pub async fn test_connection(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let rec = state
        .mcp_servers_repo()
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    // A disabled server cannot be probed.
    if !rec.enabled {
        return Err(validation("enabled", "server is disabled"));
    }
    // Force reconnect so the probe uses the current stored config.
    // A supervisor failure is reported in-band (`reconnect_error`,
    // stable client code only — never the raw detail) instead of being
    // swallowed: the status/tools snapshot below would otherwise claim
    // a healthy probe for a server that never reconnected.
    let reconnect_error = state
        .upstreams
        .reconnect_now(&id)
        .await
        .err()
        .map(|e| e.client_code().to_owned());
    let conn_status = state.upstreams.status(&id);
    // Wait briefly for the supervisor to reach a terminal-ish state.
    let mut status = conn_status;
    for _ in 0..50 {
        match status.as_ref() {
            Some(fmcp_mcp::types::ServerStatus::Connected { .. })
            | Some(fmcp_mcp::types::ServerStatus::NeedsReauth)
            | Some(fmcp_mcp::types::ServerStatus::Failed { .. }) => break,
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        status = state.upstreams.status(&id);
    }
    let tools_count = state.upstreams.tools(&id).map(|s| s.tools.len());
    // `rec.enabled` is true here (checked above), so the helper only
    // supplies `Connecting` when the poll saw no published status.
    let status = status.unwrap_or_else(|| effective_status(&state, &rec));
    let tools = tools_count.unwrap_or(match &status {
        fmcp_mcp::types::ServerStatus::Connected { tools, .. } => *tools,
        _ => 0,
    });
    Ok(Json(serde_json::json!({
        "status": status,
        "tools": tools,
        "reconnect_error": reconnect_error,
    })))
}

/// `GET /:id/tools` — layer-1 tool cache snapshot.
pub async fn tools(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<fmcp_mcp::types::ToolSnapshot>, ApiError> {
    if state.mcp_servers_repo().get(&id).await?.is_none() {
        return Err(ApiError::from(FmcpError::NotFound(format!(
            "mcp server {id}"
        ))));
    }
    match state.upstreams.tools(&id) {
        Some(snap) => Ok(Json(snap)),
        None => Err(ApiError::from(FmcpError::NotFound(format!(
            "tool snapshot for mcp server {id}"
        )))),
    }
}

/// `GET /:id/icon` — the stored icon bytes, authenticated only.
///
/// Headers are the security contract (ADR-004): `ETag` from the stored
/// sha256, immutable private caching, `nosniff`, and a sandbox CSP so an
/// SVG can never run script or fetch anything in the console origin.
pub async fn icon(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    let stored =
        state.server_icons_repo().get(&id).await?.ok_or_else(|| {
            ApiError::from(FmcpError::NotFound(format!("icon for mcp server {id}")))
        })?;
    let etag = axum::http::HeaderValue::from_str(&format!("\"{}\"", stored.sha256))
        .map_err(|_| FmcpError::Internal("icon etag not header-safe".into()))?;
    let etag_text = etag.to_str().unwrap_or_default().to_owned();
    let not_modified = headers
        .get(axum::http::header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').map(str::trim).any(|c| c == etag_text));
    let content_type = axum::http::HeaderValue::from_str(&stored.mime)
        .map_err(|_| FmcpError::Internal("icon mime not header-safe".into()))?;

    let mut response = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        (
            [
                (axum::http::header::CONTENT_TYPE, content_type),
                (axum::http::header::ETAG, etag.clone()),
            ],
            stored.bytes,
        )
            .into_response()
    };
    let out = response.headers_mut();
    out.insert(axum::http::header::ETAG, etag);
    out.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    out.insert(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    out.insert(
        axum::http::header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wiring_record(
        transport: Transport,
        url: Option<String>,
        command: Option<String>,
    ) -> McpServerRecord {
        McpServerRecord {
            id: "id".into(),
            slug: "s".into(),
            name: "n".into(),
            transport,
            url,
            command,
            args: Vec::new(),
            env: BTreeMap::new(),
            auth_mode: AuthMode::None,
            auth_config: AuthConfig::default(),
            enabled: false,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            verified_at: None,
        }
    }

    #[test]
    fn stdio_requires_command() {
        let rec = wiring_record(Transport::Stdio, None, None);
        assert!(validate_wiring(&rec, &[]).is_err());
    }

    #[test]
    fn http_requires_url() {
        let rec = wiring_record(Transport::StreamableHttp, None, None);
        assert!(validate_wiring(&rec, &[]).is_err());
    }

    #[test]
    fn upstream_http_non_loopback_rejected_all_modes() {
        // SEC-02: plain http to a public host is rejected for every auth
        // mode, including None (validate_wiring no longer skips it).
        assert!(validate_upstream_url("http://mcp.example.com/mcp", &[]).is_err());
        assert!(validate_upstream_url("http://203.0.113.10/mcp", &[]).is_err());
    }

    #[test]
    fn upstream_https_and_http_loopback_allowed() {
        assert!(validate_upstream_url("https://mcp.example.com/mcp", &[]).is_ok());
        assert!(validate_upstream_url("http://127.0.0.1:8080/mcp", &[]).is_ok());
        assert!(validate_upstream_url("http://localhost:8080/mcp", &[]).is_ok());
    }

    #[test]
    fn upstream_rejects_case_and_userinfo_bypasses() {
        assert!(validate_upstream_url("HTTP://mcp.example.com/mcp", &[]).is_err());
        assert!(validate_upstream_url("HtTp://mcp.example.com/mcp", &[]).is_err());
        // Userinfo trick: host is evil.example.com, not loopback.
        assert!(validate_upstream_url("http://127.0.0.1@evil.example.com/mcp", &[]).is_err());
        assert!(validate_upstream_url("HTTPS://mcp.example.com/mcp", &[]).is_ok());
        assert!(validate_upstream_url("HTTP://127.0.0.1:8080/mcp", &[]).is_ok());
        // Leading-whitespace bypass: downstream clients parse this as
        // plain http, so the check must trim before judging the scheme.
        assert!(validate_upstream_url("  http://mcp.example.com/mcp", &[]).is_err());
        assert!(validate_upstream_url("\thttp://mcp.example.com/mcp", &[]).is_err());
    }

    #[test]
    fn upstream_ssrf_non_global_rejected_unless_allowlisted() {
        // SEC-01: cloud metadata, link-local, private, CGNAT, documentation.
        for url in [
            "https://169.254.169.254/latest/meta-data/",
            "https://10.0.0.5/mcp",
            "https://192.168.1.10/mcp",
            "https://172.16.0.2/mcp",
            "https://100.64.0.1/mcp",
            "https://203.0.113.10/mcp",
            "https://[fe80::1]/mcp",
            "https://[fd00::1]/mcp",
        ] {
            assert!(validate_upstream_url(url, &[]).is_err(), "{url}");
        }
        // Allowlisted LAN range passes, including plain http on it.
        let allow: Vec<(std::net::IpAddr, u8)> = vec![("192.168.0.0".parse().unwrap(), 16)];
        assert!(validate_upstream_url("https://192.168.1.10/mcp", &allow).is_ok());
        assert!(validate_upstream_url("http://192.168.1.10/mcp", &allow).is_ok());
        // Non-allowlisted private stays rejected.
        assert!(validate_upstream_url("http://10.1.2.3/mcp", &allow).is_err());
    }

    #[test]
    fn loopback_host_detection() {
        use fmcp_core::net::is_loopback_host_of;
        assert!(is_loopback_host_of("http://127.0.0.1:9/mcp"));
        assert!(is_loopback_host_of("http://127.1.2.3/mcp"));
        assert!(is_loopback_host_of("http://[::1]:8080/mcp"));
        assert!(is_loopback_host_of("https://LOCALHOST/mcp"));
        assert!(!is_loopback_host_of("https://example.com/mcp"));
        assert!(!is_loopback_host_of("https://10.0.0.5/mcp"));
    }
}
