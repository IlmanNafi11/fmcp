//! OAuth2 flows for upstream servers (plan 02 task 4): authorization-code
//! with PKCE, client-credentials, and refresh — credentials persisted
//! through a pluggable store (`OAuthCredentialRepo` in `fmcp-store` in
//! production, an in-memory fake in tests).
//!
//! Wiring:
//! - Metadata discovery is implemented locally with capped streaming
//!   reads over the guarded SEC-01 client (ship#3 M1): the same
//!   well-known/PRM candidate logic rmcp used, but every response body
//!   is bounded before parsing.
//! - The authorize URL, code exchange, refresh, and client-credentials
//!   POSTs are built with the `oauth2` crate over this module's guarded
//!   SEC-01 client (`self.http`) wrapped in a body-capping transport:
//!   the pending entry holds our own PKCE verifier + CSRF secret, so no
//!   credential-bearing POST ever rides a client we did not build.
//!   (Ship#2 B2: rmcp's `exchange_code_for_token` builds its own
//!   unguarded reqwest client internally — that bypassed the
//!   connect-time resolver and is no longer called from production
//!   paths. Ship#3 removed the now-dead rmcp `CredentialStore` adapter
//!   that was its last production-adjacent surface.)
//! - Persistence: tokens save directly through [`CredentialBackend`].
//! - token vending: [`OAuthFlow::get_valid_token_ct`] returns a live access
//!   token (refreshing when expired). Refresh needs the discovered token
//!   endpoint, so it takes the server record; the supervisor (task 5)
//!   calls it when the record is known. A stale-but-unexpired token that
//!   the upstream rejects with 401 is refreshed once by the manager's
//!   connect path (see `connect_with_oauth`).
//!
//! Raw error detail never leaves this module: every failure maps onto
//! [`UpstreamError`]; token values are never placed in error strings.

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use oauth2::basic::BasicClient;
use oauth2::{
    AsyncHttpClient, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointNotSet,
    EndpointSet, HttpRequest, HttpResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl,
    RefreshToken, RequestTokenError, Scope, TokenResponse, TokenUrl,
};
use rmcp::transport::auth::{AuthorizationMetadata, OAuthTokenResponse};
use tokio::sync::Mutex;

use crate::error::UpstreamError;
use crate::types::{McpServerRecord, OAuth2Auth, StoredCredentials};
use fmcp_core::crypto::sha256_hex;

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

/// Upper bound on a token-endpoint response body (ship#3 M1): the
/// `oauth2` crate's stock reqwest transport reads token responses with
/// an unbounded `bytes()`, so a hostile/compromised IdP could force
/// unbounded allocation before any parse error. Token responses are
/// small JSON documents; 256 KiB is generous headroom.
const MAX_TOKEN_RESPONSE_BYTES: usize = 256 * 1024;

/// Upper bound on a discovery/PRM response body (ship#3 M1): metadata
/// documents are likewise small JSON; anything larger is refused as
/// "no metadata" rather than buffered whole.
const MAX_DISCOVERY_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_DISCOVERY_CANDIDATES: usize = 5;

/// Loopback redirect candidate for providers that refuse every public
/// callback host at authorize time. Canva is the concrete case: it
/// advertises RFC 7591 registration and echoes the requested
/// `redirect_uris`, then rejects any non-loopback redirect with HTTP 400
/// `Invalid redirect URI.` (probed 2026-12-20; Notion and Linear accept a
/// public callback from the same client shape). RFC 8252 §7.3 says a
/// loopback redirect's port is not part of the registration check, so the
/// port is left out: any port the browser lands on is accepted.
///
/// Completion still works when the browser is not on the FMCP host — the
/// provider appends `code`/`state` to this URL, the address bar keeps it,
/// and the authorize dialog's paste field completes the flow.
const LOOPBACK_CALLBACK: &str = "http://127.0.0.1/api/oauth/callback";

/// Upper bound on a redirect probe's response body. The probe only needs
/// the status line; the body is drained (never inspected) so the
/// connection can be reused.
const MAX_PROBE_RESPONSE_BYTES: usize = 16 * 1024;

/// RFC 8252 §7.3 loopback host forms a redirect may use.
fn is_loopback_callback(uri: &str) -> bool {
    url::Url::parse(uri)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|host| {
            let host = host.trim_start_matches('[').trim_end_matches(']');
            host == "127.0.0.1" || host == "localhost" || host == "::1"
        })
}

/// Outcome of one provider authorize probe (see
/// [`OAuthFlow::probe_authorize_redirect`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RedirectProbe {
    /// The provider accepted this `redirect_uri` (2xx/3xx: consent page or
    /// a redirect to the provider's own login).
    Accepted,
    /// The provider answered `400`: RFC 6749 §4.1.2.1 requires an invalid
    /// redirect to be reported directly instead of by redirecting, and
    /// 400 is that report (Canva: `Invalid redirect URI.`). Only this
    /// status may be read as "this URI is refused" — 401/403 is far more
    /// often bot protection or a login wall in front of a fine URI.
    Rejected,
    /// No verdict: transport failure, 5xx, 401/403, or a challenge. Never
    /// read as acceptance or as a refusal.
    Inconclusive,
}

/// Transport error for [`CappedHttpClient`]: wraps reqwest transport
/// failures, and represents an over-cap body with a static message —
/// provider body content never enters the error string.
#[derive(Debug)]
enum CappedHttpError {
    Transport(reqwest::Error),
    BodyTooLarge,
}

impl std::fmt::Display for CappedHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CappedHttpError::Transport(_) => write!(f, "token request failed"),
            CappedHttpError::BodyTooLarge => write!(f, "token response exceeds size cap"),
        }
    }
}

impl std::error::Error for CappedHttpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CappedHttpError::Transport(e) => Some(e),
            CappedHttpError::BodyTooLarge => None,
        }
    }
}

/// [`oauth2::AsyncHttpClient`] wrapper around the guarded SEC-01
/// reqwest client that streams the response body with a hard byte cap
/// (ship#3 M1) instead of the oauth2 crate's unbounded `bytes()` read.
/// The request rides the guarded client untouched (resolver + redirect
/// policy); only body buffering is bounded. An over-cap body surfaces
/// as a transport error, which `map_token_error` already collapses to
/// the static Protocol string.
struct CappedHttpClient {
    inner: reqwest::Client,
    cap: usize,
}

impl<'c> AsyncHttpClient<'c> for CappedHttpClient {
    type Error = CappedHttpError;
    type Future = std::pin::Pin<
        Box<dyn Future<Output = Result<HttpResponse, Self::Error>> + Send + Sync + 'c>,
    >;

