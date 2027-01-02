//! Store for the upstream MCP registry (`mcp_servers`).
//!
//! Plain wiring fields (slug, transport, url, command) are stored readable;
//! anything secret-bearing (`env`, `auth_config`) is serialized to JSON and
//! sealed with AES-256-GCM via [`Crypto`] — the DB only sees ciphertext. This
//! module is the sole place touching `encrypt`/`decrypt` for the registry.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use fmcp_core::crypto::Crypto;
use fmcp_core::error::FmcpError;
use fmcp_mcp::types::{
    ApiKeyLocation, AuthConfig, AuthMode, McpServerRecord, OAuth2Auth, is_valid_slug,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::map_db_error;
use crate::server_icons::IconChange;
use crate::slug_registry::TargetKind;

/// A record stripped of every secret value. `env` collapses to key *names* and
/// `auth_config` to an [`AuthSummary`]. Safe to serialize to clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerSummary {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub transport: fmcp_mcp::types::Transport,
    pub url: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env_keys: Vec<String>,
    pub auth_mode: AuthMode,
    pub auth: AuthSummary,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
    pub verified_at: Option<String>,
}

/// Secret-free view of `AuthConfig`: booleans and names only, never values.
/// `auth_mode` lives once on `McpServerSummary`, not duplicated here (D14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSummary {
    pub has_api_key: bool,
    pub api_key_location: Option<ApiKeyLocation>,
    pub api_key_header: Option<String>,
    pub has_oauth_client_secret: bool,
    pub oauth_client_id: Option<String>,
    pub header_names: Vec<String>,
}

/// Payload sealed into `auth_config_enc` (auth config JSON, encrypted).

#[derive(Clone)]
pub struct McpServersRepo {
    pool: SqlitePool,
    crypto: Arc<Crypto>,
}

const COLUMNS: &str = "s.id, s.slug, s.name, s.transport, s.url, s.command, s.args_json, \
     s.auth_mode, s.enabled, s.created_at, s.updated_at, s.verified_at, \
     a.id AS primary_account_id, a.auth_config_enc, a.env_enc";

const FROM_SERVERS: &str = "FROM mcp_servers s LEFT JOIN mcp_server_accounts a \
     ON a.server_id = s.id AND a.is_primary = 1";

/// Raw decrypted-capable row: server metadata plus the primary account's
/// sealed columns (ciphertext; absent when the row has no primary account).
struct Row {
    id: String,
    slug: String,
    name: String,
    transport: String,
    url: Option<String>,
    command: Option<String>,
    args_json: String,
    auth_mode: String,
    enabled: i64,
    created_at: String,
    updated_at: String,
    verified_at: Option<String>,
    primary_account_id: Option<String>,
    auth_config_enc: Option<String>,
    env_enc: Option<String>,
}

impl sqlx::FromRow<'_, sqlx::sqlite::SqliteRow> for Row {
    fn from_row(row: &sqlx::sqlite::SqliteRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        Ok(Row {
            id: row.try_get("id")?,
            slug: row.try_get("slug")?,
            name: row.try_get("name")?,
            transport: row.try_get("transport")?,
            url: row.try_get("url")?,
            command: row.try_get("command")?,
            args_json: row.try_get("args_json")?,
            auth_mode: row.try_get("auth_mode")?,
            enabled: row.try_get("enabled")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
            verified_at: row.try_get("verified_at")?,
            primary_account_id: row.try_get("primary_account_id")?,
            auth_config_enc: row.try_get("auth_config_enc")?,
            env_enc: row.try_get("env_enc")?,
        })
    }
}

/// Deserialize one string-valued wire enum from the DB (DR14). `label` names
/// the enum in both error messages.
fn from_wire<T: serde::de::DeserializeOwned>(wire: &str, label: &str) -> Result<T, FmcpError> {
    serde_json::from_value(serde_json::Value::String(wire.to_string()))
        .map_err(|_| FmcpError::Storage(format!("unknown {label} in DB: {wire}")))
}

/// Serialize one string-valued wire enum for the DB (DR14). `label` names the
/// enum in the error message.
fn to_wire<T: Serialize>(value: T, label: &str) -> Result<String, FmcpError> {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| match v {
            serde_json::Value::String(s) => Some(s),
            _ => None,
        })
        .ok_or_else(|| FmcpError::Internal(format!("{label} serialization failed")))
}

