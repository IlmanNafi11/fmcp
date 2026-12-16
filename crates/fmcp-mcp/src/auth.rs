//! OAuth2 flows for upstream servers (plan 02 task 4): authorization-code
//! with PKCE, client-credentials, and refresh — credentials persisted
//! through a pluggable store (`OAuthCredentialRepo` in `fmcp-store` in
//! production, an in-memory fake in tests).
//!
//! Wiring (rmcp 0.9.1 real API):
//! - code flow: `AuthorizationManager` (metadata discovery →
//!   `configure_client` with our registered client → `get_authorization_url`
//!   mints PKCE + CSRF) → `exchange_code_for_token`. The manager (with its
//!   PKCE verifier + CSRF secret) is held in [`PendingAuthRegistry`] keyed
//!   by server id, TTL 10 min.
//! - persistence: [`DbCredentialStore`] adapts the store to rmcp's
//!   `CredentialStore` trait, so rmcp's token-exchange/refresh paths save
//!   into our encrypted table instead of the in-memory default.
//! - token vending: [`OAuthFlow::get_valid_token_ct`] returns a live access
//!   token (refreshing when expired). Refresh needs the discovered token
//!   endpoint, so it takes the server record; the supervisor (task 5)
//!   calls it when the record is known. A stale-but-unexpired token that
//!   the upstream rejects with 401 is refreshed once by the manager's
//!   connect path (see `connect_with_oauth`).
//! - client-credentials: rmcp 0.9.1 exposes no client-credentials grant on
//!   `AuthorizationManager`, so that flow posts directly with the `oauth2`
//!   client primitive.
//!
//! Raw error detail never leaves this module: every failure maps onto
//! [`UpstreamError`]; token values are never placed in error strings.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oauth2::basic::BasicClient;
use oauth2::{
    AccessToken, ClientId, ClientSecret, EmptyExtraTokenFields, EndpointNotSet, EndpointSet,
    RefreshToken, Scope, StandardTokenResponse, TokenResponse, TokenUrl,
};
use rmcp::transport::auth::{
    AuthError, AuthorizationManager, CredentialStore, OAuthState, OAuthTokenResponse,
    StoredCredentials as RmcpStoredCredentials,
};
use tokio::sync::Mutex;

use crate::error::UpstreamError;
use crate::types::{McpServerRecord, OAuth2Auth, StoredCredentials};
use fmcp_core::crypto::sha256_hex;
use fmcp_core::net::percent_decode_form;

/// Public handle for an in-flight code flow. The PKCE verifier stays
/// server-side in [`PendingAuthRegistry`]; callers only see these.
#[derive(Clone, PartialEq, Eq)]
pub struct PendingAuth {
    pub authorize_url: String,
    /// Admin that initiated the flow (`""` for handles built outside a
    /// real begin, e.g. tests).
    ///
    /// The raw CSRF `state` never leaves the registry: only its SHA-256
    /// hash is kept at rest, and the public handle carries no state value.
    pub admin_id: String,
}

impl std::fmt::Debug for PendingAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The authorize URL carries the raw CSRF `state` and the PKCE
        // challenge; never let it reach logs via `{:?}`. Show only the
        // origin (scheme + authority) so the provider stays identifiable.
        let origin = self
            .authorize_url
            .split_once("://")
            .map(|(scheme, rest)| {
                let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
                format!("{scheme}://{authority}/…")
            })
            .unwrap_or_else(|| "…".to_owned());
        f.debug_struct("PendingAuth")
            .field("authorize_url", &origin)
            .field("admin_id", &self.admin_id)
            .finish()
    }
}

/// Static message collapsing every client-config store failure (and
/// the store unavailable case) at the trait boundary: internal detail
/// (SQL, storage paths) must never reach the OAuth layer. Single
/// source of truth shared with the `fmcp-store` implementation.
pub const CLIENT_CONFIG_UNAVAILABLE: &str = "oauth client config store unavailable";

/// Upper bound on a DCR registration response body; anything larger is
/// refused before parsing (a hostile/compromised upstream must not be
/// able to force unbounded memory spend per authorize attempt).
const MAX_DCR_RESPONSE_BYTES: usize = 64 * 1024;

/// Upper bound on issued `client_id` / `client_secret` lengths accepted
/// from a registration response (bytes).
const MAX_DCR_CLIENT_FIELD_LEN: usize = 512;

/// Constant-time byte equality (lengths are not secret here: both sides
/// are sha256 hex digests).
fn ct_eq(a: &str, b: &str) -> bool {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let mut diff: u8 = if x.len() == y.len() { 0 } else { 1 };
    let n = x.len().max(y.len());
    for i in 0..n {
        let xv = if i < x.len() { x[i] } else { 0 };
        let yv = if i < y.len() { y[i] } else { 0 };
        diff |= xv ^ yv;
    }
    diff == 0
}

/// Object-safe credential backend. Implemented by `fmcp-store`'s
/// `OAuthCredentialRepo` (encrypted SQLite) and by test fakes. `fmcp-mcp`
/// cannot depend on `fmcp-store` (`fmcp-store` depends on this crate), so
/// the trait lives here and the store repo implements it.
#[async_trait]
pub trait CredentialBackend: Send + Sync {
    async fn load(&self, server_id: &str) -> Result<Option<StoredCredentials>, UpstreamError>;
    async fn save(&self, server_id: &str, creds: &StoredCredentials) -> Result<(), UpstreamError>;
    async fn clear(&self, server_id: &str) -> Result<(), UpstreamError>;
}

/// Persistence for the per-server OAuth *client* configuration (client_id /
/// client_secret from manual entry or automatic RFC 7591 registration).
/// Implemented by `McpServersRepo` in fmcp-store (encrypted at rest); kept
/// separate from [`CredentialBackend`] (tokens) so the shipped binary can
/// persist DCR-issued clients without also changing token storage.
#[async_trait]
pub trait ClientConfigBackend: Send + Sync {
    async fn load_oauth2(&self, server_id: &str) -> Result<Option<OAuth2Auth>, UpstreamError>;
    async fn save_oauth2(&self, server_id: &str, oauth: &OAuth2Auth) -> Result<(), UpstreamError>;
}

