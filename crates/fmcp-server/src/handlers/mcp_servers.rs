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
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport, is_valid_slug};
use fmcp_store::{McpServerSummary, McpServersRepo};

use crate::api_error::ApiError;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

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
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// `McpServerSummary` + runtime supervisor status (plan 02 Task 6).
#[derive(Debug, Clone, Serialize)]
pub struct ServerView {
    #[serde(flatten)]
    pub summary: McpServerSummary,
    pub status: fmcp_mcp::types::ServerStatus,
}

pub(crate) fn now_rfc3339() -> Result<String, FmcpError> {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|e| FmcpError::Internal(format!("timestamp formatting failed: {e}")))
}

fn validation(field: &str, reason: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "validation_error",
        format!("validation error: {field}: {reason}"),
    )
}

/// Transport + wiring cross-checks (plan 02 Task 6 validation rules).
fn validate_wiring(input: &ServerInput, transport: Transport) -> Result<(), ApiError> {
    match transport {
        Transport::Stdio => {
            let has_command = input
                .command
                .as_ref()
                .is_some_and(|c| c.as_deref().is_some_and(|c| !c.trim().is_empty()));
            if !has_command {
                return Err(validation("command", "stdio transport requires a command"));
            }
            if input.url.as_ref().is_some_and(|u| u.is_some()) {
                return Err(validation("url", "stdio transport must not carry a url"));
            }
        }
        Transport::StreamableHttp | Transport::Sse => {
            let url = input
                .url
                .as_ref()
                .and_then(|u| u.as_deref())
                .filter(|u| !u.trim().is_empty());
            let Some(url) = url else {
                return Err(validation("url", "http(s) transport requires a url"));
            };
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(validation("url", "must use the http(s) scheme"));
            }
            // Partial PUTs carry `command: Some(None)` when the record has
            // none; only a non-empty command is a contradiction.
            if input
                .command
                .as_ref()
                .and_then(|c| c.as_deref())
                .is_some_and(|c| !c.trim().is_empty())
            {
                return Err(validation(
                    "command",
                    "http(s) transport must not carry a command",
                ));
            }
        }
    }
    Ok(())
}

fn validate_auth(state: &AppState, auth_mode: AuthMode, auth: &AuthConfig) -> Result<(), ApiError> {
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
            Ok(())
        }
        AuthMode::OAuth2Code => {
            let Some(o) = &auth.oauth2 else {
                return Err(validation("auth.oauth2", "oauth2 config required"));
            };
            if o.client_id.trim().is_empty() {
                return Err(validation("auth.oauth2.client_id", "client_id required"));
            }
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
            Ok(())
        }
    }
}

fn repo(state: &AppState) -> McpServersRepo {
    // The manager already holds a repo; build a cheap handle for handler
    // writes over the same pool + crypto.
    state.mcp_servers_repo()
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

pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
) -> Result<Json<Vec<ServerView>>, ApiError> {
    let records = repo(&state).list().await?;
    let views: Vec<ServerView> = records
        .iter()
        .map(|rec| ServerView {
            summary: McpServersRepo::redacted(rec),
            status: state.upstreams.status(&rec.id).unwrap_or(if rec.enabled {
                fmcp_mcp::types::ServerStatus::Connecting
            } else {
                fmcp_mcp::types::ServerStatus::Disabled
            }),
        })
        .collect();
    Ok(Json(views))
}

pub async fn get(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<ServerView>, ApiError> {
    let rec = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    let status = state.upstreams.status(&id).unwrap_or(if rec.enabled {
        fmcp_mcp::types::ServerStatus::Connecting
    } else {
        fmcp_mcp::types::ServerStatus::Disabled
    });
    Ok(Json(ServerView {
        summary: McpServersRepo::redacted(&rec),
        status,
    }))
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
    if !is_valid_slug(&slug) {
        return Err(validation(
            "slug",
            "must be [a-z0-9-]{1,40}, no double hyphen",
        ));
    }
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
    let auth = input.auth.clone().unwrap_or_default();
    validate_wiring(&input, transport)?;
    validate_auth(&state, auth_mode, &auth)?;

    let now = now_rfc3339()?;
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
    let id = rec.id.clone();
    repo(&state).insert(&rec).await?;
    apply_change(&state, &id, fmcp_mcp::manager::Change::Added).await?;
    let stored = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| FmcpError::Internal("record vanished after insert".into()))?;
    Ok((
        StatusCode::CREATED,
        Json(ServerView {
            summary: McpServersRepo::redacted(&stored),
            status: state
                .upstreams
                .status(&id)
                .unwrap_or(fmcp_mcp::types::ServerStatus::Connecting),
        }),
    )
        .into_response())
}