fn wire_to_transport(wire: &str) -> Result<fmcp_mcp::types::Transport, FmcpError> {
    from_wire(wire, "transport")
}

fn wire_to_auth_mode(wire: &str) -> Result<AuthMode, FmcpError> {
    from_wire(wire, "auth mode")
}

fn transport_to_wire(t: fmcp_mcp::types::Transport) -> Result<String, FmcpError> {
    to_wire(t, "transport")
}

fn auth_mode_to_wire(a: AuthMode) -> Result<String, FmcpError> {
    to_wire(a, "auth mode")
}

impl McpServersRepo {
    pub fn new(pool: SqlitePool, crypto: Arc<Crypto>) -> Self {
        Self { pool, crypto }
    }

    /// Shared pool accessor (sibling repos and tests).
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    fn accounts(&self) -> crate::AccountsRepo {
        crate::AccountsRepo::new(self.pool.clone(), self.crypto.clone())
    }

    fn args_json(rec: &McpServerRecord) -> Result<String, FmcpError> {
        serde_json::to_string(&rec.args)
            .map_err(|e| FmcpError::Internal(format!("args serialization failed: {e}")))
    }

    fn row_to_record(&self, row: &Row) -> Result<McpServerRecord, FmcpError> {
        let (auth_config, env) = match row.primary_account_id.as_deref() {
            Some(account_id) => {
                let secrets = self.accounts().unseal_stored(
                    account_id,
                    row.auth_config_enc.as_deref().unwrap_or(""),
                    row.env_enc.as_deref().unwrap_or(""),
                )?;
                (secrets.auth_config, secrets.env)
            }
            None => (AuthConfig::default(), BTreeMap::new()),
        };
        let args: Vec<String> = serde_json::from_str(&row.args_json)
            .map_err(|e| FmcpError::Storage(format!("stored args malformed: {e}")))?;
        Ok(McpServerRecord {
            id: row.id.clone(),
            slug: row.slug.clone(),
            name: row.name.clone(),
            transport: wire_to_transport(&row.transport)?,
            url: row.url.clone(),
            command: row.command.clone(),
            args,
            env,
            auth_mode: wire_to_auth_mode(&row.auth_mode)?,
            auth_config,
            enabled: row.enabled != 0,
            created_at: row.created_at.clone(),
            updated_at: row.updated_at.clone(),
            verified_at: row.verified_at.clone(),
        })
    }

    fn row_to_metadata_record(&self, row: &Row) -> Result<McpServerRecord, FmcpError> {
        let args: Vec<String> = serde_json::from_str(&row.args_json)
            .map_err(|e| FmcpError::Storage(format!("stored args malformed: {e}")))?;
        Ok(McpServerRecord {
            id: row.id.clone(),
            slug: row.slug.clone(),
            name: row.name.clone(),
            transport: wire_to_transport(&row.transport)?,
            url: row.url.clone(),
            command: row.command.clone(),
            args,
            env: BTreeMap::new(),
            auth_mode: wire_to_auth_mode(&row.auth_mode)?,
            auth_config: AuthConfig::default(),
            enabled: row.enabled != 0,
            created_at: row.created_at.clone(),
            updated_at: row.updated_at.clone(),
            verified_at: row.verified_at.clone(),
        })
    }

    /// Insert a new record without an icon.
    pub async fn insert(&self, rec: &McpServerRecord) -> Result<(), FmcpError> {
        self.insert_with_icon(rec, IconChange::Keep).await
    }