/// Adapts the credential backend to rmcp's `CredentialStore` trait so that
/// rmcp's token-exchange/refresh paths persist into our encrypted store.
#[derive(Clone)]
pub struct DbCredentialStore {
    backend: Arc<dyn CredentialBackend>,
    server_id: String,
}

impl std::fmt::Debug for DbCredentialStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbCredentialStore")
            .field("server_id", &self.server_id)
            .finish_non_exhaustive()
    }
}

impl DbCredentialStore {
    pub fn new<B: CredentialBackend + 'static>(backend: B, server_id: String) -> Self {
        Self {
            backend: Arc::new(backend),
            server_id,
        }
    }

    pub fn from_backend(backend: Arc<dyn CredentialBackend>, server_id: String) -> Self {
        Self { backend, server_id }
    }

    pub fn backend(&self) -> Arc<dyn CredentialBackend> {
        self.backend.clone()
    }
}

/// Upper bound applied to a provider-supplied `expires_in`: 366 days.
/// A malicious/buggy IdP answering `expires_in = 2^63` must not pin the
/// credential as "never expires" (refresh would never run) nor, via
/// overflow fallback to `now`, make it expire instantly and hammer the
/// token endpoint on every call. Clamp instead: the stored expiry stays
/// finite and refresh-ahead logic keeps working.
const MAX_EXPIRES_IN_SECS: u64 = 366 * 24 * 60 * 60;

fn expires_at_from(expires_in: Option<Duration>) -> String {
    let secs = expires_in
        .map_or(0, |d| d.as_secs())
        .min(MAX_EXPIRES_IN_SECS);
    let now = time::OffsetDateTime::now_utc();
    let at = now
        .checked_add(time::Duration::seconds(secs as i64))
        .unwrap_or(now + time::Duration::seconds(MAX_EXPIRES_IN_SECS as i64));
    // Static format on a real instant: infallible in practice, but no
    // panic path in production code — fall back to `now`'s own
    // formatting (same helper the rest of the crate trusts).
    at.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| fmcp_core::datetime::now_rfc3339())
}

fn to_stored(token: &OAuthTokenResponse, client_id: &str) -> StoredCredentials {
    let scope = token
        .scopes()
        .map(|s| {
            s.iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|s| !s.is_empty());
    StoredCredentials {
        client_id: client_id.to_string(),
        client_secret: None,
        access_token: token.access_token().secret().to_string(),
        refresh_token: token.refresh_token().map(|t| t.secret().to_string()),
        expires_at: expires_at_from(token.expires_in()),
        scope,
        token_type: Some(token.token_type().as_ref().to_string()),
    }
}

fn to_rmcp_token(creds: &StoredCredentials) -> OAuthTokenResponse {
    let mut resp =
        StandardTokenResponse::<EmptyExtraTokenFields, oauth2::basic::BasicTokenType>::new(
            AccessToken::new(creds.access_token.clone()),
            oauth2::basic::BasicTokenType::Bearer,
            EmptyExtraTokenFields {},
        );
    let remaining = parse_rfc3339(&creds.expires_at)
        .map(|exp| {
            let delta = exp - time::OffsetDateTime::now_utc();
            Duration::from_secs(delta.whole_seconds().max(0) as u64)
        })
        .unwrap_or(Duration::ZERO);
    resp.set_expires_in(Some(&remaining));
    if let Some(rt) = &creds.refresh_token {
        resp.set_refresh_token(Some(RefreshToken::new(rt.clone())));
    }
    if let Some(scope) = &creds.scope {
        let scopes: Vec<Scope> = scope
            .split_whitespace()
            .map(|s| Scope::new(s.to_string()))
            .collect();
        if !scopes.is_empty() {
            resp.set_scopes(Some(scopes));
        }
    }
    resp
}

fn parse_rfc3339(s: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
}

#[async_trait]
impl CredentialStore for DbCredentialStore {
    async fn load(&self) -> Result<Option<RmcpStoredCredentials>, AuthError> {
        let creds = self
            .backend
            .load(&self.server_id)
            .await
            .map_err(|e| AuthError::InternalError(e.detail().to_string()))?;
        Ok(creds.map(|c| RmcpStoredCredentials {
            client_id: c.client_id.clone(),
            token_response: Some(to_rmcp_token(&c)),
        }))
    }

    async fn save(&self, credentials: RmcpStoredCredentials) -> Result<(), AuthError> {
        let Some(token) = credentials.token_response.as_ref() else {
            return Err(AuthError::InternalError(
                "credential save without token response".into(),
            ));
        };
        let mut stored = to_stored(token, &credentials.client_id);
        // Refresh saves omit client_secret (rmcp tokens carry none); keep
        // the stored secret so a refresh never wipes it.
        if let Ok(Some(existing)) = self.backend.load(&self.server_id).await {
            stored.client_secret = existing.client_secret.clone();
            if stored.client_id.is_empty() {
                stored.client_id = existing.client_id.clone();
            }
            // A refresh response may omit a new refresh token; keep the old.
            if stored.refresh_token.is_none() {
                stored.refresh_token = existing.refresh_token.clone();
            }
        }
        self.backend
            .save(&self.server_id, &stored)
            .await
            .map_err(|e| AuthError::InternalError(e.detail().to_string()))
    }

    async fn clear(&self) -> Result<(), AuthError> {
        self.backend
            .clear(&self.server_id)
            .await
            .map_err(|e| AuthError::InternalError(e.detail().to_string()))
    }
}

const PENDING_TTL: Duration = Duration::from_secs(10 * 60);

struct PendingEntry {
    /// Server this flow belongs to; returned on completion so the
    /// global callback can identify the flow from `state` alone.
    server_id: String,
    manager: AuthorizationManager,
    /// sha256 hex of the CSRF `state` value; the raw state is never stored.
    state_hash: String,
    /// Admin that began the flow; completion is bound to this initiator.
    admin_id: String,
    /// Full provider authorize URL minted at begin time.
    authorize_url: String,
    expires: std::time::Instant,
}

/// In-memory registry of in-flight code flows, keyed by server id.
/// One pending flow per server; beginning a new one replaces the old.
#[derive(Default)]
pub struct PendingAuthRegistry {
    inner: Arc<Mutex<HashMap<String, PendingEntry>>>,
}

impl std::fmt::Debug for PendingAuthRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingAuthRegistry")
            .finish_non_exhaustive()
    }
}

