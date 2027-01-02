//! REST handlers for per-server accounts (`/api/mcp-servers/{id}/accounts`).
//!
//! Account views never carry sealed credential values: only summaries and
//! names. Create/edit/delete are the first vertical slice of multi-account;
//! supervisor wiring and per-account health land in U16.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use fmcp_core::error::FmcpError;
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, ServerStatus};
use fmcp_store::{Account, AccountsRepo, NewAccount, UpdateAccount};

use crate::api_error::{ApiError, validation};
use crate::handlers::mcp_servers::validate_auth;
use crate::middleware::AuthedAdmin;
use crate::state::AppState;

/// Secret-free OAuth client summary for an account.
#[derive(Debug, Clone, Serialize)]
pub struct AccountOAuthView {
    pub configured: bool,
    pub client_id: Option<String>,
    pub has_client_secret: bool,
    pub authorize_url: Option<String>,
    pub token_url: Option<String>,
    pub scopes: Vec<String>,
}

/// Wire shape of one account: never includes credential values.
#[derive(Debug, Clone, Serialize)]
pub struct AccountView {
    pub id: String,
    pub server_id: String,
    pub name: String,
    pub handle: String,
    pub email: Option<String>,
    pub is_primary: bool,
    pub enabled: bool,
    pub status: &'static str,
    pub oauth: Option<AccountOAuthView>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct AccountInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub email: Option<Option<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub auth: Option<AuthConfig>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub clear_oauth2: Option<bool>,
    #[serde(default)]
    pub handle: Option<String>,
}

fn double_option<'de, D, T>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}

fn accounts_repo(state: &AppState) -> AccountsRepo {
    state.accounts_repo()
}

async fn server_or_404(state: &AppState, id: &str) -> Result<McpServerRecord, ApiError> {
    state
        .mcp_servers_repo()
        .get(id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))
}

pub(crate) fn account_status(
    state: &AppState,
    rec: &McpServerRecord,
    account: &Account,
) -> &'static str {
    if !account.enabled || !rec.enabled {
        return "disabled";
    }
    match state.upstreams.status_for_account(&account.id) {
        Some(ServerStatus::Disabled) => "disabled",
        // No supervisor row means the account was saved but never applied
        // (e.g. a failed spawn): reporting "connecting" would show a spinner
        // forever, so it reads as unavailable instead.
        Some(ServerStatus::Connecting) => "connecting",
        None => "unavailable",
        Some(ServerStatus::Connected { .. }) => "connected",
        Some(ServerStatus::Reconnecting { .. }) => "reconnecting",
        Some(ServerStatus::NeedsReauth) => "needs_reauth",
        Some(ServerStatus::Failed { .. }) => "unavailable",
    }
}

async fn account_view(
    state: &AppState,
    rec: &McpServerRecord,
    account: Account,
) -> Result<AccountView, ApiError> {
    let oauth = match rec.auth_mode {
        AuthMode::OAuth2Code | AuthMode::OAuth2ClientCredentials => {
            let secrets = accounts_repo(state)
                .secrets_for_account(&account.id)
                .await?;
            let oauth = secrets.auth_config.oauth2;
            Some(AccountOAuthView {
                configured: oauth.is_some(),
                client_id: oauth
                    .as_ref()
                    .map(|o| o.client_id.clone())
                    .filter(|id| !id.is_empty()),
                has_client_secret: oauth
                    .as_ref()
                    .and_then(|o| o.client_secret.as_deref())
                    .is_some_and(|s| !s.is_empty()),
                authorize_url: oauth.as_ref().and_then(|o| o.authorize_url.clone()),
                token_url: oauth.as_ref().and_then(|o| o.token_url.clone()),
                scopes: oauth.as_ref().map(|o| o.scopes.clone()).unwrap_or_default(),
            })
        }
        AuthMode::None | AuthMode::ApiKey => None,
    };
    let status = account_status(state, rec, &account);
    Ok(AccountView {
        id: account.id,
        server_id: account.server_id,
        name: account.name,
        handle: account.handle,
        email: account.email,
        is_primary: account.is_primary,
        enabled: account.enabled,
        status,
        oauth,
        created_at: account.created_at,
        updated_at: account.updated_at,
    })
}

fn validate_name_field(name: Option<&str>) -> Result<String, ApiError> {
    name.map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| validation("name", "required"))
}

fn reject_handle(input: &AccountInput) -> Result<(), ApiError> {
    if input.handle.is_some() {
        return Err(validation("handle", "immutable"));
    }
    Ok(())
}

