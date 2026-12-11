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

pub mod oauth;

pub use oauth::{oauth_authorize, oauth_callback};

/// RFC3339 timestamp for `created_at`/`updated_at` (core batch:
/// `fmcp_core::datetime::now_rfc3339`); kept as a local alias so handler
/// bodies stay unchanged.
pub(crate) fn now_rfc3339() -> Result<String, FmcpError> {
    Ok(fmcp_core::datetime::now_rfc3339())
}

use crate::middleware::{host_of_url, ip_in_cidrs, is_global_ip};

/// True for loopback hosts (`localhost`, `127.0.0.0/8`, `::1`).
pub(crate) fn is_loopback_host_of(url: &str) -> bool {
    let Some(host) = host_of_url(url) else {
        return false;
    };
    if host == "localhost" || host == "[::1]" || host == "::1" {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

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
    let url = url.trim();
    if !(url_scheme_is_http(url) || url_scheme_is_https(url)) {
        return Err(validation(field, "must use the http(s) scheme"));
    }
    if url_scheme_is_http(url) && !is_loopback_host_of(url) {
        let ip_ok = host_of_url(url)
            .and_then(|h| h.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
            .is_some_and(|ip| ip_in_cidrs(ip, allow_cidrs));
        if !ip_ok {
            return Err(validation(
                field,
                "must use https (http allowed only on loopback hosts)",
            ));
        }
    }
    check_host_global_field(field, url, allow_cidrs)
}

fn check_host_global_field(
    field: &str,
    url: &str,
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<(), ApiError> {
    let Some(host) = host_of_url(url) else {
        return Err(validation(field, "missing host"));
    };
    let bare = host.trim_matches(['[', ']']);
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        if ip.is_loopback() || ip_in_cidrs(ip, allow_cidrs) {
            return Ok(());
        }
        if !is_global_ip(ip) {
            return Err(validation(
                field,
                "host must be a global address (private/link-local/metadata ranges rejected; use upstream_allow_cidrs for LAN upstreams)",
            ));
        }
    }
    Ok(())
}

/// True when `url` carries the `http` scheme (any ASCII case).
fn url_scheme_is_http(url: &str) -> bool {
    url.get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("http:"))
        && url.get(5..7).is_some_and(|s| s == "//")
}

/// True when `url` carries the `https` scheme (any ASCII case).
fn url_scheme_is_https(url: &str) -> bool {
    url.get(..6)
        .is_some_and(|s| s.eq_ignore_ascii_case("https:"))
        && url.get(6..8).is_some_and(|s| s == "//")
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

fn validation(field: &str, reason: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "validation_error",
        format!("validation error: {field}: {reason}"),
    )
}

/// Transport + wiring cross-checks (plan 02 Task 6 validation rules).
fn validate_wiring(
    input: &ServerInput,
    transport: Transport,
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<(), ApiError> {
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
            validate_upstream_url(url, allow_cidrs)?;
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
    validate_wiring(&input, transport, &state.cfg.upstream_allow_cidrs)?;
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
    validate_wiring(&wiring_input, transport, &state.cfg.upstream_allow_cidrs)?;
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
    let status = status.unwrap_or(fmcp_mcp::types::ServerStatus::Connecting);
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
        assert!(validate_wiring(&input, Transport::Stdio, &[]).is_err());
    }

    #[test]
    fn http_requires_url() {
        let input = wiring_input(Transport::StreamableHttp, None, None);
        assert!(validate_wiring(&input, Transport::StreamableHttp, &[]).is_err());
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
        assert!(is_loopback_host_of("http://127.0.0.1:9/mcp"));
        assert!(is_loopback_host_of("http://127.1.2.3/mcp"));
        assert!(is_loopback_host_of("http://[::1]:8080/mcp"));
        assert!(is_loopback_host_of("https://LOCALHOST/mcp"));
        assert!(!is_loopback_host_of("https://example.com/mcp"));
        assert!(!is_loopback_host_of("https://10.0.0.5/mcp"));
    }
}