impl PendingAuthRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    async fn insert(
        &self,
        server_id: String,
        manager: AuthorizationManager,
        csrf: String,
        admin_id: String,
        authorize_url: String,
    ) {
        // Structural fail-safe: never store an entry whose state hash is
        // sha256("") — a callback with an empty/missing `state` would
        // otherwise hash-match it. `begin_code_flow` already rejects
        // providers that mint no state; this guard keeps the invariant
        // true for every future caller of `insert`.
        if csrf.is_empty() {
            return;
        }
        let state_hash = sha256_hex(&csrf);
        let mut map = self.inner.lock().await;
        map.insert(
            server_id.clone(),
            PendingEntry {
                server_id,
                manager,
                state_hash,
                admin_id,
                authorize_url,
                expires: std::time::Instant::now() + PENDING_TTL,
            },
        );
    }

    /// Atomically take the pending manager only when the entry's
    /// initiator is `expected_admin`, the entry is unexpired, and the
    /// incoming state's hash matches. [Review: this is the callback's
    /// authoritative check — splitting it into a `pending_for` peek
    /// plus a separate take left a race where a second admin replacing
    /// the flow mid-callback could be completed under the first
    /// admin's authority.]
    async fn take_if_state_matches_for_admin(
        &self,
        incoming_state: &str,
        expected_admin: &str,
    ) -> Option<(String, AuthorizationManager)> {
        if incoming_state.is_empty() || expected_admin.is_empty() {
            return None;
        }
        let incoming_hash = sha256_hex(incoming_state);
        let mut map = self.inner.lock().await;
        let now = std::time::Instant::now();
        // Expired entries are pruned in the same pass; a wrong admin or
        // a wrong state never removes a live entry.
        map.retain(|_, e| e.expires > now);
        let server_id = map
            .iter()
            .find(|(_, e)| ct_eq(&incoming_hash, &e.state_hash) && e.admin_id == expected_admin)
            .map(|(id, _)| id.clone())?;
        let entry = map.remove(&server_id)?;
        Some((entry.server_id, entry.manager))
    }

    /// Peek the pending `PendingAuth` for a server without consuming it.
    /// Returns the FULL authorize URL minted at begin time.
    pub async fn pending_for(&self, server_id: &str) -> Option<PendingAuth> {
        let map = self.inner.lock().await;
        map.get(server_id).map(|e| PendingAuth {
            authorize_url: e.authorize_url.clone(),
            admin_id: e.admin_id.clone(),
        })
    }

    async fn prune_expired(&self) {
        let mut map = self.inner.lock().await;
        let now = std::time::Instant::now();
        map.retain(|_, e| e.expires > now);
    }
}

/// Test/fake backend (also handy for single-process tools).
#[derive(Default)]
pub struct InMemoryBackend {
    inner: Mutex<HashMap<String, StoredCredentials>>,
}

impl std::fmt::Debug for InMemoryBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InMemoryBackend").finish_non_exhaustive()
    }
}

#[async_trait]
impl CredentialBackend for InMemoryBackend {
    async fn load(&self, server_id: &str) -> Result<Option<StoredCredentials>, UpstreamError> {
        Ok(self.inner.lock().await.get(server_id).cloned())
    }

    async fn save(&self, server_id: &str, creds: &StoredCredentials) -> Result<(), UpstreamError> {
        self.inner
            .lock()
            .await
            .insert(server_id.to_string(), creds.clone());
        Ok(())
    }

    async fn clear(&self, server_id: &str) -> Result<(), UpstreamError> {
        self.inner.lock().await.remove(server_id);
        Ok(())
    }
}

/// Drives OAuth2 for all upstreams. Constructed once at boot (task 5/6 wire
/// it into the supervisor and REST handlers).
pub struct OAuthFlow {
    backend: Arc<dyn CredentialBackend>,
    client_configs: Option<Arc<dyn ClientConfigBackend>>,
    pending: PendingAuthRegistry,
    public_base_url: Option<String>,
    allow_cidrs: Vec<(std::net::IpAddr, u8)>,
    /// Serializes DCR registration + persistence across concurrent
    /// begins: without it, two overlapping begins for one server each
    /// POST a registration (orphaned clients at the provider) and the
    /// loser's authorize URL would reference a client that was never
    /// persisted. Registration is rare, so one lock for all servers is
    /// fine; the waiter re-checks the backend before registering.
    dcr_lock: Arc<Mutex<()>>,
    http: reqwest::Client,
}

impl std::fmt::Debug for OAuthFlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthFlow")
            .field("public_base_url", &self.public_base_url)
            .finish_non_exhaustive()
    }
}