/// `GET /api/mcp-servers/{id}/accounts`
pub async fn list(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<Json<Vec<AccountView>>, ApiError> {
    let rec = server_or_404(&state, &id).await?;
    let accounts = accounts_repo(&state).list_for_server(&id).await?;
    let mut views = Vec::with_capacity(accounts.len());
    for account in accounts {
        views.push(account_view(&state, &rec, account).await?);
    }
    Ok(Json(views))
}

/// `GET /api/mcp-servers/{id}/accounts/{account_id}`
pub async fn get(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path((id, account_id)): Path<(String, String)>,
) -> Result<Json<AccountView>, ApiError> {
    let rec = server_or_404(&state, &id).await?;
    let account = accounts_repo(&state)
        .get_for_server(&id, &account_id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("account {account_id}"))))?;
    Ok(Json(account_view(&state, &rec, account).await?))
}

/// `POST /api/mcp-servers/{id}/accounts`
pub async fn create(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
    Json(input): Json<AccountInput>,
) -> Result<Response, ApiError> {
    let rec = server_or_404(&state, &id).await?;
    reject_handle(&input)?;
    let name = validate_name_field(input.name.as_deref())?;
    let repo = accounts_repo(&state);
    if rec.auth_mode == AuthMode::None && !repo.list_for_server(&id).await?.is_empty() {
        return Err(validation(
            "account",
            "no-auth servers support a single account",
        ));
    }
    let auth = input.auth.unwrap_or_default();
    validate_auth(&state, rec.auth_mode, &auth)?;
    let account = repo
        .insert(&NewAccount {
            server_id: id,
            name,
            email: input.email.flatten(),
            enabled: input.enabled.unwrap_or(true),
            auth_config: auth,
            env: input.env.unwrap_or_default(),
        })
        .await?;
    super::apply_account_change(&state, &account.id, fmcp_mcp::manager::Change::Added).await?;
    let view = account_view(&state, &rec, account).await?;
    Ok((StatusCode::CREATED, Json(view)).into_response())
}

/// `PUT /api/mcp-servers/{id}/accounts/{account_id}`
pub async fn update(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path((id, account_id)): Path<(String, String)>,
    Json(input): Json<AccountInput>,
) -> Result<Json<AccountView>, ApiError> {
    let rec = server_or_404(&state, &id).await?;
    reject_handle(&input)?;
    let repo = accounts_repo(&state);
    let account = repo
        .get_for_server(&id, &account_id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("account {account_id}"))))?;
    let name = match input.name.as_deref() {
        Some(_) => Some(validate_name_field(input.name.as_deref())?),
        None => None,
    };
    if input.enabled == Some(false) && account.is_primary && rec.enabled {
        return Err(validation(
            "enabled",
            "primary account cannot be disabled while the server is enabled",
        ));
    }
    let mut auth_update = input.auth;
    if input.clear_oauth2 == Some(true) {
        let mut cfg = match auth_update.take() {
            Some(cfg) => cfg,
            None => repo.secrets_for_account(&account.id).await?.auth_config,
        };
        cfg.oauth2 = None;
        auth_update = Some(cfg);
    }
    if let Some(cfg) = &auth_update {
        validate_auth(&state, rec.auth_mode, cfg)?;
    }
    let updated = repo
        .update(
            &account.id,
            &UpdateAccount {
                name,
                email: input.email,
                enabled: input.enabled,
                auth_config: auth_update,
                env: input.env,
            },
        )
        .await?;
    let change = if updated.enabled {
        fmcp_mcp::manager::Change::Updated
    } else {
        fmcp_mcp::manager::Change::Disabled
    };
    super::apply_account_change(&state, &updated.id, change).await?;
    Ok(Json(account_view(&state, &rec, updated).await?))
}

/// `DELETE /api/mcp-servers/{id}/accounts/{account_id}`
pub async fn delete(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path((id, account_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let _rec = server_or_404(&state, &id).await?;
    let repo = accounts_repo(&state);
    let account = repo
        .get_for_server(&id, &account_id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("account {account_id}"))))?;
    if account.is_primary {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "primary_account",
            "The primary account cannot be deleted.",
        ));
    }
    repo.delete(&account.id).await?;
    super::apply_account_change(&state, &account.id, fmcp_mcp::manager::Change::Removed).await?;
    Ok(StatusCode::NO_CONTENT)
}