    /// Insert a new record. Slug syntax is validated up front; the row, its
    /// `endpoint_slugs` claim and the optional `icon` land in one
    /// transaction, so a slug owned by any server or virtual MCP is
    /// [`FmcpError::Conflict`] and leaves nothing behind.
    pub async fn insert_with_icon(
        &self,
        rec: &McpServerRecord,
        icon: IconChange<'_>,
    ) -> Result<(), FmcpError> {
        if !is_valid_slug(&rec.slug) {
            return Err(FmcpError::Storage(format!("invalid slug: {}", rec.slug)));
        }
        let args_json = Self::args_json(rec)?;
        let transport = transport_to_wire(rec.transport)?;
        let auth_mode = auth_mode_to_wire(rec.auth_mode)?;
        crate::immediate_tx(self.pool(), async |tx| {
            sqlx::query(
                "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, \
                 auth_mode, enabled, created_at, updated_at, verified_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&rec.id)
            .bind(&rec.slug)
            .bind(&rec.name)
            .bind(&transport)
            .bind(&rec.url)
            .bind(&rec.command)
            .bind(&args_json)
            .bind(&auth_mode)
            .bind(i64::from(rec.enabled))
            .bind(&rec.created_at)
            .bind(&rec.updated_at)
            .bind(&rec.verified_at)
            .execute(&mut **tx)
            .await
            .map_err(map_db_error)?;
            crate::slug_registry::claim(tx, &rec.slug, TargetKind::Server, &rec.id).await?;
            crate::server_icons::write(tx, &rec.id, icon).await?;
            let accounts = crate::AccountsRepo::new(self.pool.clone(), self.crypto.clone());
            accounts
                .insert_on_tx(
                    tx,
                    &crate::NewAccount {
                        server_id: rec.id.clone(),
                        name: rec.name.clone(),
                        email: None,
                        enabled: rec.enabled,
                        auth_config: rec.auth_config.clone(),
                        env: rec.env.clone(),
                    },
                    true,
                )
                .await?;
            Ok(())
        })
        .await
    }

    /// Overwrite an existing record by `id` without touching its icon;
    /// unknown id → [`FmcpError::NotFound`]. A slug change that collides
    /// surfaces as [`FmcpError::Conflict`].
    pub async fn update(&self, rec: &McpServerRecord) -> Result<(), FmcpError> {
        self.update_with_expected_auth(rec, &rec.auth_config).await
    }

    /// Update a record only while its auth config still matches the version
    /// observed by the caller. This prevents stale full-record writes from
    /// reverting a DCR/manual-client change made after that read.
    pub async fn update_with_expected_auth(
        &self,
        rec: &McpServerRecord,
        expected_auth: &AuthConfig,
    ) -> Result<(), FmcpError> {
        self.update_with_expected_auth_and_icon(rec, expected_auth, IconChange::Keep)
            .await
    }

    /// [`Self::update_with_expected_auth`] that also writes `icon` in the
    /// same transaction as the row and its slug claim.
    pub async fn update_with_expected_auth_and_icon(
        &self,
        rec: &McpServerRecord,
        expected_auth: &AuthConfig,
        icon: IconChange<'_>,
    ) -> Result<(), FmcpError> {
        if !is_valid_slug(&rec.slug) {
            return Err(FmcpError::Storage(format!("invalid slug: {}", rec.slug)));
        }
        let args_json = Self::args_json(rec)?;
        let transport = transport_to_wire(rec.transport)?;
        let auth_mode = auth_mode_to_wire(rec.auth_mode)?;
        // The primary account is the credential authority: compare its auth
        // config, update the server metadata, then mirror the new secrets
        // and slug/icon claims in one transaction.
        crate::immediate_tx(self.pool(), async |tx| {
            let current: Option<(Option<String>, Option<String>)> = sqlx::query_as(
                "SELECT a.id, a.auth_config_enc FROM mcp_servers s \
                 LEFT JOIN mcp_server_accounts a \
                 ON a.server_id = s.id AND a.is_primary = 1 \
                 WHERE s.id = ?",
            )
            .bind(&rec.id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(FmcpError::Database)?;
            let (primary_id, auth_enc) =
                current.ok_or_else(|| FmcpError::NotFound(format!("mcp server {}", rec.id)))?;
            let current_auth: AuthConfig = match primary_id.as_deref() {
                Some(account_id) => {
                    self.accounts()
                        .unseal_stored(account_id, auth_enc.as_deref().unwrap_or(""), "")?
                        .auth_config
                }
                None => AuthConfig::default(),
            };
            if &current_auth != expected_auth {
                return Err(FmcpError::Conflict(format!(
                    "mcp server {} auth configuration changed concurrently; reload before updating",
                    rec.id
                )));
            }
            sqlx::query(
                "UPDATE mcp_servers SET slug = ?, name = ?, transport = ?, url = ?, command = ?, \
                 args_json = ?, auth_mode = ?, enabled = ?, updated_at = ?, verified_at = ? \
                 WHERE id = ?",
            )
            .bind(&rec.slug)
            .bind(&rec.name)
            .bind(&transport)
            .bind(&rec.url)
            .bind(&rec.command)
            .bind(&args_json)
            .bind(&auth_mode)
            .bind(i64::from(rec.enabled))
            .bind(&rec.updated_at)
            .bind(&rec.verified_at)
            .bind(&rec.id)
            .execute(&mut **tx)
            .await
            .map_err(map_db_error)?;
            crate::slug_registry::rename(tx, &rec.slug, TargetKind::Server, &rec.id).await?;
            crate::server_icons::write(tx, &rec.id, icon).await?;
            self.accounts()
                .mirror_primary_on_tx(
                    tx,
                    &rec.id,
                    &rec.name,
                    rec.enabled,
                    &rec.auth_config,
                    &rec.env,
                )
                .await?;
            Ok(())
        })
        .await
    }

    pub async fn delete(&self, id: &str) -> Result<(), FmcpError> {
        // The registry row goes with the target so the word becomes
        // reusable in the same transaction.
        crate::immediate_tx(self.pool(), async |tx| {
            sqlx::query("DELETE FROM mcp_servers WHERE id = ?")
                .bind(id)
                .execute(&mut **tx)
                .await
                .map_err(FmcpError::Database)?;
            crate::slug_registry::release(tx, TargetKind::Server, id).await?;
            Ok(())
        })
        .await
    }

    pub async fn get(&self, id: &str) -> Result<Option<McpServerRecord>, FmcpError> {
        let sql = format!("SELECT {COLUMNS} {FROM_SERVERS} WHERE s.id = ?");
        let row: Option<Row> = sqlx::query_as(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        row.map(|r| self.row_to_record(&r)).transpose()
    }

    /// Records for `ids`, keyed by id, one `IN (...)` query (chunked so a
    /// large union key cannot exceed SQLite's bind-variable limit).
    /// Unknown ids are absent from the map.
    pub async fn get_many(
        &self,
        ids: &[String],
    ) -> Result<std::collections::HashMap<String, McpServerRecord>, FmcpError> {
        /// Conservative bind-variable budget (SQLite's floor is 999).
        const CHUNK: usize = 500;
        let mut out = std::collections::HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(CHUNK) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!("SELECT {COLUMNS} {FROM_SERVERS} WHERE s.id IN ({placeholders})");
            let mut query = sqlx::query_as::<_, Row>(&sql);
            for id in chunk {
                query = query.bind(id);
            }
            let rows = query
                .fetch_all(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
            for row in &rows {
                let rec = self.row_to_record(row)?;
                out.insert(rec.id.clone(), rec);
            }
        }
        Ok(out)
    }

    pub async fn get_by_slug(&self, slug: &str) -> Result<Option<McpServerRecord>, FmcpError> {
        let sql = format!("SELECT {COLUMNS} {FROM_SERVERS} WHERE s.slug = ?");
        let row: Option<Row> = sqlx::query_as(&sql)
            .bind(slug)
            .fetch_optional(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        row.map(|r| self.row_to_record(&r)).transpose()
    }

    pub async fn list(&self) -> Result<Vec<McpServerRecord>, FmcpError> {
        self.list_where(false).await
    }

    /// `list()` with an optional SQL-level `enabled = 1` filter. The boot
    /// path uses it so disabled rows' sealed columns are never decrypted
    /// (D15); filtering in Rust after `list()` would pay two AES-GCM
    /// decrypts per disabled row.
    async fn list_where(&self, enabled_only: bool) -> Result<Vec<McpServerRecord>, FmcpError> {
        let filter = if enabled_only {
            " WHERE s.enabled = 1"
        } else {
            ""
        };
        let sql = format!("SELECT {COLUMNS} {FROM_SERVERS}{filter} ORDER BY s.created_at, s.slug");
        let rows: Vec<Row> = sqlx::query_as(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        rows.iter().map(|r| self.row_to_record(r)).collect()
    }

    /// Secret-free view of one record.
    pub fn redacted(rec: &McpServerRecord) -> McpServerSummary {
        let (has_api_key, api_key_location, api_key_header) = match &rec.auth_config.api_key {
            Some(k) => (true, Some(k.location), Some(k.name.clone())),
            None => (false, None, None),
        };
        let oauth = &rec.auth_config.oauth2;
        let mut header_names: Vec<String> = rec.auth_config.headers.keys().cloned().collect();
        header_names.sort();
        let mut env_keys: Vec<String> = rec.env.keys().cloned().collect();
        env_keys.sort();
        McpServerSummary {
            id: rec.id.clone(),
            slug: rec.slug.clone(),
            name: rec.name.clone(),
            transport: rec.transport,
            url: rec.url.clone(),
            command: rec.command.clone(),
            args: rec.args.clone(),
            env_keys,
            auth_mode: rec.auth_mode,
            auth: AuthSummary {
                has_api_key,
                api_key_location,
                api_key_header,
                has_oauth_client_secret: oauth
                    .as_ref()
                    .and_then(|o| o.client_secret.as_deref())
                    .is_some_and(|s| !s.is_empty()),
                oauth_client_id: oauth.as_ref().map(|o| o.client_id.clone()),
                header_names,
            },
            enabled: rec.enabled,
            created_at: rec.created_at.clone(),
            updated_at: rec.updated_at.clone(),
            verified_at: rec.verified_at.clone(),
        }
    }

    /// Decrypted secrets for a connector (`ServerRepo::secrets`).
    /// API key value + custom header values; never logged.
    pub async fn secrets_for(
        &self,
        rec: &McpServerRecord,
    ) -> Result<fmcp_mcp::connect::AuthSecrets, FmcpError> {
        Ok(fmcp_mcp::connect::AuthSecrets {
            api_key: rec.auth_config.api_key.as_ref().map(|k| k.value.clone()),
            headers: rec.auth_config.headers.clone(),
        })
    }
}

/// Static mapping for every store failure crossing the trait boundary:
/// internal detail (SQL, storage paths) must never reach the OAuth layer.
fn client_config_unavailable() -> fmcp_mcp::error::UpstreamError {
    fmcp_mcp::error::UpstreamError::Config(fmcp_mcp::auth::CLIENT_CONFIG_UNAVAILABLE.into())
}

fn client_config_conflict() -> fmcp_mcp::error::UpstreamError {
    fmcp_mcp::error::UpstreamError::Config("oauth client config changed concurrently; retry".into())
}

#[async_trait]
impl fmcp_mcp::auth::ClientConfigBackend for McpServersRepo {
    async fn load_oauth2(
        &self,
        server_id: &str,
    ) -> Result<Option<OAuth2Auth>, fmcp_mcp::error::UpstreamError> {
        let rec = McpServersRepo::get(self, server_id)
            .await
            .map_err(|_| client_config_unavailable())?;
        Ok(rec.and_then(|r| r.auth_config.oauth2))
    }

    async fn save_oauth2(
        &self,
        server_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, fmcp_mcp::error::UpstreamError> {
        let accounts = self.accounts();
        let primary = accounts
            .primary_for_server(server_id)
            .await
            .map_err(|_| client_config_unavailable())?
            .ok_or_else(client_config_unavailable)?;
        accounts
            .save_oauth2_for_account(server_id, &primary.id, oauth)
            .await
            .map_err(map_client_config_error)
    }

    async fn replace_oauth2(
        &self,
        server_id: &str,
        expected_client_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, fmcp_mcp::error::UpstreamError> {
        let accounts = self.accounts();
        let primary = accounts
            .primary_for_server(server_id)
            .await
            .map_err(|_| client_config_unavailable())?
            .ok_or_else(client_config_unavailable)?;
        accounts
            .replace_oauth2_for_account(server_id, &primary.id, expected_client_id, oauth)
            .await
            .map_err(map_client_config_error)
    }

    async fn load_oauth2_for_account(
        &self,
        _server_id: &str,
        account_id: &str,
    ) -> Result<Option<OAuth2Auth>, fmcp_mcp::error::UpstreamError> {
        crate::AccountsRepo::new(self.pool.clone(), self.crypto.clone())
            .load_oauth2_for_account(account_id)
            .await
            .map_err(|_| client_config_unavailable())
    }

    async fn save_oauth2_for_account(
        &self,
        server_id: &str,
        account_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, fmcp_mcp::error::UpstreamError> {
        self.accounts()
            .save_oauth2_for_account(server_id, account_id, oauth)
            .await
            .map_err(map_client_config_error)
    }

    async fn replace_oauth2_for_account(
        &self,
        server_id: &str,
        account_id: &str,
        expected_client_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, fmcp_mcp::error::UpstreamError> {
        self.accounts()
            .replace_oauth2_for_account(server_id, account_id, expected_client_id, oauth)
            .await
            .map_err(map_client_config_error)
    }
}

fn map_client_config_error(err: FmcpError) -> fmcp_mcp::error::UpstreamError {
    match err {
        FmcpError::Conflict(_) => client_config_conflict(),
        _ => client_config_unavailable(),
    }
}

impl fmcp_mcp::manager::ServerRepo for McpServersRepo {
    async fn get(&self, id: &str) -> Result<Option<McpServerRecord>, FmcpError> {
        McpServersRepo::get(self, id).await
    }
    async fn get_many(
        &self,
        ids: &[String],
    ) -> Result<std::collections::HashMap<String, McpServerRecord>, FmcpError> {
        McpServersRepo::get_many(self, ids).await
    }

    async fn enabled(&self) -> Result<Vec<McpServerRecord>, FmcpError> {
        McpServersRepo::list_where(self, true).await
    }

    async fn secrets(
        &self,
        rec: &McpServerRecord,
    ) -> Result<fmcp_mcp::connect::AuthSecrets, FmcpError> {
        self.secrets_for(rec).await
    }

    async fn accounts_for_server(
        &self,
        server_id: &str,
    ) -> Result<Vec<fmcp_mcp::types::AccountRecord>, FmcpError> {
        let rows: Vec<(String, String, String, String, i64, i64)> = sqlx::query_as(
            "SELECT id, server_id, name, handle, is_primary, enabled \
             FROM mcp_server_accounts WHERE server_id = ? \
             ORDER BY is_primary DESC, created_at, id",
        )
        .bind(server_id)
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        Ok(rows.into_iter().map(account_record_from_row).collect())
    }

    async fn get_account(
        &self,
        account_id: &str,
    ) -> Result<Option<fmcp_mcp::types::AccountRecord>, FmcpError> {
        let row: Option<(String, String, String, String, i64, i64)> = sqlx::query_as(
            "SELECT id, server_id, name, handle, is_primary, enabled \
             FROM mcp_server_accounts WHERE id = ?",
        )
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        Ok(row.map(account_record_from_row))
    }

    async fn secrets_for_account(
        &self,
        account_id: &str,
    ) -> Result<fmcp_mcp::types::AccountSecrets, FmcpError> {
        let secrets = crate::AccountsRepo::new(self.pool.clone(), self.crypto.clone())
            .secrets_for_account(account_id)
            .await?;
        Ok(fmcp_mcp::types::AccountSecrets {
            auth_config: secrets.auth_config,
            env: secrets.env,
        })
    }

    async fn enabled_accounts(&self) -> Result<Vec<fmcp_mcp::types::AccountRecord>, FmcpError> {
        let rows: Vec<(String, String, String, String, i64, i64)> = sqlx::query_as(
            "SELECT a.id, a.server_id, a.name, a.handle, a.is_primary, a.enabled \
             FROM mcp_server_accounts a \
             WHERE a.enabled = 1 \
               AND a.server_id IN (SELECT id FROM mcp_servers WHERE enabled = 1) \
             ORDER BY a.server_id, a.is_primary DESC, a.created_at, a.id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        Ok(rows.into_iter().map(account_record_from_row).collect())
    }

    async fn get_runtime_record(
        &self,
        server_id: &str,
    ) -> Result<Option<McpServerRecord>, FmcpError> {
        let row: Option<Row> =
            sqlx::query_as(&format!("SELECT {COLUMNS} {FROM_SERVERS} WHERE s.id = ?"))
                .bind(server_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
        let Some(row) = row else { return Ok(None) };
        let account_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM mcp_server_accounts WHERE server_id = ?")
                .bind(&row.id)
                .fetch_one(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
        if account_count == 0 {
            self.row_to_record(&row).map(Some)
        } else {
            self.row_to_metadata_record(&row).map(Some)
        }
    }
}

fn account_record_from_row(
    row: (String, String, String, String, i64, i64),
) -> fmcp_mcp::types::AccountRecord {
    let (id, server_id, name, handle, is_primary, enabled) = row;
    fmcp_mcp::types::AccountRecord {
        id,
        server_id,
        name,
        handle,
        is_primary: is_primary != 0,
        enabled: enabled != 0,
    }
}

#[cfg(test)]
mod tests;