pub async fn update(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
    Json(input): Json<ServerInput>,
) -> Result<Json<ServerView>, ApiError> {
    let existing = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;

    let slug = match &input.slug {
        Some(s) => {
            if !is_valid_slug(s) {
                return Err(validation(
                    "slug",
                    "must be [a-z0-9-]{1,40}, no double hyphen",
                ));
            }
            s.clone()
        }
        None => existing.slug.clone(),
    };
    let name = input.name.clone().unwrap_or_else(|| existing.name.clone());
    let transport = input.transport.unwrap_or(existing.transport);
    let auth_mode = input.auth_mode.unwrap_or(existing.auth_mode);
    // Secret semantics: an absent `auth` keeps the stored one; a present
    // `auth` replaces it wholesale. Values are never read back to the client.
    let auth = input
        .auth
        .clone()
        .unwrap_or_else(|| existing.auth_config.clone());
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

    let wiring_input = ServerInput {
        slug: Some(slug.clone()),
        name: Some(name.clone()),
        transport: Some(transport),
        url: Some(url.clone()),
        command: Some(command.clone()),
        args: Some(args.clone()),
        env: Some(env.clone()),
        auth_mode: Some(auth_mode),
        auth: Some(auth.clone()),
        enabled: Some(enabled),
    };
    validate_wiring(&wiring_input, transport)?;
    validate_auth(&state, auth_mode, &auth)?;

    let now = now_rfc3339()?;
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
    repo(&state).update(&rec).await?;
    apply_change(&state, &id, fmcp_mcp::manager::Change::Updated).await?;
    let stored = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| FmcpError::Internal("record vanished after update".into()))?;
    Ok(Json(ServerView {
        summary: McpServersRepo::redacted(&stored),
        status: state.upstreams.status(&id).unwrap_or(if stored.enabled {
            fmcp_mcp::types::ServerStatus::Connecting
        } else {
            fmcp_mcp::types::ServerStatus::Disabled
        }),
    }))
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
    let existing = repo(&state)
        .get_by_slug(&slug)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {slug}"))))?;
    update(State(state), admin, Path(existing.id), input).await
}

pub async fn delete(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let existing = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    repo(&state).delete(&id).await?;
    apply_change(&state, &existing.id, fmcp_mcp::manager::Change::Removed).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /:id/test` — force a fresh connect + list, report tool count.
pub async fn test_connection(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let rec = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    // A disabled server cannot be probed.
    if !rec.enabled {
        return Err(validation("enabled", "server is disabled"));
    }
    // Force reconnect so the probe uses the current stored config.
    let _ = state.upstreams.reconnect_now(&id).await;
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
    let status = status.unwrap_or(fmcp_mcp::types::ServerStatus::Connecting);
    let tools = tools_count.unwrap_or(match &status {
        fmcp_mcp::types::ServerStatus::Connected { tools, .. } => *tools,
        _ => 0,
    });
    Ok(Json(
        serde_json::json!({ "status": status, "tools": tools }),
    ))
}

/// `GET /:id/tools` — layer-1 tool cache snapshot.
pub async fn tools(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<fmcp_mcp::types::ToolSnapshot>, ApiError> {
    if repo(&state).get(&id).await?.is_none() {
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

/// `POST /:id/oauth/authorize` → `{ authorize_url }`.
pub async fn oauth_authorize(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let rec = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    if rec.auth_config.oauth2.is_none() {
        return Err(validation("auth_mode", "server is not oauth2"));
    }
    let pending = state
        .oauth_flow()
        .begin_code_flow(&rec, &id)
        .await
        .map_err(FmcpError::from)?;
    Ok(Json(
        serde_json::json!({ "authorize_url": pending.authorize_url }),
    ))
}

/// `GET /:id/oauth/callback?code=&state=` → 302 to the UI.
pub async fn oauth_callback(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::extract::RawQuery(raw_query): axum::extract::RawQuery,
) -> Result<Response, ApiError> {
    let query = raw_query.unwrap_or_default();
    let mut code = None;
    let mut flow_state = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = Some(v.to_owned()),
                "state" => flow_state = Some(v.to_owned()),
                _ => {}
            }
        }
    }
    let code = code.ok_or_else(|| validation("code", "required"))?;
    let flow_state = flow_state.ok_or_else(|| validation("state", "required"))?;
    let rec = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    let pending = state
        .oauth_flow()
        .pending_for(&id)
        .await
        .ok_or_else(|| validation("state", "no pending flow"))?;
    state
        .oauth_flow()
        .complete_code_flow(pending, &id, &code, &flow_state)
        .await
        .map_err(FmcpError::from)?;
    let _ = rec;
    // Back to the servers page; the UI refetches and sees the new status.
    Ok((
        StatusCode::FOUND,
        [("Location", "/workspace/servers?reauth=ok")],
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wiring_input(
        transport: Transport,
        url: Option<String>,
        command: Option<String>,
    ) -> ServerInput {
        ServerInput {
            slug: Some("s".into()),
            name: Some("n".into()),
            transport: Some(transport),
            url: Some(url),
            command: Some(command),
            args: None,
            env: None,
            auth_mode: Some(AuthMode::None),
            auth: None,
            enabled: Some(false),
        }
    }

    #[test]
    fn stdio_requires_command() {
        let input = wiring_input(Transport::Stdio, None, None);
        assert!(validate_wiring(&input, Transport::Stdio).is_err());
    }

    #[test]
    fn http_requires_url() {
        let input = wiring_input(Transport::StreamableHttp, None, None);
        assert!(validate_wiring(&input, Transport::StreamableHttp).is_err());
    }
}