    fn call(&'c self, request: HttpRequest) -> Self::Future {
        let inner = self.inner.clone();
        let cap = self.cap;
        Box::pin(async move {
            let reqwest_request: reqwest::Request =
                request.try_into().map_err(CappedHttpError::Transport)?;
            let resp = inner
                .execute(reqwest_request)
                .await
                .map_err(CappedHttpError::Transport)?;
            let status = resp.status();
            let version = resp.version();
            let mut builder = http::Response::builder().status(status).version(version);
            for (name, value) in resp.headers().iter() {
                builder = builder.header(name, value);
            }
            let body = read_body_capped(resp, cap)
                .await
                .ok_or(CappedHttpError::BodyTooLarge)?;
            builder
                .body(body)
                .map_err(|_| CappedHttpError::BodyTooLarge)
        })
    }
}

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
    async fn save_oauth2(
        &self,
        server_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, UpstreamError>;
    /// Overwrite the stored client even when the record already holds a
    /// manual one, but only while the stored `client_id` still equals
    /// `expected`. `Err` means a concurrent edit changed the client
    /// first; the caller keeps what it had. Used solely to replace a
    /// registered client the provider refuses to authorize with (see
    /// `authorize_target`), never on the normal DCR path — that one must
    /// keep preserving manual clients.
    async fn replace_oauth2(
        &self,
        server_id: &str,
        expected_client_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, UpstreamError>;

    /// Per-account client registration (ADR-013/Q6). Defaults delegate to
    /// the server-scoped methods for backends that only store one client
    /// per server.
    async fn load_oauth2_for_account(
        &self,
        server_id: &str,
        account_id: &str,
    ) -> Result<Option<OAuth2Auth>, UpstreamError> {
        let _ = account_id;
        self.load_oauth2(server_id).await
    }

    async fn save_oauth2_for_account(
        &self,
        server_id: &str,
        account_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, UpstreamError> {
        let _ = account_id;
        self.save_oauth2(server_id, oauth).await
    }

    async fn replace_oauth2_for_account(
        &self,
        server_id: &str,
        account_id: &str,
        expected_client_id: &str,
        oauth: &OAuth2Auth,
    ) -> Result<OAuth2Auth, UpstreamError> {
        let _ = account_id;
        self.replace_oauth2(server_id, expected_client_id, oauth)
            .await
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

const PENDING_TTL: Duration = Duration::from_secs(10 * 60);

/// Which credential row a vend/refresh/authorize flow operates on: the
/// server-level token or one account's own token. Carrying the scope as
/// a type instead of a bare key string compared against `rec.id` makes a
/// server/account mixup unrepresentable — `backend_key` still yields the
/// storage row key, but the client-config scope decision is exhaustive.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CredentialKey {
    Server,
    Account(String),
}

impl CredentialKey {
    /// Storage row key for this credential in the credential backend.
    fn backend_key<'a>(&'a self, server_id: &'a str) -> &'a str {
        match self {
            CredentialKey::Server => server_id,
            CredentialKey::Account(id) => id,
        }
    }

    /// Client-config lookup scope: `Some` only when the credential (and
    /// its client registration) belongs to one account.
    fn account_scope(&self) -> Option<&str> {
        match self {
            CredentialKey::Server => None,
            CredentialKey::Account(id) => Some(id),
        }
    }
}

/// Arguments for `PendingAuthRegistry::insert` (keeps the call site
/// under clippy's too-many-arguments bound without a suppression).
struct NewPending {
    server_id: String,
    account_id: String,
    pkce_verifier: PkceCodeVerifier,
    oauth: OAuth2Auth,
    token_endpoint: String,
    redirect_uri: String,
    csrf: String,
    admin_id: String,
}

struct PendingEntry {
    /// Server this flow belongs to; returned on completion so the
    /// global callback can identify the flow from `state` alone.
    server_id: String,
    /// Account whose credentials the completion writes; one pending flow
    /// per account (ADR-013/Q6).
    account_id: String,
    /// PKCE verifier minted at begin time; consumed by the guarded
    /// code exchange at completion (never leaves this module).
    pkce_verifier: PkceCodeVerifier,
    /// Resolved client (id + optional secret) captured at begin time.
    oauth: OAuth2Auth,
    /// Validated token endpoint captured at begin time.
    token_endpoint: String,
    /// Global callback URL captured at begin time (exchange redirect_uri).
    redirect_uri: String,
    /// sha256 hex of the CSRF `state` value; the raw state is never stored.
    state_hash: String,
    /// Admin that began the flow; completion is bound to this initiator.
    admin_id: String,
    expires: std::time::Instant,
}

/// In-memory registry of in-flight code flows, keyed by account id.
/// One pending flow per account; beginning a new one for the same account
/// replaces the old, while a second account of the same server keeps its
/// own pending flow.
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

    async fn insert(&self, new: NewPending) {
        let NewPending {
            server_id,
            account_id,
            pkce_verifier,
            oauth,
            token_endpoint,
            redirect_uri,
            csrf,
            admin_id,
        } = new;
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
            account_id.clone(),
            PendingEntry {
                server_id,
                account_id,
                pkce_verifier,
                oauth,
                token_endpoint,
                redirect_uri,
                state_hash,
                admin_id,
                expires: std::time::Instant::now() + PENDING_TTL,
            },
        );
    }

    /// Check whether a live pending flow belongs to this initiator and
    /// matches the supplied state without consuming it.
    async fn has_state_for_admin(&self, incoming_state: &str, expected_admin: &str) -> bool {
        if incoming_state.is_empty() || expected_admin.is_empty() {
            return false;
        }
        let incoming_hash = sha256_hex(incoming_state);
        let mut map = self.inner.lock().await;
        let now = std::time::Instant::now();
        map.retain(|_, entry| entry.expires > now);
        map.values().any(|entry| {
            ct_eq(&incoming_hash, &entry.state_hash) && entry.admin_id == expected_admin
        })
    }

    /// Put back a pending entry after a transient exchange failure so
    /// the initiator can retry once the provider recovers. A newer flow
    /// for the same server (or an already-expired entry) wins: restore
    /// never overwrites or resurrects a dead flow.
    async fn restore(&self, entry: PendingEntry) {
        if entry.expires <= std::time::Instant::now() {
            return;
        }
        let mut map = self.inner.lock().await;
        map.entry(entry.account_id.clone()).or_insert(entry);
    }

    /// Atomically take the pending entry only when the entry's
    /// initiator is `expected_admin`, the entry is unexpired, and the
    /// incoming state's hash matches. Combining the authorization
    /// check and consumption keeps the operation atomic if a second
    /// flow replaces the first.
    async fn take_if_state_matches_for_admin(
        &self,
        incoming_state: &str,
        expected_admin: &str,
    ) -> Option<PendingEntry> {
        if incoming_state.is_empty() || expected_admin.is_empty() {
            return None;
        }
        let incoming_hash = sha256_hex(incoming_state);
        let mut map = self.inner.lock().await;
        let now = std::time::Instant::now();
        // Expired entries are pruned in the same pass; a wrong admin or
        // a wrong state never removes a live entry.
        map.retain(|_, e| e.expires > now);
        let account_id = map
            .iter()
            .find(|(_, e)| ct_eq(&incoming_hash, &e.state_hash) && e.admin_id == expected_admin)
            .map(|(id, _)| id.clone())?;
        map.remove(&account_id)
    }

    #[cfg(feature = "test-fixtures")]
    async fn has_pending(&self, server_id: &str) -> bool {
        let mut map = self.inner.lock().await;
        let now = std::time::Instant::now();
        map.retain(|_, entry| entry.expires > now);
        map.values().any(|entry| entry.server_id == server_id)
    }
    #[cfg(feature = "test-fixtures")]
    async fn pending_admin_id(&self, server_id: &str) -> Option<String> {
        let mut map = self.inner.lock().await;
        let now = std::time::Instant::now();
        map.retain(|_, entry| entry.expires > now);
        map.values()
            .find(|entry| entry.server_id == server_id)
            .map(|entry| entry.admin_id.clone())
    }

    async fn prune_expired(&self) {
        let mut map = self.inner.lock().await;
        let now = std::time::Instant::now();
        map.retain(|_, e| e.expires > now);
    }

    /// Drop any pending flow for `server_id` (disconnect path): a
    /// pasted/callback completion after this finds no entry. A flow
    /// already taken out of the registry is covered by the credential
    /// generation fence, not by this removal.
    async fn remove(&self, server_id: &str) {
        self.inner
            .lock()
            .await
            .retain(|_, entry| entry.server_id != server_id);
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
    /// Per-server locks serializing DCR registration + persistence
    /// across concurrent begins: without it, two overlapping begins
    /// for one server each POST a registration (orphaned clients at
    /// the provider) and the loser's authorize URL would reference a
    /// client that was never persisted. Keyed by server id (ship#3):
    /// one slow IdP must not serialize registration for every other
    /// server. The waiter re-checks the backend before registering.
    /// Idle per-server locks are reclaimed after registration.
    dcr_locks: Arc<Mutex<HashMap<String, Weak<Mutex<()>>>>>,
    http: reqwest::Client,
    /// Body-capping transport over `http` for every token POST
    /// (ship#3 M1).
    token_http: CappedHttpClient,
    /// Per-server credential fence (disconnect path): a save captures
    /// the generation before its network work and, inside this lock,
    /// re-checks it right before `backend.save`; `clear_credentials`
    /// takes the same lock, bumps the generation and deletes the row.
    /// A save either finishes first (and is deleted) or sees the bump
    /// (and is dropped) — never resurrects a cleared row. Keyed by
    /// server id so one slow clear never blocks another server. The
    /// map holds only weak handles; entries are reclaimed once no
    /// save/clear is in flight (same pattern as `dcr_locks`).
    credential_fences: Arc<Mutex<HashMap<String, Weak<Mutex<u64>>>>>,
}

/// A fence handle plus the generation read from it, held across a save
/// path's network work so the generation cannot be reclaimed mid-flight.
struct FenceSnapshot {
    fence: Arc<Mutex<u64>>,
    generation: u64,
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
        // One guarded client shared by discovery/DCR and (wrapped in
        // the capping transport) every token POST — same resolver,
        // same connection pool.
        let http = crate::connect::guarded_client_with_timeout(
            &allow_cidrs,
            Some(Duration::from_secs(30)),
        )?;
        let token_http = CappedHttpClient {
            inner: http.clone(),
            cap: MAX_TOKEN_RESPONSE_BYTES,
        };
        Ok(Self {
            backend,
            client_configs,
            pending,
            public_base_url,
            allow_cidrs: allow_cidrs.clone(),
            dcr_locks: Arc::new(Mutex::new(HashMap::new())),
            credential_fences: Arc::new(Mutex::new(HashMap::new())),
            http,
            token_http,
        })
    }

    /// Test-fixture constructor: like [`Self::try_with_allowlist`] but
    /// the caller supplies the HTTP client, so integration tests can
    /// drive a counting/mapping DNS resolver through the real
    /// [`crate::connect::GuardedResolver`] filter and prove credential
    /// POSTs ride the guarded transport (ship#3 B2). Gated behind
    /// `test-fixtures` — production wiring must never supply its own
    /// client here.
    #[cfg(feature = "test-fixtures")]
    pub fn try_with_http_client(
        backend: Arc<dyn CredentialBackend>,
        client_configs: Option<Arc<dyn ClientConfigBackend>>,
        pending: PendingAuthRegistry,
        public_base_url: Option<String>,
        allow_cidrs: Vec<(std::net::IpAddr, u8)>,
        http: reqwest::Client,
    ) -> Result<Self, String> {
        let token_http = CappedHttpClient {
            inner: http.clone(),
            cap: MAX_TOKEN_RESPONSE_BYTES,
        };
        Ok(Self {
            backend,
            client_configs,
            pending,
            public_base_url,
            allow_cidrs,
            dcr_locks: Arc::new(Mutex::new(HashMap::new())),
            credential_fences: Arc::new(Mutex::new(HashMap::new())),
            http,
            token_http,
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

    #[cfg(feature = "test-fixtures")]
    pub async fn dcr_lock_registry_len(&self) -> usize {
        self.dcr_locks.lock().await.len()
    }

    /// Pick (or create) the per-server fence handle. Idle weak entries
    /// are reclaimed here so the map does not grow with server count.
    async fn fence_for(&self, server_id: &str) -> Arc<Mutex<u64>> {
        let mut fences = self.credential_fences.lock().await;
        fences.retain(|_, fence| fence.strong_count() > 0);
        match fences.get(server_id).and_then(Weak::upgrade) {
            Some(fence) => fence,
            None => {
                let fence = Arc::new(Mutex::new(0));
                fences.insert(server_id.to_string(), Arc::downgrade(&fence));
                fence
            }
        }
    }

    /// Snapshot of a server's fence taken before its network work and
    /// held until the save finishes: the held handle keeps the map entry
    /// (and with it the generation) alive, so a clear in between can
    /// never reclaim it and hand a later save a fresh generation 0.
    async fn credential_generation(&self, server_id: &str) -> FenceSnapshot {
        let fence = self.fence_for(server_id).await;
        let generation = *fence.lock().await;
        FenceSnapshot { fence, generation }
    }

    /// Persist `creds` only when the fence generation still matches the
    /// one captured before the network work. Check + save are inside the
    /// fence lock, so a concurrent `clear_credentials` either finishes
    /// first (this save is dropped) or runs after (and deletes the row).
    async fn save_fenced(
        &self,
        credential_key: &str,
        snapshot: &FenceSnapshot,
        creds: &StoredCredentials,
    ) -> Result<(), UpstreamError> {
        let generation = snapshot.fence.lock().await;
        if *generation != snapshot.generation {
            return Err(UpstreamError::AuthRequired(
                "oauth credentials were cleared; re-authorize".into(),
            ));
        }
        self.backend.save(credential_key, creds).await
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
    async fn load_stored_client_scoped(
        &self,
        rec: &McpServerRecord,
        account_scope: Option<&str>,
    ) -> Result<Option<OAuth2Auth>, UpstreamError> {
        if let Some(o) = rec
            .auth_config
            .oauth2
            .clone()
            .filter(|o| !o.client_id.trim().is_empty())
        {
            return Ok(Some(o));
        }
        let Some(backend) = &self.client_configs else {
            return Ok(None);
        };
        let loaded = match account_scope {
            Some(account_id) => backend.load_oauth2_for_account(&rec.id, account_id).await,
            None => backend.load_oauth2(&rec.id).await,
        }
        .map_err(|_| UpstreamError::Config(CLIENT_CONFIG_UNAVAILABLE.into()))?;
        Ok(loaded.filter(|o| !o.client_id.trim().is_empty()))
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
        metadata: &AuthorizationMetadata,
    ) -> Result<OAuth2Auth, UpstreamError> {
        self.resolve_client_config_scoped(rec, None, redirect_uri, metadata)
            .await
    }

    async fn resolve_client_config_scoped(
        &self,
        rec: &McpServerRecord,
        account_scope: Option<&str>,
        redirect_uri: &str,
        metadata: &AuthorizationMetadata,
    ) -> Result<OAuth2Auth, UpstreamError> {
        if let Some(stored) = self.load_stored_client_scoped(rec, account_scope).await? {
            return Ok(stored);
        }
        let backend = self.client_configs.as_ref().ok_or_else(|| {
            UpstreamError::Config(
                "oauth provider does not support automatic client registration; enter a Client ID in server settings"
                    .into(),
            )
        })?;
        let lock_key =
            account_scope.map_or_else(|| rec.id.clone(), |id| format!("{}:{id}", rec.id));
        let dcr_lock = self.registration_lock(&lock_key).await;
        let _guard = dcr_lock.lock().await;
        // A concurrent begin may have registered + persisted while we
        // waited for the lock; reuse its client instead of registering
        // a second (orphaned) one.
        if let Some(stored) = self.load_stored_client_scoped(rec, account_scope).await? {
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
        issued = match account_scope {
            Some(account_id) => {
                backend
                    .save_oauth2_for_account(&rec.id, account_id, &issued)
                    .await
            }
            None => backend.save_oauth2(&rec.id, &issued).await,
        }
        .map_err(|_| UpstreamError::Config(CLIENT_CONFIG_UNAVAILABLE.into()))?;
        drop(_guard);
        self.release_registration_lock(&lock_key).await;
        Ok(issued)
    }

    /// Per-server registration lock, so concurrent begins (and the
    /// repair path) register exactly once. Weakly held: the map is
    /// pruned of finished locks on every acquire and the last release.
    async fn registration_lock(&self, server_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.dcr_locks.lock().await;
        locks.retain(|_, lock| lock.strong_count() > 0);
        match locks.get(server_id).and_then(Weak::upgrade) {
            Some(lock) => lock,
            None => {
                let lock = Arc::new(Mutex::new(()));
                locks.insert(server_id.to_string(), Arc::downgrade(&lock));
                lock
            }
        }
    }

    /// Drop a registration lock nobody else is waiting on, so the map
    /// does not retain an entry per server that ever registered.
    async fn release_registration_lock(&self, server_id: &str) {
        let mut locks = self.dcr_locks.lock().await;
        if locks
            .get(server_id)
            .is_some_and(|lock| lock.strong_count() == 1)
        {
            locks.remove(server_id);
        }
    }

    /// Stored client for non-authorize paths (token refresh,
    /// client-credentials): never registers. A blank/absent client is
    /// an actionable Config error, not a silent DCR.
    async fn require_stored_client(
        &self,
        rec: &McpServerRecord,
    ) -> Result<OAuth2Auth, UpstreamError> {
        self.require_stored_client_scoped(rec, None).await
    }

    async fn require_stored_client_scoped(
        &self,
        rec: &McpServerRecord,
        account_scope: Option<&str>,
    ) -> Result<OAuth2Auth, UpstreamError> {
        self.load_stored_client_scoped(rec, account_scope)
            .await?
            .ok_or_else(|| {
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
    ///
    /// The registration asks for BOTH the deployment callback and
    /// [`LOOPBACK_CALLBACK`]: the redirect a provider permits is not
    /// visible in its metadata, and some (Canva) accept a public URI at
    /// registration then refuse it at authorize. Registering the
    /// loopback form up front is what lets
    /// [`Self::resolve_redirect_uri`] fall back to it without a second
    /// registration. A provider that refuses the loopback URI (4xx)
    /// gets one retry carrying the deployment callback alone, so
    /// registration never regresses for providers that worked before.
    async fn dcr_register(
        &self,
        metadata: &AuthorizationMetadata,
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
        let issuer_origin = metadata
            .issuer
            .as_deref()
            .and_then(fmcp_core::net::url_origin)
            .ok_or_else(refused)?;
        if fmcp_core::net::url_origin(registration_url).as_deref() != Some(issuer_origin.as_str()) {
            return Err(refused());
        }
        let method = select_token_auth_method(metadata).ok_or_else(unsupported)?;
        // Ask for the deployment callback first (index 0 is the value
        // providers echo back), then the loopback form when it differs.
        let mut attempts = vec![vec![redirect_uri.to_string()]];
        if !is_loopback_callback(redirect_uri) {
            attempts[0].push(LOOPBACK_CALLBACK.to_string());
            attempts.push(vec![redirect_uri.to_string()]);
        }
        let mut body_bytes = None;
        for (attempt, redirect_uris) in attempts.iter().enumerate() {
            let payload = serde_json::json!({
                "client_name": "FMCP",
                "redirect_uris": redirect_uris,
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
            if status.is_success() {
                // Streaming bounded read (ship#2 B1): accumulate chunks
                // and refuse the moment the running total crosses the
                // cap, so a hostile/compromised upstream cannot force
                // unbounded memory spend (including gzip expansion)
                // before the refusal.
                body_bytes = Some(
                    read_body_capped(resp, MAX_DCR_RESPONSE_BYTES)
                        .await
                        .ok_or_else(refused)?,
                );
                break;
            }
            tracing::debug!(status = %status, attempt, "oauth: DCR refused");
            // Only a 4xx refusal can mean "this provider dislikes the
            // loopback URI"; a 5xx or transport error would just repeat.
            if !status.is_client_error() || attempt + 1 == attempts.len() {
                return Err(refused());
            }
        }
        let bytes = body_bytes.ok_or_else(refused)?;
        let body: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| refused())?;
        let client_id = body
            .get("client_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty() && s.len() <= MAX_DCR_CLIENT_FIELD_LEN)
            .ok_or_else(refused)?;
        // Symmetric with client_id (ship#2 F4): an over-long secret
        // refuses the registration; an empty/absent one means a public
        // client and persists as `None`, never `Some("")`.
        let client_secret = match body.get("client_secret").and_then(|v| v.as_str()) {
            None => None,
            Some("") => None,
            Some(s) if s.len() <= MAX_DCR_CLIENT_FIELD_LEN => Some(s.to_string()),
            Some(_) => return Err(refused()),
        };
        Ok(OAuth2Auth {
            client_id: client_id.to_string(),
            client_secret,
            scopes,
            authorize_url: None,
            token_url: None,
        })
    }

    /// Provider metadata discovery, implemented locally over the
    /// guarded client with capped streaming body reads (ship#3 M1:
    /// rmcp's discovery fetched candidates with unbounded `text()`).
    /// Candidate logic mirrors rmcp 0.9.1 exactly — RFC 8414 well-known
    /// paths for `oauth-authorization-server`, then RFC 9728 protected
    /// resource metadata (probe + `WWW-Authenticate` extraction) — so
    /// discovery outcomes do not change; only body buffering is now
    /// bounded. This is the single discovery per flow (ship#2 O1): the
    /// returned metadata is validated once by
    /// [`Self::validate_metadata`] and threaded into DCR, authorize-URL
    /// minting, exchange, and refresh — no second discovery (and no
    /// TOCTOU window) between validation and the token POSTs.
    async fn discover_metadata(
        &self,
        rec: &McpServerRecord,
    ) -> Result<AuthorizationMetadata, UpstreamError> {
        let server_url = Self::server_url(rec)?;
        let base_url = url::Url::parse(&server_url)
            .map_err(|_| UpstreamError::Protocol("oauth: invalid server url".into()))?;
        if let Some(metadata) = self.try_discover_oauth_server(&base_url).await {
            return Ok(metadata);
        }
        if let Some(metadata) = self.discover_via_resource_metadata(&base_url).await {
            return Ok(metadata);
        }
        Err(UpstreamError::Config(
            "upstream does not advertise oauth authorization support".into(),
        ))
    }

    /// RFC 8414 well-known candidates for `{base_url}`'s path, in
    /// rmcp's order (canonical-with-path, path-prefixed, canonical).
    async fn try_discover_oauth_server(
        &self,
        base_url: &url::Url,
    ) -> Option<AuthorizationMetadata> {
        for candidate_path in well_known_paths(base_url.path(), "oauth-authorization-server") {
            let mut discovery_url = base_url.clone();
            discovery_url.set_query(None);
            discovery_url.set_fragment(None);
            discovery_url.set_path(&candidate_path);
            if let Some(metadata) = self.fetch_metadata_doc(&discovery_url).await {
                return Some(metadata);
            }
        }
        None
    }

    /// Fetch and parse one authorization-server metadata document.
    /// Any failure (transport, non-200, over-cap, malformed) is `None`
    /// — the caller tries the next candidate, mirroring rmcp.
    async fn fetch_metadata_doc(&self, url: &url::Url) -> Option<AuthorizationMetadata> {
        let resp = self
            .http
            .get(url.clone())
            .header("MCP-Protocol-Version", "2024-11-05")
            .send()
            .await
            .ok()?;
        if resp.status() != reqwest::StatusCode::OK {
            return None;
        }
        let bytes = read_body_capped(resp, MAX_DISCOVERY_RESPONSE_BYTES).await?;
        serde_json::from_slice::<AuthorizationMetadata>(&bytes).ok()
    }

    /// RFC 9728 fallback: locate protected-resource metadata (probe of
    /// the base URL, then well-known candidates), read its
    /// `authorization_server(s)`, and discover metadata from each.
    async fn discover_via_resource_metadata(
        &self,
        base_url: &url::Url,
    ) -> Option<AuthorizationMetadata> {
        let resource_url = self.discover_resource_metadata_url(base_url).await?;
        let resource = self.fetch_resource_metadata(&resource_url).await?;
        let mut candidates: Vec<String> = Vec::new();
        if let Some(single) = resource.authorization_server {
            candidates.push(single);
        }
        if let Some(list) = resource.authorization_servers {
            candidates.extend(list.into_iter().take(MAX_DISCOVERY_CANDIDATES));
        }
        candidates.truncate(MAX_DISCOVERY_CANDIDATES);
        for candidate in candidates {
            let candidate = candidate.trim();
            if candidate.is_empty() {
                continue;
            }
            let candidate_url = match url::Url::parse(candidate) {
                Ok(u) => u,
                Err(_) => match resource_url.join(candidate) {
                    Ok(u) => u,
                    Err(_) => continue,
                },
            };
            if fmcp_core::net::validate_endpoint_url(candidate_url.as_str(), &self.allow_cidrs)
                .is_err()
            {
                continue;
            }
            if candidate_url.path().contains("/.well-known/") {
                if let Some(m) = self.fetch_metadata_doc(&candidate_url).await {
                    return Some(m);
                }
                continue;
            }
            if let Some(m) = self.try_discover_oauth_server(&candidate_url).await {
                return Some(m);
            }
        }
        None
    }

    /// Locate the protected-resource metadata URL: the base URL itself
    /// when it answers 200, else the `resource_metadata=` parameter of
    /// a 401 `WWW-Authenticate`, else the RFC 9728 well-known
    /// candidates on the base path (same probe order as rmcp).
    async fn discover_resource_metadata_url(&self, base_url: &url::Url) -> Option<url::Url> {
        if let Some(u) = self.probe_resource_metadata_url(base_url).await {
            return Some(u);
        }
        for candidate_path in well_known_paths(base_url.path(), "oauth-protected-resource") {
            let mut discovery_url = base_url.clone();
            discovery_url.set_query(None);
            discovery_url.set_fragment(None);
            discovery_url.set_path(&candidate_path);
            if let Some(u) = self.probe_resource_metadata_url(&discovery_url).await {
                return Some(u);
            }
        }
        None
    }

    /// One PRM probe: `200` → the probed URL is itself the metadata
    /// URL; `401` → extract `resource_metadata=` from
    /// `WWW-Authenticate`; anything else → `None`.
    async fn probe_resource_metadata_url(&self, url: &url::Url) -> Option<url::Url> {
        let resp = self
            .http
            .get(url.clone())
            .header("MCP-Protocol-Version", "2024-11-05")
            .send()
            .await
            .ok()?;
        if resp.status() == reqwest::StatusCode::OK {
            return Some(url.clone());
        }
        if resp.status() != reqwest::StatusCode::UNAUTHORIZED {
            return None;
        }
        for value in resp.headers().get_all(reqwest::header::WWW_AUTHENTICATE) {
            let Ok(value_str) = value.to_str() else {
                continue;
            };
            if let Some(u) = extract_resource_metadata_url(value_str, url)
                && fmcp_core::net::validate_endpoint_url(u.as_str(), &self.allow_cidrs).is_ok()
            {
                return Some(u);
            }
        }
        None
    }

    /// Fetch + parse one protected-resource metadata document
    /// (capped). Malformed → `None` (next candidate).
    async fn fetch_resource_metadata(&self, url: &url::Url) -> Option<ResourceServerMetadata> {
        let resp = self
            .http
            .get(url.clone())
            .header("MCP-Protocol-Version", "2024-11-05")
            .send()
            .await
            .ok()?;
        if resp.status() != reqwest::StatusCode::OK {
            return None;
        }
        let bytes = read_body_capped(resp, MAX_DISCOVERY_RESPONSE_BYTES).await?;
        serde_json::from_slice::<ResourceServerMetadata>(&bytes).ok()
    }

    /// SEC-01 policy + operator-pin validation of discovered endpoints.
    /// Registration-endpoint validation ALSO happens in `dcr_register`
    /// itself, before any payload is sent.
    fn validate_metadata(
        &self,
        rec: &McpServerRecord,
        metadata: &AuthorizationMetadata,
    ) -> Result<(), UpstreamError> {
        let record_oauth = rec.auth_config.oauth2.clone().unwrap_or_default();
        let issuer_origin = metadata
            .issuer
            .as_deref()
            .and_then(fmcp_core::net::url_origin)
            .ok_or_else(|| {
                UpstreamError::Config("oauth: invalid authorization server issuer".into())
            })?;
        validate_discovered_endpoint(
            &metadata.token_endpoint,
            record_oauth.token_url.as_deref(),
            &self.allow_cidrs,
            "token",
        )?;
        if record_oauth
            .token_url
            .as_deref()
            .is_none_or(|url| url.trim().is_empty())
        {
            validate_endpoint_issuer_origin(&metadata.token_endpoint, &issuer_origin, "token")?;
        }
        validate_discovered_endpoint(
            &metadata.authorization_endpoint,
            record_oauth.authorize_url.as_deref(),
            &self.allow_cidrs,
            "authorize",
        )?;
        if record_oauth
            .authorize_url
            .as_deref()
            .is_none_or(|url| url.trim().is_empty())
        {
            validate_endpoint_issuer_origin(
                &metadata.authorization_endpoint,
                &issuer_origin,
                "authorize",
            )?;
        }
        Ok(())
    }

    #[cfg(feature = "test-fixtures")]
    pub async fn has_pending(&self, server_id: &str) -> bool {
        self.pending.has_pending(server_id).await
    }
    /// Check whether a callback state matches a live flow owned by this admin.
    /// This does not consume the flow; completion remains the atomic authority.
    pub async fn has_state_for_admin(&self, state: &str, admin_id: &str) -> bool {
        self.pending.has_state_for_admin(state, admin_id).await
    }

    /// Returns the admin identity bound to a pending authorization flow.
    #[cfg(feature = "test-fixtures")]
    pub async fn pending_admin_id(&self, server_id: &str) -> Option<String> {
        self.pending.pending_admin_id(server_id).await
    }

    /// Begin authorization-code + PKCE. Returns the provider authorize URL
    /// (with `code_challenge_method=S256`) and the CSRF state to echo back.
    pub async fn begin_code_flow(
        &self,
        rec: &McpServerRecord,
        admin_id: &str,
        server_id: &str,
    ) -> Result<PendingAuth, UpstreamError> {
        self.begin_code_flow_scoped(rec, admin_id, server_id, CredentialKey::Server)
            .await
    }

    /// Begin an authorization-code flow for one account of `server_id`
    /// (ADR-013/Q6): the pending entry records both ids so completion
    /// writes only that account's credentials.
    pub async fn begin_code_flow_for_account(
        &self,
        rec: &McpServerRecord,
        admin_id: &str,
        server_id: &str,
        account_id: &str,
    ) -> Result<PendingAuth, UpstreamError> {
        self.begin_code_flow_scoped(
            rec,
            admin_id,
            server_id,
            CredentialKey::Account(account_id.to_owned()),
        )
        .await
    }

    async fn begin_code_flow_scoped(
        &self,
        rec: &McpServerRecord,
        admin_id: &str,
        server_id: &str,
        key: CredentialKey,
    ) -> Result<PendingAuth, UpstreamError> {
        let account_scope = key.account_scope();
        let callback = self.callback_url()?;
        let metadata = self.discover_metadata(rec).await?;
        self.validate_metadata(rec, &metadata)?;
        let resolved = self
            .resolve_client_config_scoped(rec, account_scope, &callback, &metadata)
            .await?;
        // The provider, not the config, decides which redirect this
        // client may authorize with; the exchange reuses this exact value.
        let (resolved, redirect_uri) = self
            .authorize_target(rec, account_scope, &metadata, resolved, &callback)
            .await?;
        let client = build_code_client(
            &metadata.authorization_endpoint,
            &metadata.token_endpoint,
            &redirect_uri,
            &resolved,
        )?;
        let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();
        let mut auth_req = client
            .authorize_url(CsrfToken::new_random)
            .set_pkce_challenge(pkce_challenge)
            // Ask the IdP to show its account picker: a re-authorize after
            // a disconnect should be able to land on a different account.
            // A provider that ignores the hint still has the paste-URL path.
            .add_extra_param("prompt", "select_account");
        for scope in &resolved.scopes {
            auth_req = auth_req.add_scope(Scope::new(scope.clone()));
        }
        let (url, csrf_token) = auth_req.url();
        let csrf = csrf_token.secret().to_string();
        let url = url.to_string();
        if csrf.is_empty() {
            return Err(UpstreamError::AuthRequired(
                "oauth provider minted no state parameter".into(),
            ));
        }
        self.pending
            .insert(NewPending {
                server_id: server_id.to_string(),
                account_id: key.backend_key(server_id).to_string(),
                pkce_verifier,
                oauth: resolved,
                token_endpoint: metadata.token_endpoint.clone(),
                redirect_uri,
                csrf,
                admin_id: admin_id.to_string(),
            })
            .await;
        Ok(PendingAuth {
            authorize_url: url,
            admin_id: admin_id.to_string(),
        })
    }

    /// Choose the client and `redirect_uri` this flow will authorize with.
    ///
    /// Providers do not advertise redirect-URI policy, and one (Canva)
    /// accepts any URI at RFC 7591 registration yet refuses every
    /// non-loopback one at authorize with HTTP 400 `Invalid redirect
    /// URI.` — the browser, not FMCP, sees that refusal, so the server
    /// has to know before it hands the admin a sign-in link. The only
    /// faithful question is the provider's own authorize endpoint, asked
    /// with the exact parameter set and a throwaway `state`/PKCE pair:
    /// 2xx/3xx accepts the URI, 400 refuses it, anything else decides
    /// nothing.
    ///
    /// The deployment callback is tried first and wins on acceptance, so
    /// the flow is unchanged for every provider that accepts it. The
    /// loopback candidate (registered alongside it at DCR time) is used
    /// only when it alone is accepted. When the provider refuses both,
    /// the deployment callback is returned unchanged, so the admin sees
    /// the provider's own refusal instead of a redirect the provider
    /// never approved.
    async fn authorize_target(
        &self,
        rec: &McpServerRecord,
        account_scope: Option<&str>,
        metadata: &AuthorizationMetadata,
        resolved: OAuth2Auth,
        callback: &str,
    ) -> Result<(OAuth2Auth, String), UpstreamError> {
        if is_loopback_callback(callback) {
            return Ok((resolved, callback.to_string()));
        }
        let endpoint = &metadata.authorization_endpoint;
        let public = self
            .probe_authorize_redirect(endpoint, &resolved, callback)
            .await;
        if public == RedirectProbe::Accepted {
            return Ok((resolved, callback.to_string()));
        }
        if self
            .probe_authorize_redirect(endpoint, &resolved, LOOPBACK_CALLBACK)
            .await
            == RedirectProbe::Accepted
        {
            tracing::info!(
                provider = %endpoint,
                "oauth: provider refuses the deployment callback; using the loopback redirect (the admin pastes the returned URL)"
            );
            return Ok((resolved, LOOPBACK_CALLBACK.to_string()));
        }
        // Refused on both. A client registered before the loopback
        // candidate existed (every pre-existing deployment) is in exactly
        // this state: Canva answers 400 for the deployment callback and
        // 500 for the unregistered loopback one. Repair means registering
        // again, which is only safe for a public client: a confidential
        // client came from a provider portal and a fresh DCR would drop
        // the secret the admin entered.
        if public != RedirectProbe::Rejected || resolved.client_secret.is_some() {
            return Ok((resolved, callback.to_string()));
        }
        let Some(replacement) = self
            .register_replacement(rec, account_scope, metadata, callback, &resolved.client_id)
            .await?
        else {
            return Ok((resolved, callback.to_string()));
        };
        // Confirm the fresh registration is actually usable before
        // adopting it.
        if self
            .probe_authorize_redirect(endpoint, &replacement, LOOPBACK_CALLBACK)
            .await
            == RedirectProbe::Accepted
        {
            return Ok((replacement, LOOPBACK_CALLBACK.to_string()));
        }
        Ok((resolved, callback.to_string()))
    }

    /// Register a fresh client to replace one the provider refuses to
    /// authorize (see [`Self::authorize_target`]), then persist it over
    /// the stored one. `None` means "keep the current client": the
    /// provider offers no registration, the registration failed, or a
    /// concurrent edit already replaced the client `expected_client_id`
    /// names (the caller then behaves exactly as before this repair).
    async fn register_replacement(
        &self,
        rec: &McpServerRecord,
        account_scope: Option<&str>,
        metadata: &AuthorizationMetadata,
        callback: &str,
        expected_client_id: &str,
    ) -> Result<Option<OAuth2Auth>, UpstreamError> {
        let Some(backend) = self.client_configs.as_ref() else {
            return Ok(None);
        };
        let lock_key =
            account_scope.map_or_else(|| rec.id.clone(), |id| format!("{}:{id}", rec.id));
        let lock = self.registration_lock(&lock_key).await;
        let _guard = lock.lock().await;
        let scopes = rec
            .auth_config
            .oauth2
            .as_ref()
            .map(|o| o.scopes.clone())
            .unwrap_or_default();
        let Ok(mut issued) = self.dcr_register(metadata, callback, scopes).await else {
            return Ok(None);
        };
        // Carry operator pins into the fresh value so persistence cannot
        // drop them (same rule as the DCR path in `resolve_client_config`).
        if let Some(existing) = rec.auth_config.oauth2.as_ref() {
            if issued.authorize_url.is_none() {
                issued.authorize_url.clone_from(&existing.authorize_url);
            }
            if issued.token_url.is_none() {
                issued.token_url.clone_from(&existing.token_url);
            }
        }
        let replaced = match account_scope {
            Some(account_id) => {
                backend
                    .replace_oauth2_for_account(&rec.id, account_id, expected_client_id, &issued)
                    .await
            }
            None => {
                backend
                    .replace_oauth2(&rec.id, expected_client_id, &issued)
                    .await
            }
        };
        let Ok(replaced) = replaced else {
            return Ok(None);
        };
        drop(_guard);
        self.release_registration_lock(&lock_key).await;
        tracing::info!(
            server = %rec.id,
            provider = %metadata.authorization_endpoint,
            "oauth: replaced a client the provider refuses to authorize with a fresh registration"
        );
        Ok(Some(replaced))
    }

    /// One authorize probe (see [`Self::authorize_target`]). Rides the
    /// guarded client, so the endpoint is subject to the same SSRF policy
    /// as the URL it is compared with. Never creates a grant: the `state`
    /// and PKCE challenge are discarded and no code is issued.
    async fn probe_authorize_redirect(
        &self,
        authorization_endpoint: &str,
        oauth: &OAuth2Auth,
        redirect_uri: &str,
    ) -> RedirectProbe {
        let Ok(mut probe) = url::Url::parse(authorization_endpoint) else {
            return RedirectProbe::Inconclusive;
        };
        let (challenge, _verifier) = PkceCodeChallenge::new_random_sha256();
        let scope = oauth.scopes.join(" ");
        {
            let mut query = probe.query_pairs_mut();
            query
                .append_pair("response_type", "code")
                .append_pair("client_id", &oauth.client_id)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("state", CsrfToken::new_random().secret())
                .append_pair("code_challenge", challenge.as_str())
                .append_pair("code_challenge_method", "S256");
            if !scope.is_empty() {
                query.append_pair("scope", &scope);
            }
        }
        let Ok(resp) = self.http.get(probe).send().await else {
            return RedirectProbe::Inconclusive;
        };
        let status = resp.status();
        // Drain so the pooled connection is reusable; the body is never
        // read for content (it can be a provider login page).
        let _ = read_body_capped(resp, MAX_PROBE_RESPONSE_BYTES).await;
        if status.is_success() || status.is_redirection() {
            RedirectProbe::Accepted
        } else if status == reqwest::StatusCode::BAD_REQUEST {
            RedirectProbe::Rejected
        } else {
            RedirectProbe::Inconclusive
        }
    }

    /// Complete the code flow identified by its returned `state`: verify
    /// against the pending CSRF secret, exchange `code` over the guarded
    /// client (ship#2 B2 — never rmcp's internal unguarded client), and
    /// persist directly through the credential backend.
    ///
    /// The pending entry is taken atomically only when its initiator is
    /// `expected_admin`, it is unexpired, and the incoming state
    /// constant-time-matches (by sha256 hash). Any mismatch returns
    /// `AuthRequired` and KEEPs a live pending flow alive — so a second
    /// admin replacing the flow between the callback's initiator peek
    /// and this call can never be completed under the first admin's
    /// authority, and a wrong/guessed state never burns the real flow.
    ///
    /// Exchange-failure semantics: an `invalid_grant` answer means the
    /// authorization code is dead (expired, replayed, wrong client), so
    /// the pending entry is consumed. Any other exchange failure
    /// (transport error, provider 5xx, malformed response) is treated
    /// as transient and the entry is restored so the same live flow can
    /// be retried — bounded by the pending TTL and the caller's
    /// completion throttle. Persistence failures after a successful
    /// exchange keep the code consumed (the provider already spent it).
    pub async fn complete_code_flow_by_state(
        &self,
        expected_admin: &str,
        code: &str,
        state: &str,
    ) -> Result<String, UpstreamError> {
        self.complete_code_flow_inner(expected_admin, code, state)
            .await
            .map(|(server_id, _)| server_id)
    }

    /// Complete the flow identified by `state` and return both the server
    /// and the account whose credentials were written.
    pub async fn complete_code_flow_for_account(
        &self,
        expected_admin: &str,
        code: &str,
        state: &str,
    ) -> Result<(String, String), UpstreamError> {
        self.complete_code_flow_inner(expected_admin, code, state)
            .await
    }

    async fn complete_code_flow_inner(
        &self,
        expected_admin: &str,
        code: &str,
        state: &str,
    ) -> Result<(String, String), UpstreamError> {
        self.pending.prune_expired().await;
        // Empty incoming state can never match a stored hash (begin rejects
        // providers that mint no state); the authoritative check is the
        // stored-hash compare in `take_if_state_matches_for_admin` below.
        if state.is_empty() {
            return Err(UpstreamError::AuthRequired("oauth state mismatch".into()));
        }
        let entry = self
            .pending
            .take_if_state_matches_for_admin(state, expected_admin)
            .await
            .ok_or_else(|| UpstreamError::AuthRequired("oauth state mismatch".into()))?;
        let server_id = entry.server_id.clone();
        // Capture before the exchange: a disconnect during it bumps the
        // generation and the save below is dropped.
        let generation = self.credential_generation(&entry.server_id).await;

        let client = match build_oauth_client(&entry.token_endpoint, &entry.oauth) {
            Ok(client) => client,
            Err(err) => {
                self.pending.restore(entry).await;
                return Err(err);
            }
        };
        let redirect = match RedirectUrl::new(entry.redirect_uri.clone()) {
            Ok(redirect) => redirect,
            Err(e) => {
                self.pending.restore(entry).await;
                return Err(UpstreamError::Protocol(format!(
                    "oauth: invalid redirect uri: {e}"
                )));
            }
        };
        // The oauth2 crate's verifier is not Clone; copy its secret so
        // the pending entry stays intact for a possible restore.
        let verifier = PkceCodeVerifier::new(entry.pkce_verifier.secret().clone());
        let token = match client
            .exchange_code(AuthorizationCode::new(code.to_string()))
            .set_pkce_verifier(verifier)
            .set_redirect_uri(std::borrow::Cow::Owned(redirect))
            .request_async(&self.token_http)
            .await
        {
            Ok(token) => token,
            Err(e) => {
                let mapped = map_token_error(&e, "code exchange");
                if !matches!(mapped, UpstreamError::AuthRequired(_)) {
                    tracing::debug!(
                        server_id = %server_id,
                        "oauth: transient code exchange failure; keeping pending flow for retry"
                    );
                    self.pending.restore(entry).await;
                }
                return Err(mapped);
            }
        };
        let mut stored = to_stored(&token, &entry.oauth.client_id);
        stored.client_secret = entry.oauth.client_secret.clone();
        // Fenced: a disconnect while the exchange was in flight wins.
        self.save_fenced(&entry.account_id, &generation, &stored)
            .await?;
        Ok((server_id, entry.account_id))
    }

    /// Client-credentials grant: POST to the discovered token endpoint,
    /// persist the returned token (this grant issues no refresh token).
    pub async fn client_credentials(&self, rec: &McpServerRecord) -> Result<(), UpstreamError> {
        // Stored client only — never DCR on this grant (design: DCR is
        // authorize-time only for `oauth2_code`).
        let oauth = self.require_stored_client(rec).await?;
        let metadata = self.discover_metadata(rec).await?;
        self.validate_metadata(rec, &metadata)?;
        let generation = self.credential_generation(&rec.id).await;
        let token =
            exchange_client_credentials(&metadata.token_endpoint, &oauth, &self.token_http).await?;
        let mut stored = to_stored(&token, &oauth.client_id.clone());
        stored.client_secret = oauth.client_secret.clone();
        tracing::debug!(server_id = %rec.id, "oauth: cc token acquired");
        self.save_fenced(&rec.id, &generation, &stored).await?;
        Ok(())
    }

    /// Unbounded refresh core: refreshes the stored token over the
    /// guarded client and persists through the credential backend.
    /// Only ever called behind the CT bound in [`Self::refresh_ct`].
    async fn refresh_inner(
        &self,
        rec: &McpServerRecord,
        key: &CredentialKey,
    ) -> Result<String, UpstreamError> {
        // Stored client only — a background refresh must never
        // register a new client (its placeholder redirect URI would
        // not match the authorize callback).
        let oauth = self
            .require_stored_client_scoped(rec, key.account_scope())
            .await?;
        let creds = self
            .backend
            .load(key.backend_key(&rec.id))
            .await?
            .ok_or_else(|| UpstreamError::AuthRequired("no oauth credentials".into()))?;
        let refresh_token = creds
            .refresh_token
            .clone()
            .ok_or_else(|| UpstreamError::AuthRequired("no oauth refresh token".into()))?;
        // Captured before discovery + the refresh POST: a disconnect
        // during them bumps the generation and this save is dropped.
        let generation = self.credential_generation(&rec.id).await;
        let metadata = self.discover_metadata(rec).await?;
        self.validate_metadata(rec, &metadata)?;
        let client = build_oauth_client(&metadata.token_endpoint, &oauth)?;
        let token = client
            .exchange_refresh_token(&RefreshToken::new(refresh_token))
            .request_async(&self.token_http)
            .await
            .map_err(|e| map_token_error(&e, "token refresh"))?;
        let mut stored = to_stored(&token, &oauth.client_id);
        // Single source of truth for the client secret (ship#3): the
        // `oauth` client config that signed this refresh — never the
        // possibly-stale copy inside the stored credentials. A still-valid
        // refresh token is preserved when the provider rotates only
        // the access token (RFC 6749 §6).
        stored.client_secret = oauth.client_secret.clone();
        if stored.refresh_token.is_none() {
            stored.refresh_token = creds.refresh_token.clone();
        }
        let access = stored.access_token.clone();
        self.save_fenced(key.backend_key(&rec.id), &generation, &stored)
            .await?;
        Ok(access)
    }

    /// Cancellation-bounded token vending for connect paths: when
    /// `ct` fires (probe deadline, supervisor teardown), the whole
    /// refresh — discovery plus the token POST — stops at the next
    /// await point instead of running to the HTTP client's own
    /// timeout in the background. Cancellation maps to
    /// `Unavailable` (retryable) so a probe deadline reads as a
    /// timeout, never as an auth failure. In-flight HTTP futures are
    /// dropped, not aborted server-side: a refresh POST already sent
    /// may still persist server-side, which is safe (the stored token
    /// simply rotates).
    pub async fn get_valid_token_ct(
        &self,
        rec: &McpServerRecord,
        ct: &tokio_util::sync::CancellationToken,
    ) -> Result<String, UpstreamError> {
        self.get_valid_token_for_key_ct(rec, &CredentialKey::Server, ct)
            .await
    }

    /// Account-scoped token vending for the per-account supervisor: reads
    /// and refreshes the token stored under `account_id`, fenced by the
    /// server so a server disconnect blocks in-flight saves.
    pub async fn get_valid_token_for_account_ct(
        &self,
        rec: &McpServerRecord,
        account_id: &str,
        ct: &tokio_util::sync::CancellationToken,
    ) -> Result<String, UpstreamError> {
        self.get_valid_token_for_key_ct(rec, &CredentialKey::Account(account_id.to_owned()), ct)
            .await
    }

    async fn get_valid_token_for_key_ct(
        &self,
        rec: &McpServerRecord,
        key: &CredentialKey,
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
            r = self.backend.load(key.backend_key(&rec.id)) => r?,
        }
        .ok_or_else(|| UpstreamError::AuthRequired("no oauth credentials".into()))?;
        if !creds.is_expired(&fmcp_core::datetime::now_rfc3339()) {
            return Ok(creds.access_token.clone());
        }
        self.refresh_ct_for_key(rec, key, ct).await
    }

    /// Bounded refresh core; see [`Self::get_valid_token_ct`].
    pub async fn refresh_ct(
        &self,
        rec: &McpServerRecord,
        ct: &tokio_util::sync::CancellationToken,
    ) -> Result<String, UpstreamError> {
        self.refresh_ct_for_key(rec, &CredentialKey::Server, ct)
            .await
    }

    /// Account-scoped bounded refresh; see
    /// [`Self::get_valid_token_for_account_ct`].
    pub async fn refresh_for_account_ct(
        &self,
        rec: &McpServerRecord,
        account_id: &str,
        ct: &tokio_util::sync::CancellationToken,
    ) -> Result<String, UpstreamError> {
        self.refresh_ct_for_key(rec, &CredentialKey::Account(account_id.to_owned()), ct)
            .await
    }

    async fn refresh_ct_for_key(
        &self,
        rec: &McpServerRecord,
        key: &CredentialKey,
        ct: &tokio_util::sync::CancellationToken,
    ) -> Result<String, UpstreamError> {
        tokio::select! {
            biased;
            _ = ct.cancelled() => Err(UpstreamError::Unavailable(
                "oauth token refresh cancelled".into()
            )),
            r = self.refresh_inner(rec, key) => r,
        }
    }

    /// Invalidate any pending code flow for `server_id` (disconnect
    /// path, before [`Self::clear_credentials`]): a later callback or
    /// paste with the old `state` finds no entry. A flow whose entry was
    /// already taken is caught by the generation fence instead.
    pub async fn cancel_pending(&self, server_id: &str) {
        self.pending.remove(server_id).await;
    }

    /// Forget stored credentials under the per-server fence: bump the
    /// generation, then delete the backend rows, both inside the fence
    /// lock. A save that captured the old generation is dropped (see
    /// [`Self::save_fenced`]); one that completed before this call is
    /// deleted. Idempotent. The server-keyed key clears every account
    /// credential of the server at once (the disconnect path: the whole
    /// server loses its OAuth), while
    /// [`Self::clear_account_credentials`] removes one account's row.
    pub async fn clear_credentials(&self, server_id: &str) -> Result<(), UpstreamError> {
        let fence = self.fence_for(server_id).await;
        let mut generation = fence.lock().await;
        *generation = generation.wrapping_add(1);
        self.backend.clear(server_id).await
    }

    /// Clear one account's credentials under its server's fence: a save
    /// for that server that captured the old generation is dropped, and
    /// only `account_id`'s stored token is removed.
    pub async fn clear_account_credentials(
        &self,
        server_id: &str,
        account_id: &str,
    ) -> Result<(), UpstreamError> {
        let fence = self.fence_for(server_id).await;
        let mut generation = fence.lock().await;
        *generation = generation.wrapping_add(1);
        self.backend.clear(account_id).await
    }

    #[cfg(feature = "test-fixtures")]
    pub async fn load_for_test(&self, server_id: &str) -> Option<StoredCredentials> {
        self.backend.load(server_id).await.ok().flatten()
    }

    #[cfg(feature = "test-fixtures")]
    pub async fn backend_save_for_test(
        &self,
        server_id: &str,
        access_token: &str,
        refresh_token: Option<&str>,
    ) {
        let creds = StoredCredentials {
            client_id: "fmcp-client".into(),
            client_secret: None,
            access_token: access_token.into(),
            refresh_token: refresh_token.map(str::to_string),
            expires_at: "2000-01-01T00:00:00Z".into(),
            scope: None,
            token_type: Some("Bearer".into()),
        };
        self.backend.save(server_id, &creds).await.unwrap();
    }
}

/// Pick the RFC 7591 `token_endpoint_auth_method` this client can
/// speak: `"none"` when advertised or when the field is absent, else
/// `"client_secret_basic"` when advertised, else `None` (DCR unsupported
/// this cycle).
pub fn select_token_auth_method(metadata: &AuthorizationMetadata) -> Option<&'static str> {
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

/// RFC 8414 well-known candidate paths for a base path + resource
/// name, deduped, in discovery order (mirrors rmcp 0.9.1):
/// canonical-with-path, path-prefixed, canonical last.
fn well_known_paths(base_path: &str, resource: &str) -> Vec<String> {
    let trimmed = base_path.trim_start_matches('/').trim_end_matches('/');
    let canonical = format!("/.well-known/{resource}");
    if trimmed.is_empty() {
        return vec![canonical];
    }
    let mut candidates = Vec::new();
    for candidate in [
        format!("{canonical}/{trimmed}"),
        format!("/{trimmed}/.well-known/{resource}"),
        canonical,
    ] {
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    candidates
}

/// Protected-resource metadata fields discovery consumes (RFC 9728).
#[derive(serde::Deserialize)]
struct ResourceServerMetadata {
    authorization_server: Option<String>,
    authorization_servers: Option<Vec<String>>,
}

/// Extract the `resource_metadata=` URL from a `WWW-Authenticate`
/// header value (case-insensitive key; quoted or token value;
/// absolute or relative to `base_url`). Mirrors rmcp 0.9.1.
fn extract_resource_metadata_url(header: &str, base_url: &url::Url) -> Option<url::Url> {
    let header_lowercase = header.to_ascii_lowercase();
    let fragment_key = "resource_metadata=";
    let mut search_offset = 0;
    while let Some(pos) = header_lowercase[search_offset..].find(fragment_key) {
        let global_pos = search_offset + pos + fragment_key.len();
        let value_slice = &header[global_pos..];
        if let Some((value, consumed)) = parse_next_header_value(value_slice) {
            if let Ok(url) = url::Url::parse(&value) {
                return Some(url);
            }
            if let Ok(url) = base_url.join(&value) {
                return Some(url);
            }
            search_offset = global_pos + consumed;
            continue;
        }
        break;
    }
    None
}

/// Parse one auth-param value (quoted-string with escapes, or token
/// ending at `,`/`;`/whitespace) plus bytes consumed. Mirrors rmcp.
fn parse_next_header_value(fragment: &str) -> Option<(String, usize)> {
    let trimmed = fragment.trim_start();
    let leading_ws = fragment.len() - trimmed.len();
    if let Some(stripped) = trimmed.strip_prefix('"') {
        let mut escaped = false;
        let mut result = String::new();
        for (idx, ch) in stripped.char_indices() {
            if escaped {
                result.push(ch);
                escaped = false;
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '"' => return Some((result, leading_ws + idx + 2)),
                _ => result.push(ch),
            }
        }
        None
    } else {
        let end = trimmed
            .find(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .unwrap_or(trimmed.len());
        Some((trimmed[..end].to_string(), leading_ws + end))
    }
}

/// Streaming capped body read (ship#2 B1): accumulates chunks and
/// returns `None` the moment the running total exceeds `cap`, so the
/// caller never buffers more than `cap` + one chunk. A `content_length`
/// fast-reject runs first as belt-and-braces (never as a substitute —
/// chunked and gzip-expanded bodies lie about their length).
async fn read_body_capped(mut resp: reqwest::Response, cap: usize) -> Option<Vec<u8>> {
    if resp.content_length().is_some_and(|n| n > cap as u64) {
        return None;
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if buf.len() + chunk.len() > cap {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    Some(buf)
}

/// Full code-flow client (auth + token + redirect), used only to mint
/// the authorize URL at begin time. The exchange rebuilds a
/// token-only client from the pending entry — both ride `self.http`.
fn build_code_client(
    authorize_endpoint: &str,
    token_endpoint: &str,
    redirect_uri: &str,
    oauth: &OAuth2Auth,
) -> Result<
    BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>,
    UpstreamError,
> {
    let auth_url = AuthUrl::new(authorize_endpoint.to_string())
        .map_err(|e| UpstreamError::Config(format!("invalid authorize url: {e}")))?;
    let redirect = RedirectUrl::new(redirect_uri.to_string())
        .map_err(|e| UpstreamError::Config(format!("invalid redirect uri: {e}")))?;
    let mut builder = BasicClient::new(ClientId::new(oauth.client_id.clone()))
        .set_auth_uri(auth_url)
        .set_token_uri(
            TokenUrl::new(token_endpoint.to_string())
                .map_err(|e| UpstreamError::Config(format!("invalid token url: {e}")))?,
        )
        .set_redirect_uri(redirect);
    if let Some(secret) = &oauth.client_secret {
        builder = builder.set_client_secret(ClientSecret::new(secret.clone()));
    }
    Ok(builder)
}

/// Map an `oauth2` token-endpoint failure onto the safe upstream
/// vocabulary: `invalid_grant` → AuthRequired (re-auth needed);
/// everything else collapses to a static Protocol string (no provider
/// body, code, secret, or URL detail ever reaches the error).
fn map_token_error<E>(
    err: &RequestTokenError<E, oauth2::basic::BasicErrorResponse>,
    what: &str,
) -> UpstreamError
where
    E: std::error::Error + 'static,
{
    match err {
        RequestTokenError::ServerResponse(resp) => {
            tracing::debug!(what, error = %resp.error(), "oauth: token endpoint refused");
            if resp.error() == &oauth2::basic::BasicErrorResponseType::InvalidGrant {
                UpstreamError::AuthRequired("oauth grant invalid or expired".into())
            } else {
                UpstreamError::Protocol(format!("oauth {what} failed"))
            }
        }
        RequestTokenError::Request(_) => {
            tracing::debug!(what, "oauth: token request transport failure");
            UpstreamError::Protocol(format!("oauth {what} failed"))
        }
        _ => UpstreamError::Protocol(format!("oauth {what} failed")),
    }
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
fn validate_endpoint_issuer_origin(
    discovered: &str,
    issuer_origin: &str,
    what: &str,
) -> Result<(), UpstreamError> {
    if fmcp_core::net::url_origin(discovered).as_deref() != Some(issuer_origin) {
        return Err(UpstreamError::Config(format!(
            "oauth: discovered {what} endpoint does not match authorization server issuer"
        )));
    }
    Ok(())
}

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
    http: &CappedHttpClient,
) -> Result<OAuthTokenResponse, UpstreamError> {
    let client = build_oauth_client(token_endpoint, oauth)?;
    let mut req = client.exchange_client_credentials();
    for scope in &oauth.scopes {
        req = req.add_scope(Scope::new(scope.clone()));
    }
    req.request_async(http)
        .await
        .map_err(|e| map_token_error(&e, "client credentials exchange"))
}

#[cfg(test)]
mod prune_tests {
    use crate::fixture::test_support;

    use super::*;

    /// Ship#3 coverage: header-value parsing for
    /// `WWW-Authenticate: Bearer resource_metadata="…"` extraction —
    /// quoted (with escapes), bare, comma/semicolon terminated.
    #[test]
    fn parse_next_header_value_variants() {
        assert_eq!(
            parse_next_header_value(r#""https://x/prm"rest"#),
            Some(("https://x/prm".to_string(), 15))
        );
        assert_eq!(
            parse_next_header_value(r#""a\"b"tail"#),
            Some(("a\"b".to_string(), 6))
        );
        assert_eq!(
            parse_next_header_value("https://x/prm, next"),
            Some(("https://x/prm".to_string(), 13))
        );
        assert_eq!(
            parse_next_header_value("  https://x/prm; soft"),
            Some(("https://x/prm".to_string(), 15))
        );
        assert_eq!(parse_next_header_value("\"unterminated"), None);
    }

    #[test]
    fn extract_resource_metadata_url_variants() {
        let base: url::Url = "https://api.example/mcp".parse().unwrap();
        let hit = extract_resource_metadata_url(
            r#"Bearer resource_metadata="https://as.example/prm", error="x""#,
            &base,
        )
        .expect("extracts quoted");
        assert_eq!(hit.as_str(), "https://as.example/prm");
        let bare =
            extract_resource_metadata_url("Bearer resource_metadata=https://as.example/prm", &base)
                .expect("extracts bare");
        assert_eq!(bare.as_str(), "https://as.example/prm");
        assert_eq!(
            extract_resource_metadata_url("Bearer", &base),
            None,
            "no parameter"
        );
        // A value that fails absolute parsing falls back to a
        // relative join against the base (rmcp behavior); a header
        // with no parameter at all yields None above.
        let joined = extract_resource_metadata_url("Bearer resource_metadata=\"/prm.json\"", &base)
            .expect("relative value joins against base");
        assert_eq!(joined.as_str(), "https://api.example/prm.json");
    }

    #[test]
    fn well_known_paths_order_and_dedup() {
        // Order mirrors rmcp 0.9.1: canonical-with-path first,
        // then path-prefixed, canonical last.
        assert_eq!(
            well_known_paths("/mcp", "oauth-authorization-server"),
            vec![
                "/.well-known/oauth-authorization-server/mcp".to_string(),
                "/mcp/.well-known/oauth-authorization-server".to_string(),
                "/.well-known/oauth-authorization-server".to_string(),
            ]
        );
        assert_eq!(
            well_known_paths("/", "oauth-protected-resource"),
            vec!["/.well-known/oauth-protected-resource".to_string()]
        );
        assert_eq!(
            well_known_paths("", "oauth-protected-resource"),
            vec!["/.well-known/oauth-protected-resource".to_string()]
        );
    }

    /// Ship#3 coverage: the capping transport's error Display/source
    /// (both variants) — messages are static, never body-derived.
    #[test]
    fn capped_http_error_display_and_source() {
        let big = CappedHttpError::BodyTooLarge;
        assert_eq!(big.to_string(), "token response exceeds size cap");
        assert!(std::error::Error::source(&big).is_none());
        // A request that cannot even be constructed (invalid header
        // value) yields a genuine reqwest error for the Transport arm.
        let transport = CappedHttpError::Transport(
            reqwest::Client::new()
                .get("http://127.0.0.1:9/x")
                .header("x-test", "bad\nvalue")
                .build()
                .unwrap_err(),
        );
        assert!(!transport.to_string().is_empty());
        assert!(std::error::Error::source(&transport).is_some());
    }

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
            let mk = |expires, server_id: &str| PendingEntry {
                server_id: server_id.to_string(),
                account_id: server_id.to_string(),
                pkce_verifier: PkceCodeVerifier::new("v".repeat(43)),
                oauth: OAuth2Auth::default(),
                token_endpoint: "http://127.0.0.1:9/token".into(),
                redirect_uri: "http://127.0.0.1:9/callback".into(),
                state_hash: sha256_hex("state"),
                admin_id: "admin-1".into(),
                expires,
            };
            map.insert(
                "live".into(),
                mk(std::time::Instant::now() + Duration::from_secs(60), "live"),
            );
            map.insert(
                "stale".into(),
                mk(std::time::Instant::now() - Duration::from_secs(1), "stale"),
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
                    account_id: "srv".into(),
                    pkce_verifier: PkceCodeVerifier::new("v".repeat(43)),
                    oauth: OAuth2Auth::default(),
                    token_endpoint: "http://127.0.0.1:9/token".into(),
                    redirect_uri: "http://127.0.0.1:9/callback".into(),
                    state_hash: sha256_hex("state"),
                    admin_id: "admin-1".into(),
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
}
