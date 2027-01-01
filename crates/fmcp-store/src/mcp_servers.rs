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

const COLUMNS: &str = "id, slug, name, transport, url, command, args_json, env_enc, auth_mode, \
     auth_config_enc, enabled, created_at, updated_at, verified_at";

/// Raw decrypted-capable row; sealed columns still hold ciphertext.
struct Row {
    id: String,
    slug: String,
    name: String,
    transport: String,
    url: Option<String>,
    command: Option<String>,
    args_json: String,
    env_enc: String,
    auth_mode: String,
    auth_config_enc: String,
    enabled: i64,
    created_at: String,
    updated_at: String,
    verified_at: Option<String>,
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
            env_enc: row.try_get("env_enc")?,
            auth_mode: row.try_get("auth_mode")?,
            auth_config_enc: row.try_get("auth_config_enc")?,
            enabled: row.try_get("enabled")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
            verified_at: row.try_get("verified_at")?,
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

    /// Seal a JSON value with AES-256-GCM bound to `context` as AAD. The only
    /// encryption touchpoint; contexts are `mcp_server:{id}:auth_config` and
    /// `mcp_server:{id}:env` so ciphertext cannot be transplanted between
    /// rows or columns.
    ///
    /// Legacy `v1` rows are re-sealed to `v2` by
    /// [`migrate_legacy_secrets`](Self::migrate_legacy_secrets) at boot,
    /// before any contextual read happens.
    fn seal_json_ctx<T: Serialize>(&self, value: &T, context: &str) -> Result<String, FmcpError> {
        let json = serde_json::to_string(value)
            .map_err(|e| FmcpError::Internal(format!("secret serialization failed: {e}")))?;
        self.crypto.encrypt_ctx(&json, context)
    }

    fn unseal_json_ctx<T: for<'de> Deserialize<'de>>(
        &self,
        token: &str,
        context: &str,
    ) -> Result<T, FmcpError> {
        let json = self.crypto.decrypt_ctx(token, context)?;
        serde_json::from_str(&json)
            .map_err(|e| FmcpError::Storage(format!("stored secret payload malformed: {e}")))
    }

    /// The three sealed/serialised columns every `mcp_servers` write
    /// needs (DR13): auth ciphertext, env ciphertext and the args JSON.
    fn sealed_row(&self, rec: &McpServerRecord) -> Result<(String, String, String), FmcpError> {
        let auth_enc = self.seal_json_ctx(&rec.auth_config, &Self::auth_context(&rec.id))?;
        let env_enc = self.seal_json_ctx(&rec.env, &Self::env_context(&rec.id))?;
        let args_json = serde_json::to_string(&rec.args)
            .map_err(|e| FmcpError::Internal(format!("args serialization failed: {e}")))?;
        Ok((auth_enc, env_enc, args_json))
    }

    fn auth_context(id: &str) -> String {
        format!("mcp_server:{id}:auth_config")
    }

    fn env_context(id: &str) -> String {
        format!("mcp_server:{id}:env")
    }