impl OAuthFlow {
    /// Fallible constructor: `Err` only when the guarded client
    /// cannot build even without the platform TLS store. There is
    /// deliberately no panicking wrapper on this public API —
    /// tests/benches use `fmcp_mcp::fixture::test_support`.
    pub fn try_new<B: CredentialBackend + 'static>(
        backend: B,
        pending: PendingAuthRegistry,
        public_base_url: Option<String>,
    ) -> Result<Self, String> {
        Self::try_from_backend(Arc::new(backend), pending, public_base_url)
    }

    /// Fallible backend-sharing constructor.
    pub fn try_from_backend(
        backend: Arc<dyn CredentialBackend>,
        pending: PendingAuthRegistry,
        public_base_url: Option<String>,
    ) -> Result<Self, String> {
        Self::try_with_allowlist(backend, None, pending, public_base_url, Vec::new())
    }

    /// [`Self::try_from_backend`] with the SEC-01 connect-time SSRF allowlist
    /// applied to the discovery/token client. Fallible: this client POSTs
    /// client_secret to discovery-derived token endpoints, so it must
    /// never silently drop the CIDR resolver — a double build failure
    /// is an `Err` the caller surfaces, never an unguarded client.
    pub fn try_with_allowlist(
        backend: Arc<dyn CredentialBackend>,
        client_configs: Option<Arc<dyn ClientConfigBackend>>,
        pending: PendingAuthRegistry,
        public_base_url: Option<String>,
        allow_cidrs: Vec<(std::net::IpAddr, u8)>,
    ) -> Result<Self, String> {
        Ok(Self {
            backend,
            client_configs,
            pending,
            public_base_url,
            allow_cidrs: allow_cidrs.clone(),
            dcr_lock: Arc::new(Mutex::new(())),
            http: crate::connect::guarded_client_with_timeout(
                &allow_cidrs,
                Some(Duration::from_secs(30)),
            )?,
        })
    }

    /// The SEC-01 CIDR allowlist this flow was wired with.
    pub fn allow_cidrs(&self) -> &[(std::net::IpAddr, u8)] {
        &self.allow_cidrs
    }

    /// Whether a [`ClientConfigBackend`] is wired (automatic DCR can
    /// persist its issued client). Test/wiring introspection, mirroring
    /// [`Self::allow_cidrs`].
    pub fn has_client_config_backend(&self) -> bool {
        self.client_configs.is_some()
    }

    fn callback_url(&self) -> Result<String, UpstreamError> {
        let base = self
            .public_base_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| UpstreamError::Config("public_base_url is required for OAuth".into()))?;
        Ok(format!("{}/api/oauth/callback", base.trim_end_matches('/')))
    }

    fn server_url(rec: &McpServerRecord) -> Result<String, UpstreamError> {
        rec.url
            .as_deref()
            .filter(|u| !u.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| UpstreamError::Config("oauth upstream requires url".into()))
    }

    /// Stored-client lookup: the record's own manual client (non-empty
    /// `client_id`) wins; otherwise the persisted config backend.
    /// `Ok(None)` = no stored client anywhere. Backend failures
    /// collapse to [`CLIENT_CONFIG_UNAVAILABLE`].
    async fn load_stored_client(
        &self,
        rec: &McpServerRecord,
    ) -> Result<Option<OAuth2Auth>, UpstreamError> {
        if let Some(o) = rec
            .auth_config
            .oauth2
            .clone()
            .filter(|o| !o.client_id.trim().is_empty())
        {
            return Ok(Some(o));
        }
        match &self.client_configs {
            Some(backend) => Ok(backend
                .load_oauth2(&rec.id)
                .await
                .map_err(|_| UpstreamError::Config(CLIENT_CONFIG_UNAVAILABLE.into()))?
                .filter(|o| !o.client_id.trim().is_empty())),
            None => Ok(None),
        }
    }

    /// Resolve the OAuth client for an *authorize* (`begin_code_flow`)
    /// only: a stored manual client wins and is never overwritten;
    /// otherwise run automatic RFC 7591 registration and persist the
    /// issued client before returning. Registration is serialized
    /// (`dcr_lock`) with a backend re-check inside the lock, so
    /// concurrent begins register exactly once. Refresh and
    /// client-credentials must NOT use this — they require a stored
    /// client via [`Self::require_stored_client`] (design: DCR is an
    /// authorize-time behavior only).
    pub async fn resolve_client_config(
        &self,
        rec: &McpServerRecord,
        redirect_uri: &str,
        metadata: &rmcp::transport::auth::AuthorizationMetadata,
    ) -> Result<OAuth2Auth, UpstreamError> {
        if let Some(stored) = self.load_stored_client(rec).await? {
            return Ok(stored);
        }
        let backend = self.client_configs.as_ref().ok_or_else(|| {
            UpstreamError::Config(
                "oauth provider does not support automatic client registration; enter a Client ID in server settings"
                    .into(),
            )
        })?;
        let _guard = self.dcr_lock.lock().await;
        // A concurrent begin may have registered + persisted while we
        // waited for the lock; reuse its client instead of registering
        // a second (orphaned) one.
        if let Some(stored) = self.load_stored_client(rec).await? {
            return Ok(stored);
        }
        let scopes = rec
            .auth_config
            .oauth2
            .as_ref()
            .map(|o| o.scopes.clone())
            .unwrap_or_default();
        let mut issued = self.dcr_register(metadata, redirect_uri, scopes).await?;
        // Carry operator pins (authorize/token URLs) into the issued
        // value so persistence via wholesale save cannot drop them.
        if let Some(existing) = rec.auth_config.oauth2.as_ref() {
            if issued.authorize_url.is_none() {
                issued.authorize_url = existing.authorize_url.clone();
            }
            if issued.token_url.is_none() {
                issued.token_url = existing.token_url.clone();
            }
        }
        backend
            .save_oauth2(&rec.id, &issued)
            .await
            .map_err(|_| UpstreamError::Config(CLIENT_CONFIG_UNAVAILABLE.into()))?;
        Ok(issued)
    }

    /// Stored client for non-authorize paths (token refresh,
    /// client-credentials): never registers. A blank/absent client is
    /// an actionable Config error, not a silent DCR.
    async fn require_stored_client(
        &self,
        rec: &McpServerRecord,
    ) -> Result<OAuth2Auth, UpstreamError> {
        self.load_stored_client(rec).await?.ok_or_else(|| {
            UpstreamError::Config(
                "oauth server has no stored client; enter a Client ID in server settings or authorize the server"
                    .into(),
            )
        })
    }

    /// RFC 7591 registration POST via the guarded client. The
    /// `registration_endpoint` is validated against the SEC-01 policy
    /// before any payload is sent (SSRF: a discovery document pointing
    /// registration at a metadata host must never receive the POST).
    /// Provider error bodies are never surfaced — only the status is
    /// logged.
    async fn dcr_register(
        &self,
        metadata: &rmcp::transport::auth::AuthorizationMetadata,
        redirect_uri: &str,
        scopes: Vec<String>,
    ) -> Result<OAuth2Auth, UpstreamError> {
        let refused = || {
            UpstreamError::Config(
                "automatic client registration was refused by the provider; enter a Client ID in server settings"
                    .into(),
            )
        };
        let unsupported = || {
            UpstreamError::Config(
                "oauth provider does not support automatic client registration; enter a Client ID in server settings"
                    .into(),
            )
        };
        let registration_url = metadata
            .registration_endpoint
            .as_deref()
            .filter(|u| !u.trim().is_empty())
            .ok_or_else(unsupported)?;
        validate_discovered_endpoint(registration_url, None, &self.allow_cidrs, "registration")
            .map_err(|_| refused())?;
        let method = select_token_auth_method(metadata).ok_or_else(unsupported)?;
        let payload = serde_json::json!({
            "client_name": "FMCP",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": method,
        });
        let resp = self
            .http
            .post(registration_url)
            .json(&payload)
            .send()
            .await
            .map_err(|_| refused())?;
        let status = resp.status();
        if !status.is_success() {
            tracing::debug!(status = %status, "oauth: DCR refused");
            return Err(refused());
        }
        // Bounded body read: refuse oversized registration responses
        // before parsing/persisting anything from them.
        let bytes = resp.bytes().await.map_err(|_| refused())?;
        if bytes.len() > MAX_DCR_RESPONSE_BYTES {
            return Err(refused());
        }
        let body: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| refused())?;
        let client_id = body
            .get("client_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty() && s.len() <= MAX_DCR_CLIENT_FIELD_LEN)
            .ok_or_else(refused)?;
        let client_secret = body
            .get("client_secret")
            .and_then(|v| v.as_str())
            .filter(|s| s.len() <= MAX_DCR_CLIENT_FIELD_LEN)
            .map(str::to_string);
        Ok(OAuth2Auth {
            client_id: client_id.to_string(),
            client_secret,
            scopes,
            authorize_url: None,
            token_url: None,
        })
    }

    /// Provider metadata discovery for `begin_code_flow` (the one path
    /// that resolves its client *before* a manager exists, so DCR can
    /// run against the discovered registration endpoint). Endpoint
    /// policy validation happens inside [`Self::configured_manager`]
    /// and — for the registration endpoint — in `dcr_register` itself,
    /// before any payload is sent.
    async fn discover_metadata(
        &self,
        rec: &McpServerRecord,
    ) -> Result<rmcp::transport::auth::AuthorizationMetadata, UpstreamError> {
        let server_url = Self::server_url(rec)?;
        let mut manager = AuthorizationManager::new(server_url)
            .await
            .map_err(map_auth_error)?;
        manager
            .with_client(self.http.clone())
            .map_err(map_auth_error)?;
        manager.discover_metadata().await.map_err(map_auth_error)
    }

    /// Build the rmcp manager around an *already-resolved* client.
    /// Callers resolve first: `begin_code_flow` may run DCR, while
    /// refresh/client-credentials require a stored client — this
    /// helper itself never registers anything.
    async fn configured_manager(
        &self,
        rec: &McpServerRecord,
        resolved: &OAuth2Auth,
        redirect_uri: &str,
    ) -> Result<
        (
            AuthorizationManager,
            rmcp::transport::auth::AuthorizationMetadata,
        ),
        UpstreamError,
    > {
        let server_url = Self::server_url(rec)?;
        let record_oauth = rec.auth_config.oauth2.clone().unwrap_or_default();
        let mut manager = AuthorizationManager::new(server_url)
            .await
            .map_err(map_auth_error)?;
        manager
            .with_client(self.http.clone())
            .map_err(map_auth_error)?;
        tracing::debug!(server_id = %rec.id, "oauth: manager created");
        let metadata = manager.discover_metadata().await.map_err(map_auth_error)?;
        validate_discovered_endpoint(
            &metadata.token_endpoint,
            record_oauth.token_url.as_deref(),
            &self.allow_cidrs,
            "token",
        )?;
        validate_discovered_endpoint(
            &metadata.authorization_endpoint,
            record_oauth.authorize_url.as_deref(),
            &self.allow_cidrs,
            "authorize",
        )?;
        // rmcp 0.9.1 keeps `metadata` private and only assigns it inside
        // `OAuthState::start_authorization` / `set_credentials`. The former
        // also runs rmcp's hidden DCR (`register_client`, hardcoded
        // `"none"`, discards the issued client as `"mcp-client"` on
        // failure) — so bootstrap metadata assignment via
        // `set_credentials` with a throwaway token BEFORE our real
        // credential store is installed. The dummy token lands only in
        // rmcp's default in-memory store and is discarded when the
        // store is replaced below; it never touches `self.backend`.
        let dummy = OAuthTokenResponse::new(
            AccessToken::new("fmcp-bootstrap".into()),
            oauth2::basic::BasicTokenType::Bearer,
            EmptyExtraTokenFields {},
        );
        let mut state = OAuthState::Unauthorized(manager);
        state
            .set_credentials(&record_oauth.client_id, dummy)
            .await
            .map_err(map_auth_error)?;
        let mut manager = match state {
            OAuthState::Authorized(m) => m,
            _ => {
                return Err(UpstreamError::Protocol(
                    "oauth: not in authorized state after set_credentials".into(),
                ));
            }
        };
        manager.set_credential_store(DbCredentialStore::from_backend(
            self.backend.clone(),
            rec.id.clone(),
        ));
        manager
            .configure_client(rmcp::transport::auth::OAuthClientConfig {
                client_id: resolved.client_id.clone(),
                client_secret: resolved.client_secret.clone(),
                scopes: resolved.scopes.clone(),
                redirect_uri: redirect_uri.to_string(),
            })
            .map_err(map_auth_error)?;
        Ok((manager, metadata))
    }

    /// Peek the pending code flow for a server without consuming it.
    pub async fn pending_for(&self, server_id: &str) -> Option<PendingAuth> {
        self.pending.pending_for(server_id).await
    }

    /// Begin authorization-code + PKCE. Returns the provider authorize URL
    /// (with `code_challenge_method=S256`) and the CSRF state to echo back.
    /// `admin_id` is the authenticated admin initiating the flow; it is
    /// stored with the pending entry.
    pub async fn begin_code_flow(
        &self,
        rec: &McpServerRecord,
        admin_id: &str,
        server_id: &str,
    ) -> Result<PendingAuth, UpstreamError> {
        let callback = self.callback_url()?;
        let metadata = self.discover_metadata(rec).await?;
        let resolved = self
            .resolve_client_config(rec, &callback, &metadata)
            .await?;
        let (manager, _metadata) = self.configured_manager(rec, &resolved, &callback).await?;
        let scope_refs: Vec<&str> = resolved.scopes.iter().map(String::as_str).collect();
        let url = manager
            .get_authorization_url(&scope_refs)
            .await
            .map_err(map_auth_error)?;
        let csrf = extract_query_param(&url, "state").unwrap_or_default();
        if csrf.is_empty() {
            return Err(UpstreamError::AuthRequired(
                "oauth provider minted no state parameter".into(),
            ));
        }
        self.pending
            .insert(
                server_id.to_string(),
                manager,
                csrf,
                admin_id.to_string(),
                url.clone(),
            )
            .await;
        Ok(PendingAuth {
            authorize_url: url,
            admin_id: admin_id.to_string(),
        })
    }

    /// Complete the code flow identified by its returned `state`: verify
    /// against the pending CSRF secret, exchange `code` (PKCE verifier is
    /// consumed inside rmcp), persist via [`DbCredentialStore`].
    ///
    /// The pending entry is taken atomically only when its initiator is
    /// `expected_admin`, it is unexpired, and the incoming state
    /// constant-time-matches (by sha256 hash). Any mismatch returns
    /// `AuthRequired` and KEEPs a live pending flow alive — so a second
    /// admin replacing the flow between the callback's initiator peek
    /// and this call can never be completed under the first admin's
    /// authority, and a wrong/guessed state never burns the real flow.
    pub async fn complete_code_flow_by_state(
        &self,
        expected_admin: &str,
        code: &str,
        state: &str,
    ) -> Result<String, UpstreamError> {
        self.pending.prune_expired().await;
        // Empty incoming state can never match a stored hash (begin rejects
        // providers that mint no state); the authoritative check is the
        // stored-hash compare in `take_if_state_matches_for_admin` below.
        if state.is_empty() {
            return Err(UpstreamError::AuthRequired("oauth state mismatch".into()));
        }
        let (server_id, manager) = self
            .pending
            .take_if_state_matches_for_admin(state, expected_admin)
            .await
            .ok_or_else(|| UpstreamError::AuthRequired("oauth state mismatch".into()))?;
        // rmcp's exchange_code_for_token also compares `state` against its
        // internal AuthorizationState secret and saves via CredentialStore.
        manager
            .exchange_code_for_token(code, state)
            .await
            .map_err(map_auth_error)?;
        Ok(server_id)
    }

    /// Client-credentials grant: POST to the discovered token endpoint,
    /// persist the returned token (this grant issues no refresh token).
    pub async fn client_credentials(&self, rec: &McpServerRecord) -> Result<(), UpstreamError> {
        // Stored client only — never DCR on this grant (design: DCR is
        // authorize-time only for `oauth2_code`).
        let oauth = self.require_stored_client(rec).await?;
        // rmcp's configure_client always parses the redirect URI; this grant
        // never uses the redirect, but the manager's own server URL is a
        // syntactically valid placeholder.
        let placeholder_redirect = Self::server_url(rec)?;
        let (_manager, metadata) = self
            .configured_manager(rec, &oauth, &placeholder_redirect)
            .await?;
        let token =
            exchange_client_credentials(&metadata.token_endpoint, &oauth, &self.http).await?;
        let mut stored = to_stored(&token, &oauth.client_id.clone());
        stored.client_secret = oauth.client_secret.clone();
        tracing::debug!(server_id = %rec.id, "oauth: cc token acquired");
        self.backend.save(&rec.id, &stored).await?;
        Ok(())
    }

    /// Unbounded refresh core: refreshes the stored token via rmcp
    /// (which persists the new token through [`DbCredentialStore`])
    /// and returns the new access token. Only ever called behind
    /// the CT bound in [`Self::refresh_ct`].
    async fn refresh_inner(&self, rec: &McpServerRecord) -> Result<String, UpstreamError> {
        // Stored client only — a background refresh must never
        // register a new client (its placeholder redirect URI would
        // not match the authorize callback).
        let stored = self.require_stored_client(rec).await?;
        let placeholder_redirect = Self::server_url(rec)?;
        let (manager, _metadata) = self
            .configured_manager(rec, &stored, &placeholder_redirect)
            .await?;
        let fresh = manager.refresh_token().await.map_err(map_auth_error)?;
        Ok(fresh.access_token().secret().to_string())
    }

    /// Cancellation-bounded token vending for connect paths: when
    /// `ct` fires (probe deadline, supervisor teardown), the whole
    /// refresh — discovery plus the token POST inside rmcp — stops
    /// at the next await point instead of running to the HTTP
    /// client's own timeout in the background. Cancellation maps to
    /// `Unavailable` (retryable) so a probe deadline reads as a
    /// timeout, never as an auth failure. The underlying rmcp
    /// futures are dropped, not aborted server-side: a refresh POST
    /// already sent may still persist server-side, which is safe
    /// (the stored token simply rotates).
    pub async fn get_valid_token_ct(
        &self,
        rec: &McpServerRecord,
        ct: &tokio_util::sync::CancellationToken,
    ) -> Result<String, UpstreamError> {
        // Bound the initial load by `ct` too: an unbounded DB read
        // here would outlive the probe/supervisor deadline about
        // which `refresh_ct` can do nothing. Cancellation maps to
        // `Unavailable` (retryable timeout semantics), never
        // `AuthRequired`, mirroring `refresh_ct`.
        let creds = tokio::select! {
            biased;
            _ = ct.cancelled() => {
                return Err(UpstreamError::Unavailable(
                    "oauth credential load cancelled".into(),
                ));
            }
            r = self.backend.load(&rec.id) => r?,
        }
        .ok_or_else(|| UpstreamError::AuthRequired("no oauth credentials".into()))?;
        if !creds.is_expired(&fmcp_core::datetime::now_rfc3339()) {
            return Ok(creds.access_token.clone());
        }
        self.refresh_ct(rec, ct).await
    }

    /// Bounded refresh core; see [`Self::get_valid_token_ct`].
    pub async fn refresh_ct(
        &self,
        rec: &McpServerRecord,
        ct: &tokio_util::sync::CancellationToken,
    ) -> Result<String, UpstreamError> {
        tokio::select! {
            biased;
            _ = ct.cancelled() => Err(UpstreamError::Unavailable(
                "oauth token refresh cancelled".into()
            )),
            r = self.refresh_inner(rec) => r,
        }
    }

    /// Forget stored credentials (revoke/logout path).
    pub async fn clear(&self, server_id: &str) -> Result<(), UpstreamError> {
        self.backend.clear(server_id).await
    }
}

/// Pick the RFC 7591 `token_endpoint_auth_method` this client can
/// speak: `"none"` when advertised or when the field is absent, else
/// `"client_secret_basic"` when advertised, else `None` (DCR unsupported
/// this cycle).
pub fn select_token_auth_method(
    metadata: &rmcp::transport::auth::AuthorizationMetadata,
) -> Option<&'static str> {
    let advertised = metadata
        .additional_fields
        .get("token_endpoint_auth_methods_supported")
        .and_then(|v| v.as_array());
    // Absent field (None) defaults to "none" per RFC 7591; a present
    // list must advertise the method explicitly.
    let has = |name: &str| advertised.is_some_and(|a| a.iter().any(|v| v.as_str() == Some(name)));
    if advertised.is_none() || has("none") {
        Some("none")
    } else if has("client_secret_basic") {
        Some("client_secret_basic")
    } else {
        None
    }
}

fn extract_query_param(url: &str, name: &str) -> Option<String> {
    let query = url.split('?').nth(1)?;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == name {
            return Some(percent_decode_form(v));
        }
    }
    None
}

/// SEC-A1: validate a discovery-minted endpoint against the same policy
/// registration validation enforces for configured URLs, and pin it to
/// the operator-configured endpoint when one is set. Discovery runs
/// inside rmcp from the (admin-configured, hence trusted-to-register)
/// server URL, but the discovered `token_endpoint` /
/// `authorization_endpoint` are server-controlled strings: without this
/// check a malicious/compromised upstream could redirect the
/// client_secret POST to an arbitrary global host. The connect-time
/// guarded resolver still bounds every dialed address; this is the
/// pre-secret policy + pin layer. Error strings are static (never echo
/// the URL or any credential).
fn validate_discovered_endpoint(
    discovered: &str,
    configured: Option<&str>,
    allow_cidrs: &[(std::net::IpAddr, u8)],
    what: &str,
) -> Result<(), UpstreamError> {
    fmcp_core::net::validate_endpoint_url(discovered, allow_cidrs).map_err(|reason| {
        UpstreamError::Config(format!(
            "oauth: discovered {what} endpoint rejected: {reason}"
        ))
    })?;
    if let Some(cfg) = configured.map(str::trim).filter(|u| !u.is_empty()) {
        let pinned = fmcp_core::net::url_origin(cfg);
        let found = fmcp_core::net::url_origin(discovered);
        if pinned != found {
            return Err(UpstreamError::Config(format!(
                "oauth: discovered {what} endpoint does not match configured endpoint"
            )));
        }
    }
    Ok(())
}