    fn row_to_record(&self, row: &Row) -> Result<McpServerRecord, FmcpError> {
        let auth_config: AuthConfig =
            self.unseal_json_ctx(&row.auth_config_enc, &Self::auth_context(&row.id))?;
        let env: BTreeMap<String, String> =
            self.unseal_json_ctx(&row.env_enc, &Self::env_context(&row.id))?;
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

    fn reseal_legacy(&self, token: &str, context: &str) -> Result<Option<String>, FmcpError> {
        if !token.starts_with("v1:") {
            return Ok(None);
        }
        let json = self.crypto.decrypt_ctx(token, "")?;
        Ok(Some(self.crypto.encrypt_ctx(&json, context)?))
    }

    /// One-shot v1→v2 re-seal of every legacy sealed column, run at boot
    /// before serving. Rows sealed before AAD contexts landed hold `v1:`
    /// tokens (no AAD); the contextual read path rejects them, which would
    /// brick every pre-existing upstream secret after upgrade. Each column
    /// is decrypted with the empty (v1) context and re-sealed under its row
    /// context; already-v2 values are untouched, so the pass is idempotent.
    /// Any decrypt failure propagates — boot must stop rather than serve
    /// unreadable secrets silently.
    pub async fn migrate_legacy_secrets(&self) -> Result<u64, FmcpError> {
        // One transaction for the whole pass: boot either serves a fully
        // resealed fleet or (on an undecryptable row) fails without having
        // touched a single row. `immediate_tx` takes the write lock up front
        // because the pass reads and then writes.
        crate::immediate_tx(self.pool(), async |tx| {
            let rows: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT id, auth_config_enc, env_enc FROM mcp_servers \
                 WHERE auth_config_enc LIKE 'v1:%' OR env_enc LIKE 'v1:%'",
            )
            .fetch_all(&mut **tx)
            .await
            .map_err(FmcpError::Database)?;
            let mut updates = Vec::with_capacity(rows.len());
            for (id, auth_enc, env_enc) in rows {
                updates.push((
                    id.clone(),
                    vec![
                        self.reseal_legacy(&auth_enc, &Self::auth_context(&id))?,
                        self.reseal_legacy(&env_enc, &Self::env_context(&id))?,
                    ],
                ));
            }
            crate::reseal::reseal_and_update(
                tx,
                "UPDATE mcp_servers SET \
                 auth_config_enc = COALESCE(?, auth_config_enc), \
                 env_enc = COALESCE(?, env_enc) WHERE id = ?",
                &updates,
            )
            .await
        })
        .await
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
        let (auth_enc, env_enc, args_json) = self.sealed_row(rec)?;
        let transport = transport_to_wire(rec.transport)?;
        let auth_mode = auth_mode_to_wire(rec.auth_mode)?;
        crate::immediate_tx(self.pool(), async |tx| {
            sqlx::query(
                "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, \
                 env_enc, auth_mode, auth_config_enc, enabled, created_at, updated_at, verified_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&rec.id)
            .bind(&rec.slug)
            .bind(&rec.name)
            .bind(&transport)
            .bind(&rec.url)
            .bind(&rec.command)
            .bind(&args_json)
            .bind(&env_enc)
            .bind(&auth_mode)
            .bind(&auth_enc)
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
        let current_auth_enc: Option<String> =
            sqlx::query_scalar("SELECT auth_config_enc FROM mcp_servers WHERE id = ?")
                .bind(&rec.id)
                .fetch_optional(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
        let current_auth_enc = current_auth_enc
            .ok_or_else(|| FmcpError::NotFound(format!("mcp server {}", rec.id)))?;
        let current_auth: AuthConfig =
            self.unseal_json_ctx(&current_auth_enc, &Self::auth_context(&rec.id))?;
        if &current_auth != expected_auth {
            return Err(FmcpError::Conflict(format!(
                "mcp server {} auth configuration changed concurrently; reload before updating",
                rec.id
            )));
        }
        let (auth_enc, env_enc, args_json) = self.sealed_row(rec)?;
        let transport = transport_to_wire(rec.transport)?;
        let auth_mode = auth_mode_to_wire(rec.auth_mode)?;
        // Row write and slug claim share one transaction: a rename onto a
        // taken slug rolls both back, keeping the previous slug live.
        let updated = crate::immediate_tx(self.pool(), async |tx| {
            let result = sqlx::query(
                "UPDATE mcp_servers SET slug = ?, name = ?, transport = ?, url = ?, command = ?, \
                 args_json = ?, env_enc = ?, auth_mode = ?, auth_config_enc = ?, enabled = ?, \
                 updated_at = ?, verified_at = ? WHERE id = ? AND auth_config_enc = ?",
            )
            .bind(&rec.slug)
            .bind(&rec.name)
            .bind(&transport)
            .bind(&rec.url)
            .bind(&rec.command)
            .bind(&args_json)
            .bind(&env_enc)
            .bind(&auth_mode)
            .bind(&auth_enc)
            .bind(i64::from(rec.enabled))
            .bind(&rec.updated_at)
            .bind(&rec.verified_at)
            .bind(&rec.id)
            .bind(&current_auth_enc)
            .execute(&mut **tx)
            .await
            .map_err(map_db_error)?;
            if result.rows_affected() == 0 {
                return Ok(false);
            }
            crate::slug_registry::rename(tx, &rec.slug, TargetKind::Server, &rec.id).await?;
            crate::server_icons::write(tx, &rec.id, icon).await?;
            let accounts = crate::AccountsRepo::new(self.pool.clone(), self.crypto.clone());
            accounts
                .mirror_primary_on_tx(
                    tx,
                    &rec.id,
                    &rec.name,
                    rec.enabled,
                    &rec.auth_config,
                    &rec.env,
                )
                .await?;
            Ok(true)
        })
        .await?;
        if !updated {
            // Nothing was written, so no slug may be claimed either. The
            // transaction is already closed; the read below runs on the pool.
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM mcp_servers WHERE id = ?)")
                    .bind(&rec.id)
                    .fetch_one(&self.pool)
                    .await
                    .map_err(FmcpError::Database)?;
            if exists {
                return Err(FmcpError::Conflict(format!(
                    "mcp server {} auth configuration changed concurrently; reload before updating",
                    rec.id
                )));
            }
            return Err(FmcpError::NotFound(format!("mcp server {}", rec.id)));
        }
        Ok(())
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
        let sql = format!("SELECT {COLUMNS} FROM mcp_servers WHERE id = ?");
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
            let sql = format!("SELECT {COLUMNS} FROM mcp_servers WHERE id IN ({placeholders})");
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
        let sql = format!("SELECT {COLUMNS} FROM mcp_servers WHERE slug = ?");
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
            " WHERE enabled = 1"
        } else {
            ""
        };
        let sql = format!("SELECT {COLUMNS} FROM mcp_servers{filter} ORDER BY created_at, slug");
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

    /// Compare-and-swap the encrypted auth config: read the row, let
    /// `merge` turn the caller's `oauth` plus the stored block into the
    /// new oauth2 block, seal, and write only when the ciphertext is
    /// unchanged. Retries are bounded so a constantly-mutated row fails
    /// loudly (DR12).
    /// Expand-phase mirror: keep the legacy server row's oauth2 block in
    /// step with the primary account's DCR-issued client so old readers and
    /// server settings see the same client. CAS on `auth_config_enc` so a
    /// concurrent server edit is never overwritten.
    async fn mirror_server_oauth2(
        &self,
        server_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<(), fmcp_mcp::error::UpstreamError> {
        for _ in 0..SAVE_OAUTH2_MAX_ATTEMPTS {
            let row: Option<Row> =
                sqlx::query_as(&format!("SELECT {COLUMNS} FROM mcp_servers WHERE id = ?"))
                    .bind(server_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|_| client_config_unavailable())?;
            let row = row.ok_or_else(client_config_unavailable)?;
            let previous_ciphertext = row.auth_config_enc.clone();
            let mut rec = self
                .row_to_record(&row)
                .map_err(|_| client_config_unavailable())?;
            rec.auth_config.oauth2 = Some(oauth.clone());
            let (auth_enc, _, _) = self
                .sealed_row(&rec)
                .map_err(|_| client_config_unavailable())?;
            let result = sqlx::query(
                "UPDATE mcp_servers SET auth_config_enc = ? WHERE id = ? AND auth_config_enc = ?",
            )
            .bind(auth_enc)
            .bind(server_id)
            .bind(previous_ciphertext)
            .execute(&self.pool)
            .await
            .map_err(|_| client_config_unavailable())?;
            if result.rows_affected() == 1 {
                return Ok(());
            }
        }
        Err(client_config_conflict())
    }

    async fn cas_oauth2(
        &self,
        server_id: &str,
        oauth: &OAuth2Auth,
        merge: impl Fn(
            &mut OAuth2Auth,
            Option<&OAuth2Auth>,
        ) -> Result<(), fmcp_mcp::error::UpstreamError>,
    ) -> Result<OAuth2Auth, fmcp_mcp::error::UpstreamError> {
        for _ in 0..SAVE_OAUTH2_MAX_ATTEMPTS {
            let row: Option<Row> =
                sqlx::query_as(&format!("SELECT {COLUMNS} FROM mcp_servers WHERE id = ?"))
                    .bind(server_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|_| client_config_unavailable())?;
            let row = row.ok_or_else(client_config_unavailable)?;
            let previous_ciphertext = row.auth_config_enc.clone();
            let mut rec = self
                .row_to_record(&row)
                .map_err(|_| client_config_unavailable())?;
            let mut merged = oauth.clone();
            merge(&mut merged, rec.auth_config.oauth2.as_ref())?;
            rec.auth_config.oauth2 = Some(merged.clone());
            let (auth_enc, _, _) = self
                .sealed_row(&rec)
                .map_err(|_| client_config_unavailable())?;
            let result = sqlx::query(
                "UPDATE mcp_servers SET auth_config_enc = ? WHERE id = ? AND auth_config_enc = ?",
            )
            .bind(auth_enc)
            .bind(server_id)
            .bind(previous_ciphertext)
            .execute(&self.pool)
            .await
            .map_err(|_| client_config_unavailable())?;
            if result.rows_affected() == 1 {
                return Ok(merged);
            }
        }
        Err(client_config_conflict())
    }
}

/// Static mapping for every store failure crossing the trait boundary:
/// internal detail (SQL, storage paths) must never reach the OAuth layer.
fn client_config_unavailable() -> fmcp_mcp::error::UpstreamError {
    fmcp_mcp::error::UpstreamError::Config(fmcp_mcp::auth::CLIENT_CONFIG_UNAVAILABLE.into())
}

/// Bounded CAS retries for [`McpServersRepo::save_oauth2`]: a continuously
/// changing row must surface an explicit retryable conflict rather than
/// spin forever.
const SAVE_OAUTH2_MAX_ATTEMPTS: usize = 5;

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
        // A concurrent settings update wins the first CAS; retry against
        // its latest value so DCR cannot overwrite a manual client or
        // unrelated auth fields.
        self.cas_oauth2(server_id, oauth, |merged, existing| {
            if let Some(existing) = existing {
                if !existing.client_id.trim().is_empty() {
                    merged.client_id.clone_from(&existing.client_id);
                    merged.client_secret.clone_from(&existing.client_secret);
                }
                if merged.authorize_url.is_none() {
                    merged.authorize_url.clone_from(&existing.authorize_url);
                }
                if merged.token_url.is_none() {
                    merged.token_url.clone_from(&existing.token_url);
                }
                if merged.scopes.is_empty() {
                    merged.scopes.clone_from(&existing.scopes);
                }
            }
            Ok(())
        })
        .await
    }

    async fn replace_oauth2(
        &self,
        server_id: &str,
        expected_client_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, fmcp_mcp::error::UpstreamError> {
        // Same ciphertext CAS as `save_oauth2`, but the stored client is
        // replaced instead of preserved. `expected_client_id` is
        // compared inside the CAS window, so a concurrent manual edit
        // wins and this cannot silently overwrite a client the admin
        // just entered.
        self.cas_oauth2(server_id, oauth, |merged, existing| match existing {
            Some(existing) if existing.client_id != expected_client_id => {
                Err(client_config_conflict())
            }
            Some(existing) => {
                if merged.authorize_url.is_none() {
                    merged.authorize_url.clone_from(&existing.authorize_url);
                }
                if merged.token_url.is_none() {
                    merged.token_url.clone_from(&existing.token_url);
                }
                if merged.scopes.is_empty() {
                    merged.scopes.clone_from(&existing.scopes);
                }
                Ok(())
            }
            None => Err(client_config_conflict()),
        })
        .await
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
        let accounts = crate::AccountsRepo::new(self.pool.clone(), self.crypto.clone());
        let saved = accounts
            .save_oauth2_for_account(server_id, account_id, oauth)
            .await
            .map_err(map_client_config_error)?;
        let account = accounts
            .get(account_id)
            .await
            .map_err(|_| client_config_unavailable())?;
        if account.is_some_and(|a| a.is_primary) {
            self.mirror_server_oauth2(server_id, &saved).await?;
        }
        Ok(saved)
    }

    async fn replace_oauth2_for_account(
        &self,
        server_id: &str,
        account_id: &str,
        expected_client_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, fmcp_mcp::error::UpstreamError> {
        let accounts = crate::AccountsRepo::new(self.pool.clone(), self.crypto.clone());
        let replaced = accounts
            .replace_oauth2_for_account(server_id, account_id, expected_client_id, oauth)
            .await
            .map_err(map_client_config_error)?;
        let account = accounts
            .get(account_id)
            .await
            .map_err(|_| client_config_unavailable())?;
        if account.is_some_and(|a| a.is_primary) {
            self.mirror_server_oauth2(server_id, &replaced).await?;
        }
        Ok(replaced)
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
            sqlx::query_as(&format!("SELECT {COLUMNS} FROM mcp_servers WHERE id = ?"))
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
mod tests {
    use super::*;
    use fmcp_mcp::auth::ClientConfigBackend as _;
    use fmcp_mcp::error::UpstreamError;
    use fmcp_mcp::types::{ApiKeyAuth, OAuth2Auth, Transport};

    fn test_crypto() -> Arc<Crypto> {
        Arc::new(Crypto::from_raw_key([7u8; 32]))
    }

    async fn open_repo() -> (tempfile::TempDir, McpServersRepo) {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open(&dir.path().join("test.db"))
            .await
            .unwrap();
        let repo = McpServersRepo::new(store.pool.clone(), test_crypto());
        (dir, repo)
    }

    fn sample_record(id: &str, slug: &str) -> McpServerRecord {
        let mut env = BTreeMap::new();
        env.insert("TOKEN".into(), "env-secret-value-xyz".into());
        env.insert("PLAIN".into(), "visible".into());
        let mut headers = BTreeMap::new();
        headers.insert("X-Api-Key".into(), "header-secret-777".into());
        McpServerRecord {
            id: id.into(),
            slug: slug.into(),
            name: "Echo".into(),
            transport: Transport::StreamableHttp,
            url: Some("https://example.invalid/mcp".into()),
            command: None,
            args: vec!["--flag".into()],
            env,
            auth_mode: AuthMode::ApiKey,
            auth_config: AuthConfig {
                api_key: Some(ApiKeyAuth {
                    location: ApiKeyLocation::Header,
                    name: "Authorization".into(),
                    value: "sk-super-secret-123".into(),
                }),
                oauth2: Some(OAuth2Auth {
                    client_id: "client-1".into(),
                    client_secret: Some("oauth-client-secret-9".into()),
                    scopes: vec!["read".into()],
                    authorize_url: Some("https://example.invalid/authorize".into()),
                    token_url: Some("https://example.invalid/token".into()),
                }),
                headers,
            },
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: Some("2026-12-09T00:00:00Z".into()),
        }
    }

    const SECRETS: [&str; 4] = [
        "sk-super-secret-123",
        "oauth-client-secret-9",
        "header-secret-777",
        "env-secret-value-xyz",
    ];

    #[tokio::test]
    async fn enabled_filters_disabled_rows_before_unsealing() {
        let crypto = test_crypto();
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open(&dir.path().join("test.db"))
            .await
            .unwrap();
        let repo = McpServersRepo::new(store.pool.clone(), crypto.clone());
        for i in 0..4 {
            let mut rec = sample_record(&format!("off-{i}"), &format!("off-{i}"));
            rec.enabled = false;
            repo.insert(&rec).await.unwrap();
        }
        let on = sample_record("on-1", "on-1");
        repo.insert(&on).await.unwrap();
        assert_eq!(crypto.decrypt_count(), 0, "inserts only seal");

        let enabled = fmcp_mcp::manager::ServerRepo::enabled(&repo).await.unwrap();
        assert_eq!(enabled, vec![on.clone()]);
        assert_eq!(
            crypto.decrypt_count(),
            2,
            "only the enabled row is unsealed (auth_config + env)"
        );

        assert_eq!(repo.list().await.unwrap().len(), 5);
        assert_eq!(crypto.decrypt_count(), 12, "list() still unseals every row");
    }

    #[tokio::test]
    async fn full_roundtrip_preserves_all_fields() {
        let (_d, repo) = open_repo().await;
        let rec = sample_record("id-1", "echo");
        repo.insert(&rec).await.unwrap();

        assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&rec));
        assert_eq!(repo.get_by_slug("echo").await.unwrap().as_ref(), Some(&rec));
        assert_eq!(repo.list().await.unwrap(), vec![rec.clone()]);

        let mut updated = rec.clone();
        updated.name = "Echo Renamed".into();
        updated.enabled = false;
        updated.updated_at = "2026-12-10T00:00:00Z".into();
        repo.update(&updated).await.unwrap();
        assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&updated));

        repo.delete("id-1").await.unwrap();
        assert!(repo.get("id-1").await.unwrap().is_none());
        assert!(repo.get_by_slug("echo").await.unwrap().is_none());
        assert!(repo.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn get_many_reads_the_whole_set_including_a_chunk_boundary() {
        let (_d, repo) = open_repo().await;
        // 501 records: the second chunk holds exactly one id.
        for i in 0..501 {
            repo.insert(&sample_record(&format!("id-{i}"), &format!("slug-{i}")))
                .await
                .unwrap();
        }
        let ids: Vec<String> = (0..501)
            .map(|i| format!("id-{i}"))
            .chain(["missing".to_string()])
            .collect();
        let got = repo.get_many(&ids).await.unwrap();
        assert_eq!(
            got.len(),
            501,
            "unknown id must be absent, known ones whole"
        );
        assert_eq!(got.get("id-500").unwrap().name, "Echo");
        assert!(
            got.get("id-500")
                .unwrap()
                .auth_config
                .api_key
                .as_ref()
                .is_some_and(|k| k.value == "sk-super-secret-123"),
            "records come back decrypted"
        );
        assert!(repo.get_many(&[]).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn redacted_never_carries_secret_values() {
        let (_d, repo) = open_repo().await;
        let rec = sample_record("id-1", "echo");
        repo.insert(&rec).await.unwrap();
        let summary = McpServersRepo::redacted(&repo.get("id-1").await.unwrap().unwrap());

        let dbg = format!("{summary:?}");
        for secret in SECRETS {
            assert!(!dbg.contains(secret), "debug leaked {secret}");
        }
        let json = serde_json::to_string(&summary).unwrap();
        for secret in SECRETS {
            assert!(!json.contains(secret), "json leaked {secret}");
        }
        let value = serde_json::to_value(&summary).unwrap();
        assert!(
            value["auth"].get("auth_mode").is_none(),
            "auth_mode lives once at the top level, not duplicated under auth: {value}"
        );

        assert!(summary.auth.has_api_key);
        assert_eq!(
            summary.auth.api_key_header.as_deref(),
            Some("Authorization")
        );
        assert_eq!(summary.auth.api_key_location, Some(ApiKeyLocation::Header));
        assert!(summary.auth.has_oauth_client_secret);
        assert_eq!(summary.auth.oauth_client_id.as_deref(), Some("client-1"));
        assert_eq!(summary.auth.header_names, vec!["X-Api-Key".to_string()]);
        assert_eq!(
            summary.env_keys,
            vec!["PLAIN".to_string(), "TOKEN".to_string()]
        );
    }

    #[tokio::test]
    async fn duplicate_slug_is_conflict() {
        let (_d, repo) = open_repo().await;
        repo.insert(&sample_record("id-1", "echo")).await.unwrap();
        let err = repo
            .insert(&sample_record("id-2", "echo"))
            .await
            .unwrap_err();
        assert!(matches!(err, FmcpError::Conflict(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn update_unknown_id_is_not_found() {
        let (_d, repo) = open_repo().await;
        let err = repo
            .update(&sample_record("nope", "echo"))
            .await
            .unwrap_err();
        assert!(matches!(err, FmcpError::NotFound(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn db_column_holds_ciphertext_not_plaintext() {
        let (_d, repo) = open_repo().await;
        repo.insert(&sample_record("id-1", "echo")).await.unwrap();
        let (auth_enc, env_enc): (String, String) =
            sqlx::query_as("SELECT auth_config_enc, env_enc FROM mcp_servers WHERE id = ?")
                .bind("id-1")
                .fetch_one(repo.pool())
                .await
                .unwrap();
        for secret in SECRETS {
            assert!(
                !auth_enc.contains(secret),
                "auth_config_enc leaked {secret}"
            );
            assert!(!env_enc.contains(secret), "env_enc leaked {secret}");
        }
        assert!(
            auth_enc.starts_with("v2:"),
            "expected v2 (AAD-bound) token, got {auth_enc}"
        );
        assert!(
            env_enc.starts_with("v2:"),
            "expected v2 (AAD-bound) token, got {env_enc}"
        );
    }

    #[tokio::test]
    async fn client_config_backend_roundtrip_persists_encrypted() {
        let (_d, repo) = open_repo().await;
        let mut rec = sample_record("id-1", "echo");
        rec.auth_mode = AuthMode::OAuth2Code;
        rec.auth_config.oauth2 = Some(OAuth2Auth {
            client_id: String::new(),
            client_secret: None,
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        });
        repo.insert(&rec).await.unwrap();

        let issued = OAuth2Auth {
            client_id: "fmcp-issued-client".into(),
            client_secret: Some("dcr-issued-secret-zzz".into()),
            scopes: vec!["read".into()],
            authorize_url: None,
            token_url: None,
        };
        repo.save_oauth2("id-1", &issued).await.unwrap();

        assert_eq!(
            repo.load_oauth2("id-1").await.unwrap(),
            Some(issued.clone()),
            "DCR-issued client must round-trip through the trait"
        );

        // Every other field of the record is preserved verbatim.
        let mut expected = rec.clone();
        expected.auth_config.oauth2 = Some(issued.clone());
        assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&expected));

        // The raw sealed column must not contain the issued secret.
        let auth_enc: String =
            sqlx::query_scalar("SELECT auth_config_enc FROM mcp_servers WHERE id = 'id-1'")
                .fetch_one(repo.pool())
                .await
                .unwrap();
        assert!(
            !auth_enc.contains("dcr-issued-secret-zzz"),
            "auth_config_enc leaked the DCR-issued secret"
        );

        // Redacted summaries expose only the client_id, never the secret.
        let summary = McpServersRepo::redacted(&expected);
        let json = serde_json::to_string(&summary).unwrap();
        assert!(!json.contains("dcr-issued-secret-zzz"));
        assert!(summary.auth.has_oauth_client_secret);
        assert_eq!(
            summary.auth.oauth_client_id.as_deref(),
            Some("fmcp-issued-client")
        );
    }

    /// The redirect-repair path replaces a registered-but-refused client
    /// even though the stored one looks "manual" (it was), and only while
    /// the stored `client_id` still matches what the caller read: a
    /// concurrent edit must win, like the CAS in `save_oauth2`.
    #[tokio::test]
    async fn replace_oauth2_overwrites_matching_client_and_conflicts_on_change() {
        let (_d, repo) = open_repo().await;
        let mut rec = sample_record("id-repair", "repair");
        rec.auth_mode = AuthMode::OAuth2Code;
        rec.auth_config.oauth2 = Some(OAuth2Auth {
            client_id: "legacy-client".into(),
            client_secret: None,
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        });
        repo.insert(&rec).await.unwrap();
        let replacement = OAuth2Auth {
            client_id: "fresh-client".into(),
            client_secret: None,
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        };

        // A concurrent edit between read and write must win: the stored
        // client no longer matches, so nothing is overwritten.
        assert!(
            repo.replace_oauth2("id-repair", "other-client", &replacement)
                .await
                .is_err()
        );
        assert_eq!(
            repo.load_oauth2("id-repair")
                .await
                .unwrap()
                .unwrap()
                .client_id,
            "legacy-client"
        );

        let winner = repo
            .replace_oauth2("id-repair", "legacy-client", &replacement)
            .await
            .unwrap();
        assert_eq!(winner.client_id, "fresh-client");
        assert_eq!(
            repo.load_oauth2("id-repair").await.unwrap().unwrap(),
            replacement
        );

        // Absent oauth2 block: nothing to replace, refuse.
        let mut bare = sample_record("id-bare", "bare");
        bare.auth_mode = AuthMode::OAuth2Code;
        bare.auth_config.oauth2 = None;
        repo.insert(&bare).await.unwrap();
        assert!(
            repo.replace_oauth2("id-bare", "legacy-client", &replacement)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn save_oauth2_preserves_existing_manual_client() {
        let (_d, repo) = open_repo().await;
        let mut rec = sample_record("id-manual", "manual");
        rec.auth_mode = AuthMode::OAuth2Code;
        rec.auth_config.oauth2 = Some(OAuth2Auth {
            client_id: "manual-client".into(),
            client_secret: Some("manual-secret".into()),
            scopes: vec!["admin-scope".into()],
            authorize_url: None,
            token_url: None,
        });
        repo.insert(&rec).await.unwrap();

        let dcr_issued = OAuth2Auth {
            client_id: "dcr-client".into(),
            client_secret: Some("dcr-secret".into()),
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        };
        let winner = repo.save_oauth2("id-manual", &dcr_issued).await.unwrap();
        assert_eq!(winner.client_id, "manual-client");
        assert_eq!(winner.client_secret.as_deref(), Some("manual-secret"));
        assert_eq!(winner.scopes, vec!["admin-scope"]);

        let stored = repo.load_oauth2("id-manual").await.unwrap().unwrap();
        assert_eq!(stored, winner);
        let updated = repo.get("id-manual").await.unwrap().unwrap();
        assert_eq!(updated.name, rec.name);
        assert_eq!(updated.env, rec.env);
    }

    /// A stale full-record update after another auth write must be rejected,
    /// rather than reverting credentials or overwriting concurrent settings.
    #[tokio::test]
    async fn regular_update_rejects_stale_auth_config_after_dcr_write() {
        let (_d, repo) = open_repo().await;
        let mut initial = sample_record("id-stale", "stale");
        initial.auth_mode = AuthMode::OAuth2Code;
        initial.auth_config.api_key = None;
        initial.auth_config.oauth2 = Some(OAuth2Auth {
            client_id: String::new(),
            client_secret: None,
            scopes: vec!["read".into()],
            authorize_url: None,
            token_url: None,
        });
        repo.insert(&initial).await.unwrap();
        let stale = repo.get("id-stale").await.unwrap().unwrap();
        let dcr_issued = OAuth2Auth {
            client_id: "dcr-client".into(),
            client_secret: Some("dcr-secret".into()),
            scopes: vec!["read".into()],
            authorize_url: None,
            token_url: None,
        };
        repo.save_oauth2("id-stale", &dcr_issued).await.unwrap();
        let after_dcr = repo.get("id-stale").await.unwrap().unwrap();
        let mut operator_update = after_dcr.clone();
        operator_update.name = "operator rename".into();
        repo.update_with_expected_auth(&operator_update, &after_dcr.auth_config)
            .await
            .unwrap();

        let mut stale_update = stale;
        stale_update.enabled = false;
        assert!(matches!(
            repo.update_with_expected_auth(&stale_update, &initial.auth_config)
                .await,
            Err(FmcpError::Conflict(_))
        ));

        let stored = repo.get("id-stale").await.unwrap().unwrap();
        assert_eq!(stored.name, "operator rename");
        assert_eq!(
            stored
                .auth_config
                .oauth2
                .as_ref()
                .map(|oauth| oauth.client_id.as_str()),
            Some("dcr-client"),
            "a stale full-record update must not overwrite DCR credentials"
        );
    }
    #[tokio::test]
    async fn save_oauth2_retries_after_concurrent_manual_client_update() {
        let (_d, repo) = open_repo().await;
        let mut rec = sample_record("id-race", "race");
        rec.auth_mode = AuthMode::OAuth2Code;
        rec.auth_config.oauth2 = Some(OAuth2Auth {
            client_id: String::new(),
            client_secret: None,
            scopes: vec!["read".into()],
            authorize_url: None,
            token_url: None,
        });
        repo.insert(&rec).await.unwrap();

        let initial_ciphertext: String =
            sqlx::query_scalar("SELECT auth_config_enc FROM mcp_servers WHERE id = 'id-race'")
                .fetch_one(repo.pool())
                .await
                .unwrap();

        let mut manual_record = rec.clone();
        manual_record.auth_config.oauth2 = Some(OAuth2Auth {
            client_id: "operator-client".into(),
            client_secret: Some("operator-secret".into()),
            scopes: vec!["operator-scope".into()],
            authorize_url: Some("https://idp.example/authorize".into()),
            token_url: Some("https://idp.example/token".into()),
        });
        let manual_ciphertext = repo
            .seal_json_ctx(
                &manual_record.auth_config,
                &McpServersRepo::auth_context("id-race"),
            )
            .unwrap();
        let initial_literal = initial_ciphertext.replace('\'', "''");
        let manual_literal = manual_ciphertext.replace('\'', "''");
        sqlx::query(&format!(
            "CREATE TRIGGER concurrent_manual_update BEFORE UPDATE OF auth_config_enc ON mcp_servers \
             WHEN OLD.id = 'id-race' AND OLD.auth_config_enc = '{initial_literal}' \
             BEGIN UPDATE mcp_servers SET auth_config_enc = '{manual_literal}' WHERE id = OLD.id; \
             SELECT RAISE(IGNORE); END"
        ))
        .execute(repo.pool())
        .await
        .unwrap();

        let issued = OAuth2Auth {
            client_id: "dcr-client".into(),
            client_secret: Some("dcr-secret".into()),
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        };
        let winner = repo.save_oauth2("id-race", &issued).await.unwrap();
        assert_eq!(winner.client_id, "operator-client");
        assert_eq!(winner.client_secret.as_deref(), Some("operator-secret"));
        assert_eq!(winner.scopes, vec!["operator-scope"]);
        assert_eq!(
            winner.authorize_url.as_deref(),
            Some("https://idp.example/authorize")
        );
        assert_eq!(
            winner.token_url.as_deref(),
            Some("https://idp.example/token")
        );

        let stored = repo.get("id-race").await.unwrap().unwrap();
        assert_eq!(stored.auth_config.oauth2, Some(winner));
        assert_eq!(stored.name, rec.name);
        assert_eq!(stored.env, rec.env);
        assert_eq!(stored.args, rec.args);
    }

    /// /ship blocker: `save_oauth2` must merge, not wholesale-replace —
    /// a DCR-issued block (pins always `None`) must not destroy operator
    /// endpoint pins/scopes already on the record.
    #[tokio::test]
    async fn save_oauth2_preserves_existing_pins_and_scopes_when_issued_empty() {
        let (_d, repo) = open_repo().await;
        let mut rec = sample_record("id-1", "echo");
        rec.auth_mode = AuthMode::OAuth2Code;
        rec.auth_config.oauth2 = Some(OAuth2Auth {
            client_id: String::new(),
            client_secret: None,
            scopes: vec!["read".into(), "write".into()],
            authorize_url: Some("https://idp.example.com/authorize".into()),
            token_url: Some("https://idp.example.com/token".into()),
        });
        repo.insert(&rec).await.unwrap();

        let issued = OAuth2Auth {
            client_id: "fmcp-issued-client".into(),
            client_secret: Some("dcr-issued-secret-zzz".into()),
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        };
        repo.save_oauth2("id-1", &issued).await.unwrap();

        let stored = repo.load_oauth2("id-1").await.unwrap().expect("stored");
        assert_eq!(stored.client_id, "fmcp-issued-client");
        assert_eq!(
            stored.client_secret.as_deref(),
            Some("dcr-issued-secret-zzz")
        );
        assert_eq!(
            stored.authorize_url.as_deref(),
            Some("https://idp.example.com/authorize"),
            "operator authorize pin must survive DCR persistence"
        );
        assert_eq!(
            stored.token_url.as_deref(),
            Some("https://idp.example.com/token"),
            "operator token pin must survive DCR persistence"
        );
        assert_eq!(
            stored.scopes,
            vec!["read".to_string(), "write".to_string()],
            "operator scopes must survive when issued carries none"
        );
    }

    /// A row rewritten before every CAS attempt must fail loudly after
    /// the bounded retry count instead of spinning forever.
    #[tokio::test]
    async fn save_oauth2_fails_explicitly_after_bounded_cas_retries() {
        let (_d, repo) = open_repo().await;
        let mut rec = sample_record("id-spin", "spin");
        rec.auth_mode = AuthMode::OAuth2Code;
        rec.auth_config.oauth2 = Some(OAuth2Auth {
            client_id: String::new(),
            client_secret: None,
            scopes: vec!["read".into()],
            authorize_url: None,
            token_url: None,
        });
        repo.insert(&rec).await.unwrap();

        // RAISE(IGNORE) aborts every row update for this id, so each
        // CAS statement reports rows_affected = 0 and the loop must
        // exhaust its bounded attempts with an explicit conflict.
        sqlx::query(
            "CREATE TRIGGER always_race BEFORE UPDATE OF auth_config_enc ON mcp_servers \
             WHEN OLD.id = 'id-spin' \
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .execute(repo.pool())
        .await
        .unwrap();

        let issued = OAuth2Auth {
            client_id: "dcr-client".into(),
            client_secret: Some("dcr-secret".into()),
            scopes: vec![],
            authorize_url: None,
            token_url: None,
        };
        let err = repo.save_oauth2("id-spin", &issued).await.unwrap_err();
        assert!(
            err.detail().contains("changed concurrently"),
            "explicit conflict expected, got {err:?}"
        );
        let stored = repo.load_oauth2("id-spin").await.unwrap().unwrap();
        assert!(
            stored.client_id.is_empty(),
            "no partial write after exhausted retries"
        );
    }

    #[tokio::test]
    async fn client_config_backend_missing_record_is_static_error() {
        let (_d, repo) = open_repo().await;
        assert!(repo.load_oauth2("nope").await.unwrap().is_none());
        let err = repo
            .save_oauth2("nope", &OAuth2Auth::default())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, UpstreamError::Config(msg) if msg == "oauth client config store unavailable"),
            "store errors must collapse to the static safe message, got {err:?}"
        );
    }

    #[tokio::test]
    async fn transplanted_ciphertext_across_rows_fails_to_decrypt() {
        // AAD binds each sealed column to its row id + column name: copying
        // id-2's env ciphertext into id-1 must fail, not silently decrypt.
        let (_d, repo) = open_repo().await;
        repo.insert(&sample_record("id-1", "echo")).await.unwrap();
        repo.insert(&sample_record("id-2", "echo2")).await.unwrap();
        let env2: String = sqlx::query_scalar("SELECT env_enc FROM mcp_servers WHERE id = 'id-2'")
            .fetch_one(repo.pool())
            .await
            .unwrap();
        sqlx::query("UPDATE mcp_servers SET env_enc = ? WHERE id = 'id-1'")
            .bind(&env2)
            .execute(repo.pool())
            .await
            .unwrap();
        assert!(
            repo.get("id-1").await.is_err(),
            "transplanted env ciphertext must not decrypt under id-1 context"
        );
    }

    #[tokio::test]
    async fn roundtrip_without_secrets_and_stdio_shape() {
        let (_d, repo) = open_repo().await;
        let mut rec = sample_record("id-9", "local-tool");
        rec.transport = Transport::Stdio;
        rec.url = None;
        rec.command = Some("npx".into());
        rec.args = vec!["-y".into(), "some-mcp".into()];
        rec.auth_mode = AuthMode::None;
        rec.auth_config = AuthConfig::default();
        rec.env.clear();
        repo.insert(&rec).await.unwrap();
        assert_eq!(repo.get("id-9").await.unwrap().as_ref(), Some(&rec));
        let summary = McpServersRepo::redacted(&repo.get("id-9").await.unwrap().unwrap());
        assert!(!summary.auth.has_api_key);
        assert!(!summary.auth.has_oauth_client_secret);
        assert!(summary.env_keys.is_empty());
    }

    #[tokio::test]
    async fn get_missing_returns_none() {
        let (_d, repo) = open_repo().await;
        assert!(repo.get("missing").await.unwrap().is_none());
        assert!(repo.get_by_slug("missing").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn legacy_v1_rows_are_resealed_to_v2_by_migration() {
        // Pre-AAD rows hold v1 tokens (empty context). The contextual read
        // path must reject them before migration, and read back the exact
        // record after migrate_legacy_secrets re-seals them as v2.
        let (_d, repo) = open_repo().await;
        let rec = sample_record("id-1", "echo");
        repo.insert(&rec).await.unwrap();
        let crypto = test_crypto();
        let legacy_auth = crypto
            .encrypt(&serde_json::to_string(&rec.auth_config).unwrap())
            .unwrap();
        let legacy_env = crypto
            .encrypt(&serde_json::to_string(&rec.env).unwrap())
            .unwrap();
        assert!(legacy_auth.starts_with("v1:") && legacy_env.starts_with("v1:"));
        sqlx::query("UPDATE mcp_servers SET auth_config_enc = ?, env_enc = ? WHERE id = 'id-1'")
            .bind(&legacy_auth)
            .bind(&legacy_env)
            .execute(repo.pool())
            .await
            .unwrap();

        // Pre-migration: contextual read rejects the legacy tokens.
        assert!(repo.get("id-1").await.is_err());

        assert_eq!(repo.migrate_legacy_secrets().await.unwrap(), 1);
        assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&rec));

        // Idempotent: a second pass finds nothing to do and data survives.
        assert_eq!(repo.migrate_legacy_secrets().await.unwrap(), 0);
        assert_eq!(repo.get("id-1").await.unwrap().as_ref(), Some(&rec));
    }

    #[tokio::test]
    async fn legacy_migration_partial_failure_keeps_good_rows_intact() {
        // migrate_legacy_secrets processes rows one by one. If a later
        // row is corrupt, the pass must fail loudly (boot stops) — but
        // rows already resealed must remain fully readable, never
        // half-migrated. After the corrupt row is repaired, a second
        // pass finishes the job and a third is a no-op.
        let (_d, repo) = open_repo().await;
        let crypto = test_crypto();
        let good = sample_record("id-good", "good");
        let bad = sample_record("id-bad", "bad");
        repo.insert(&good).await.unwrap();
        repo.insert(&bad).await.unwrap();
        let legacy = |rec: &McpServerRecord| {
            (
                crypto
                    .encrypt(&serde_json::to_string(&rec.auth_config).unwrap())
                    .unwrap(),
                crypto
                    .encrypt(&serde_json::to_string(&rec.env).unwrap())
                    .unwrap(),
            )
        };
        let (good_auth, good_env) = legacy(&good);
        let (bad_auth, bad_env) = legacy(&bad);
        // Corrupt the bad row's ciphertext (valid hex shape, wrong bytes):
        // keep the v1: prefix so the migration selects it, then break the
        // payload so decrypt must fail.
        let corrupt: String = bad_auth
            .chars()
            .enumerate()
            .map(|(i, c)| if i > 3 { '0' } else { c })
            .collect();
        for (id, auth, env) in [
            ("id-good", &good_auth, &good_env),
            ("id-bad", &corrupt, &bad_env),
        ] {
            sqlx::query("UPDATE mcp_servers SET auth_config_enc = ?, env_enc = ? WHERE id = ?")
                .bind(auth)
                .bind(env)
                .bind(id)
                .execute(repo.pool())
                .await
                .unwrap();
        }

        // Pass 1: must fail on the corrupt row, not silently skip it.
        assert!(
            repo.migrate_legacy_secrets().await.is_err(),
            "corrupt legacy row must abort the migration pass"
        );
        // The good row (resealed before the failure, order-independent:
        // every row is resealed atomically by a single UPDATE) is either
        // fully migrated and readable, or — if processed after the bad
        // row — still legacy and rejected, never readable-but-wrong.
        match repo.get("id-good").await {
            Ok(Some(rec)) => assert_eq!(rec, good, "resealed row must round-trip exactly"),
            Err(_) => {
                // Not yet reached: token must still be the untouched v1.
                let enc: String = sqlx::query_scalar(
                    "SELECT auth_config_enc FROM mcp_servers WHERE id = 'id-good'",
                )
                .fetch_one(repo.pool())
                .await
                .unwrap();
                assert!(enc.starts_with("v1:"), "unreached row stays legacy: {enc}");
            }
            Ok(None) => panic!("good row vanished during failed migration"),
        }

        // Repair the corrupt row with its true legacy ciphertext; pass 2
        // must now complete everything, pass 3 must be a no-op.
        sqlx::query("UPDATE mcp_servers SET auth_config_enc = ? WHERE id = 'id-bad'")
            .bind(&bad_auth)
            .execute(repo.pool())
            .await
            .unwrap();
        let migrated = repo.migrate_legacy_secrets().await.unwrap();
        assert!(migrated >= 1, "pass 2 must finish the repaired row");
        assert_eq!(repo.get("id-good").await.unwrap().as_ref(), Some(&good));
        assert_eq!(repo.get("id-bad").await.unwrap().as_ref(), Some(&bad));
        assert_eq!(repo.migrate_legacy_secrets().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn transplanted_auth_config_across_rows_fails_to_decrypt() {
        // AAD binds auth_config to its row too (the env direction is covered
        // by transplanted_ciphertext_across_rows_fails_to_decrypt).
        let (_d, repo) = open_repo().await;
        repo.insert(&sample_record("id-1", "echo")).await.unwrap();
        repo.insert(&sample_record("id-2", "echo-2")).await.unwrap();
        let auth2: String =
            sqlx::query_scalar("SELECT auth_config_enc FROM mcp_servers WHERE id = 'id-2'")
                .fetch_one(repo.pool())
                .await
                .unwrap();
        sqlx::query("UPDATE mcp_servers SET auth_config_enc = ? WHERE id = 'id-1'")
            .bind(&auth2)
            .execute(repo.pool())
            .await
            .unwrap();
        assert!(repo.get("id-1").await.is_err());
    }

    #[tokio::test]
    async fn transplanted_env_to_auth_column_same_row_fails_to_decrypt() {
        // Cross-column transplant within one row: env ciphertext moved into
        // auth_config_enc must fail (distinct AAD contexts per column).
        let (_d, repo) = open_repo().await;
        repo.insert(&sample_record("id-1", "echo")).await.unwrap();
        let env_enc: String =
            sqlx::query_scalar("SELECT env_enc FROM mcp_servers WHERE id = 'id-1'")
                .fetch_one(repo.pool())
                .await
                .unwrap();
        sqlx::query("UPDATE mcp_servers SET auth_config_enc = ?, env_enc = ? WHERE id = 'id-1'")
            .bind(&env_enc)
            .bind(&env_enc)
            .execute(repo.pool())
            .await
            .unwrap();
        assert!(repo.get("id-1").await.is_err());
    }
}