fn build_oauth_client(
    token_endpoint: &str,
    oauth: &OAuth2Auth,
) -> Result<
    BasicClient<EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>,
    UpstreamError,
> {
    let mut builder = BasicClient::new(ClientId::new(oauth.client_id.clone())).set_token_uri(
        TokenUrl::new(token_endpoint.to_string())
            .map_err(|e| UpstreamError::Config(format!("invalid token url: {e}")))?,
    );
    if let Some(secret) = &oauth.client_secret {
        builder = builder.set_client_secret(ClientSecret::new(secret.clone()));
    }
    Ok(builder)
}

async fn exchange_client_credentials(
    token_endpoint: &str,
    oauth: &OAuth2Auth,
    http: &reqwest::Client,
) -> Result<OAuthTokenResponse, UpstreamError> {
    let client = build_oauth_client(token_endpoint, oauth)?;
    let mut req = client.exchange_client_credentials();
    for scope in &oauth.scopes {
        req = req.add_scope(Scope::new(scope.clone()));
    }
    req.request_async(http).await.map_err(|e| {
        tracing::debug!(err = %e, "oauth: client-credentials exchange failed");
        UpstreamError::Protocol(format!("client credentials exchange: {e}"))
    })
}

pub(crate) fn map_auth_error(e: AuthError) -> UpstreamError {
    match e {
        AuthError::AuthorizationRequired | AuthError::TokenRefreshFailed(_) => {
            UpstreamError::AuthRequired("authorization required".into())
        }
        AuthError::NoAuthorizationSupport => {
            UpstreamError::Config("upstream does not advertise oauth authorization support".into())
        }
        AuthError::HttpError(inner) => {
            let status = inner.status().map(|s| s.as_u16());
            if matches!(status, Some(401) | Some(403)) {
                UpstreamError::AuthRequired(format!("http {status:?}"))
            } else {
                UpstreamError::Protocol(format!("{inner}"))
            }
        }
        other => {
            let msg = other.to_string();
            if msg.contains("401") || msg.contains("Unauthorized") {
                UpstreamError::AuthRequired(msg)
            } else {
                UpstreamError::Protocol(msg)
            }
        }
    }
}

#[cfg(test)]
mod prune_tests {
    use crate::fixture::test_support;

    use super::*;

    /// Boot-wiring pin for the fallible constructors: `try_new`
    /// must succeed on a healthy TLS stack (the `Err` arm is the
    /// double-failure seam pinned in `connect::guarded_client_tests`;
    /// a mutant that fell back to an unguarded client or panicked
    /// here would break the resolver discriminator below).
    #[tokio::test]
    async fn try_new_builds_guarded_client() {
        let flow = OAuthFlow::try_new(InMemoryBackend::default(), PendingAuthRegistry::new(), None)
            .expect("try_new must build on a healthy TLS stack");
        assert!(flow.allow_cidrs().is_empty());
    }

    // /ship test gap: expired pending entries must be pruned (and a
    // pruned entry can never complete a flow).
    #[tokio::test]
    async fn prune_expired_removes_stale_entries_only() {
        let reg = PendingAuthRegistry::new();
        // Seed one live + one expired entry directly (TTL is realm-fixed
        // at 10 min; white-box seeding is the only way to age an entry).
        {
            let mut map = reg.inner.lock().await;
            let mk = |mgr: AuthorizationManager, expires, server_id: &str| PendingEntry {
                server_id: server_id.to_string(),
                manager: mgr,
                state_hash: sha256_hex("state"),
                admin_id: "admin-1".into(),
                authorize_url: "http://x/authorize".into(),
                expires,
            };
            map.insert(
                "live".into(),
                mk(
                    unreachable_manager().await,
                    std::time::Instant::now() + Duration::from_secs(60),
                    "live",
                ),
            );
            map.insert(
                "stale".into(),
                mk(
                    unreachable_manager().await,
                    std::time::Instant::now() - Duration::from_secs(1),
                    "stale",
                ),
            );
        }
        reg.prune_expired().await;
        let map = reg.inner.lock().await;
        assert!(map.contains_key("live"), "live entry survives prune");
        assert!(!map.contains_key("stale"), "expired entry is pruned");
    }

    #[tokio::test]
    async fn expired_entry_cannot_be_taken_via_complete_path() {
        let reg = PendingAuthRegistry::new();
        {
            let mut map = reg.inner.lock().await;
            map.insert(
                "srv".into(),
                PendingEntry {
                    server_id: "srv".into(),
                    manager: unreachable_manager().await,
                    state_hash: sha256_hex("state"),
                    admin_id: "admin-1".into(),
                    authorize_url: "http://x/authorize".into(),
                    expires: std::time::Instant::now() - Duration::from_secs(1),
                },
            );
        }
        let taken = reg
            .take_if_state_matches_for_admin("state", "admin-1")
            .await;
        assert!(taken.is_none(), "expired entry must never complete");
        assert!(
            reg.inner.lock().await.get("srv").is_none(),
            "expired entry is removed by the take attempt"
        );
    }

    fn oauth_rec() -> McpServerRecord {
        use crate::types::{AuthConfig, AuthMode, Transport};
        McpServerRecord {
            id: "srv-oauth".into(),
            slug: "oauth".into(),
            name: "OAuth".into(),
            transport: Transport::StreamableHttp,
            url: Some("https://example.invalid/mcp".into()),
            command: None,
            args: vec![],
            env: std::collections::BTreeMap::new(),
            auth_mode: AuthMode::OAuth2Code,
            auth_config: AuthConfig {
                api_key: None,
                oauth2: None,
                headers: std::collections::BTreeMap::new(),
            },
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        }
    }

    /// CT bound on the initial load: a cancelled token must surface
    /// `Unavailable` promptly, never hang on the backend read and
    /// never masquerade as `AuthRequired`.
    #[tokio::test]
    async fn get_valid_token_ct_cancelled_maps_to_unavailable() {
        let flow = test_support::oauth_flow_from_backend(
            Arc::new(InMemoryBackend::default()),
            PendingAuthRegistry::new(),
            None,
        );
        let ct = tokio_util::sync::CancellationToken::new();
        ct.cancel();
        let err = flow
            .get_valid_token_ct(&oauth_rec(), &ct)
            .await
            .expect_err("cancelled CT must fail");
        assert!(
            matches!(err, UpstreamError::Unavailable(_)),
            "expected Unavailable, got {err:?}"
        );
    }

    /// Slow-load pin: the CT bound must fire MID-load, not only for a
    /// pre-cancelled token. A backend whose `load` never returns +
    /// cancel after 50ms → `Unavailable` within the bound. Removing
    /// the `select!` around `backend.load` hangs this test.
    #[tokio::test]
    async fn get_valid_token_ct_bounds_a_slow_backend_load() {
        struct HangingBackend;
        #[async_trait::async_trait]
        impl CredentialBackend for HangingBackend {
            async fn load(
                &self,
                _server_id: &str,
            ) -> Result<Option<StoredCredentials>, UpstreamError> {
                tokio::time::sleep(Duration::from_secs(60)).await;
                Ok(None)
            }
            async fn save(
                &self,
                _server_id: &str,
                _creds: &StoredCredentials,
            ) -> Result<(), UpstreamError> {
                Ok(())
            }
            async fn clear(&self, _server_id: &str) -> Result<(), UpstreamError> {
                Ok(())
            }
        }
        let flow = test_support::oauth_flow_from_backend(
            Arc::new(HangingBackend),
            PendingAuthRegistry::new(),
            None,
        );
        let ct = tokio_util::sync::CancellationToken::new();
        let canceller = ct.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            canceller.cancel();
        });
        let started = std::time::Instant::now();
        let err = tokio::time::timeout(
            Duration::from_secs(5),
            flow.get_valid_token_ct(&oauth_rec(), &ct),
        )
        .await
        .expect("CT must bound the hanging load")
        .expect_err("cancelled load must fail");
        assert!(
            matches!(err, UpstreamError::Unavailable(_)),
            "expected Unavailable, got {err:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "load bound must fire promptly, took {:?}",
            started.elapsed()
        );
    }

    /// CT bound on refresh (the 401-retry path in `manager.rs` calls
    /// `refresh_ct`): cancelled → `Unavailable`, so the supervisor
    /// retries with backoff instead of parking in NeedsReauth.
    #[tokio::test]
    async fn refresh_ct_cancelled_maps_to_unavailable() {
        let flow = test_support::oauth_flow_from_backend(
            Arc::new(InMemoryBackend::default()),
            PendingAuthRegistry::new(),
            None,
        );
        let ct = tokio_util::sync::CancellationToken::new();
        ct.cancel();
        let err = flow
            .refresh_ct(&oauth_rec(), &ct)
            .await
            .expect_err("cancelled CT must fail");
        assert!(
            matches!(err, UpstreamError::Unavailable(_)),
            "expected Unavailable, got {err:?}"
        );
    }

    async fn unreachable_manager() -> AuthorizationManager {
        // Real manager (never exercised: prune/take-expiry paths must
        // drop expired entries BEFORE touching it). new() only parses
        // the URL — no network.
        AuthorizationManager::new("http://127.0.0.1:9/mcp")
            .await
            .expect("static loopback url")
    }
}
