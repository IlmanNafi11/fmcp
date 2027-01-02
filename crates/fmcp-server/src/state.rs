//! Shared application state and its builder.
//!
//! Handlers receive `AppState` through axum's `State` extractor. New fields are
//! added through `AppStateBuilder` (plan 02 adds upstream fields there), never by
//! widening `AppState` ad hoc.

use std::sync::Arc;
use std::time::Duration;

use fmcp_auth::{AuthService, LoginThrottle};
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_core::error::FmcpError;
use fmcp_mcp::manager::UpstreamManager;
use fmcp_store::Store;

/// Session cookie name (spec: normative decision 1).
pub const SESSION_COOKIE: &str = "fmcp_session";
/// Default admin session lifetime (cookie `Max-Age` and stored expiry).
pub const DEFAULT_SESSION_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// Failed logins allowed per `(ip, email)` before the key is locked.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 4;
/// Sliding window over which failed logins are counted.
pub const DEFAULT_THROTTLE_WINDOW: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub auth: Arc<AuthService>,
    pub crypto: Arc<Crypto>,
    pub cfg: Arc<Config>,
    /// Upstream supervisor: connection lifecycle, statuses, tool cache.
    pub upstreams: Arc<UpstreamManager<fmcp_store::McpServersRepo>>,
    pub throttle: Arc<LoginThrottle>,
    /// OAuth2 flows for upstream servers (authorize/callback handlers).
    /// Private: every caller goes through `oauth_flow()`.
    oauth_flow: std::sync::Arc<fmcp_mcp::auth::OAuthFlow>,
    /// Lifetime of sessions created by this instance; also the cookie `Max-Age`.
    pub session_ttl: Duration,
    /// Virtual key authentication (MCP inbound extractor).
    pub virtual_keys: Arc<fmcp_auth::virtual_key::VirtualKeyAuth>,
    /// Event log repo: production `EventSink` for the supervisor and the
    /// read model behind `GET /api/events` (one shared instance so the
    /// append-prune cadence is process-wide).
    pub events: Arc<fmcp_store::EventsRepo>,
    /// Gateway telemetry queue: the non-blocking sink handed to inbound
    /// handlers and the mount middleware (contracts §25, ADR-011).
    pub telemetry: Arc<crate::telemetry::Telemetry>,
    /// Google OIDC transport (`None` when Google sign-in is unconfigured;
    /// tests inject a mock identity provider through `AppStateBuilder`).
    pub google_client: Option<Arc<dyn crate::handlers::auth_google::GoogleClient>>,
    /// Password-reset email sender (Resend in production; tests inject a fake).
    pub reset_mailer: Arc<dyn crate::handlers::password_reset::ResetMailer>,
    /// Per-admin throttle on failed OAuth callback/paste completions
    /// (ship#3 L3): bounds state-guessing against the global callback
    /// without affecting the initiating admin's legitimate retry
    /// (successes are never counted).
    pub oauth_throttle: Arc<crate::handlers::mcp_servers::oauth::OAuthAttemptThrottle>,
    /// Bare hosts the Host/Origin guards accept, built once from `cfg` at
    /// startup (O2): the admin middleware and the `/mcp` mount both read
    /// this instead of cloning and re-parsing the config per request.
    pub trusted_hosts: Arc<[String]>,
    /// Post-commit account-write notification wired into every
    /// `accounts_repo()` handle (see [`Self::accounts_repo`]).
    account_write_hook: fmcp_store::AccountWriteHook,
}

impl AppState {
    /// Cheap registry handle for handler writes (same pool + crypto).
    pub fn mcp_servers_repo(&self) -> fmcp_store::McpServersRepo {
        fmcp_store::McpServersRepo::new(self.store.pool().clone(), self.crypto.clone())
    }

    /// Icon bytes/metadata handle (same pool; icons never ride the record).
    pub fn server_icons_repo(&self) -> fmcp_store::ServerIconRepo {
        fmcp_store::ServerIconRepo::new(self.store.pool().clone())
    }

    /// Accounts handle (same pool + crypto for sealed account credentials),
    /// carrying the post-commit write hook that keeps the manager's
    /// per-account view-fingerprint stamp coherent with direct repo writes.
    pub fn accounts_repo(&self) -> fmcp_store::AccountsRepo {
        fmcp_store::AccountsRepo::new(self.store.pool().clone(), self.crypto.clone())
            .with_write_hook(self.account_write_hook.clone())
    }

    /// Cheap virtual-composition/keys handle for handler writes (same pool).
    pub fn virtual_repo(&self) -> fmcp_store::VirtualRepo {
        fmcp_store::VirtualRepo::new(self.store.pool().clone())
    }

    /// Shared OAuth flow handle (in-flight code flows per upstream).
    pub fn oauth_flow(&self) -> &std::sync::Arc<fmcp_mcp::auth::OAuthFlow> {
        &self.oauth_flow
    }
}

/// Assembles `AppState`; required fields are validated in `build`.
#[derive(Default)]
pub struct AppStateBuilder {
    store: Option<Store>,
    auth: Option<Arc<AuthService>>,
    crypto: Option<Arc<Crypto>>,
    cfg: Option<Arc<Config>>,
    throttle: Option<Arc<LoginThrottle>>,
    session_ttl: Option<Duration>,
    upstreams: Option<Arc<UpstreamManager<fmcp_store::McpServersRepo>>>,
    oauth_flow: Option<Arc<fmcp_mcp::auth::OAuthFlow>>,
    virtual_keys: Option<Arc<fmcp_auth::virtual_key::VirtualKeyAuth>>,
    events: Option<Arc<fmcp_store::EventsRepo>>,
    telemetry: Option<Arc<crate::telemetry::Telemetry>>,
    /// Optional injected Google client (tests); defaults from Config.
    google_client: Option<Arc<dyn crate::handlers::auth_google::GoogleClient>>,
    /// Optional injected reset mailer (tests); defaults from Config.
    reset_mailer: Option<Arc<dyn crate::handlers::password_reset::ResetMailer>>,
    /// Optional custom runtime service (tests with counting fetchers).
    /// When absent, `build` always installs the Config-derived service,
    /// including into a caller-injected manager.
    runtime: Option<fmcp_mcp::connect::runtime::RuntimeService>,
}

impl AppStateBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn store(mut self, store: Store) -> Self {
        self.store = Some(store);
        self
    }

    pub fn auth(mut self, auth: Arc<AuthService>) -> Self {
        self.auth = Some(auth);
        self
    }

    pub fn crypto(mut self, crypto: Arc<Crypto>) -> Self {
        self.crypto = Some(crypto);
        self
    }

    pub fn config(mut self, cfg: Arc<Config>) -> Self {
        self.cfg = Some(cfg);
        self
    }

    pub fn throttle(mut self, throttle: Arc<LoginThrottle>) -> Self {
        self.throttle = Some(throttle);
        self
    }

    pub fn session_ttl(mut self, ttl: Duration) -> Self {
        self.session_ttl = Some(ttl);
        self
    }

    pub fn upstreams(
        mut self,
        upstreams: Arc<UpstreamManager<fmcp_store::McpServersRepo>>,
    ) -> Self {
        self.upstreams = Some(upstreams);
        self
    }

    pub fn oauth_flow(mut self, flow: Arc<fmcp_mcp::auth::OAuthFlow>) -> Self {
        self.oauth_flow = Some(flow);
        self
    }

    pub fn virtual_keys(mut self, auth: Arc<fmcp_auth::virtual_key::VirtualKeyAuth>) -> Self {
        self.virtual_keys = Some(auth);
        self
    }

    pub fn events(mut self, events: Arc<fmcp_store::EventsRepo>) -> Self {
        self.events = Some(events);
        self
    }

    /// Inject the gateway telemetry queue (tests use a stalled queue to
    /// prove emission never blocks the MCP response).
    pub fn telemetry(mut self, telemetry: Arc<crate::telemetry::Telemetry>) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    pub fn runtime(mut self, rt: fmcp_mcp::connect::runtime::RuntimeService) -> Self {
        self.runtime = Some(rt);
        self
    }

    /// Inject a Google client (tests use a mock identity provider).
    pub fn google_client(
        mut self,
        client: Arc<dyn crate::handlers::auth_google::GoogleClient>,
    ) -> Self {
        self.google_client = Some(client);
        self
    }

    /// Inject a reset mailer (tests use a capturing fake).
    pub fn reset_mailer(
        mut self,
        mailer: Arc<dyn crate::handlers::password_reset::ResetMailer>,
    ) -> Self {
        self.reset_mailer = Some(mailer);
        self
    }

    /// Build the state; `store`, `crypto`, and `config` are required.
    ///
    /// `auth` and `throttle` default from the store, so tests and the binary
    /// never assemble them twice. A caller-supplied `auth` owns its own TTL;
    /// pass `session_ttl` explicitly to keep the cookie `Max-Age` in sync.
    pub fn build(self) -> Result<AppState, FmcpError> {
        let store = self
            .store
            .ok_or_else(|| FmcpError::Config("AppStateBuilder: missing store".into()))?;
        let crypto = self
            .crypto
            .ok_or_else(|| FmcpError::Config("AppStateBuilder: missing crypto".into()))?;
        let cfg = self
            .cfg
            .ok_or_else(|| FmcpError::Config("AppStateBuilder: missing config".into()))?;
        let session_ttl = self.session_ttl.unwrap_or(DEFAULT_SESSION_TTL);
        let auth = self
            .auth
            .unwrap_or_else(|| Arc::new(AuthService::new(store.clone(), session_ttl)));
        let throttle = self.throttle.unwrap_or_else(|| {
            Arc::new(LoginThrottle::new(
                DEFAULT_MAX_ATTEMPTS,
                DEFAULT_THROTTLE_WINDOW,
            ))
        });
        let oauth = match self.oauth_flow {
            Some(f) => f,
            None => Arc::new(
                fmcp_mcp::auth::OAuthFlow::try_with_allowlist(
                    // Ship#2 B3: the shipped binary's token backend is
                    // the encrypted store repo, never the in-memory
                    // fake — access/refresh tokens must survive a
                    // restart for the OAuth flow to be usable at all.
                    Arc::new(fmcp_store::OAuthCredentialRepo::new(
                        store.pool().clone(),
                        crypto.clone(),
                    )),
                    Some(Arc::new(fmcp_store::McpServersRepo::new(
                        store.pool().clone(),
                        crypto.clone(),
                    ))),
                    fmcp_mcp::auth::PendingAuthRegistry::new(),
                    cfg.public_base_url.clone(),
                    cfg.upstream_allow_cidrs.clone(),
                )
                .map_err(FmcpError::Config)?,
            ),
        };
        let virtual_keys = self.virtual_keys.unwrap_or_else(|| {
            Arc::new(fmcp_auth::virtual_key::VirtualKeyAuth::new(Arc::new(
                fmcp_store::VirtualRepo::new(store.pool().clone()),
            )))
        });
        let events = self
            .events
            .unwrap_or_else(|| Arc::new(fmcp_store::EventsRepo::new(store.pool().clone())));
        let telemetry = self
            .telemetry
            .unwrap_or_else(|| Arc::new(crate::telemetry::Telemetry::new(events.clone())));
        // The Config-derived runtime service is constructed LAZILY:
        // only on the path that actually installs it. Constructing
        // (and discarding) one when a caller-injected custom runtime
        // wins wasted a TLS client build and could log a spurious
        // "downloads unavailable" degradation for a service that is
        // never used. Injection still cannot bypass config: an
        // injected manager without an explicit custom runtime gets
        // the Config-derived default installed here.
        let default_runtime = || {
            fmcp_mcp::connect::runtime::RuntimeService::new(
                fmcp_mcp::connect::runtime::RuntimeConfig {
                    root: cfg
                        .stdio_runtime_dir
                        .clone()
                        .unwrap_or_else(|| cfg.data_dir.join("runtimes")),
                    enabled: cfg.stdio_runtimes_enabled,
                    fetch_timeout: Duration::from_secs(cfg.stdio_fetch_timeout_secs),
                    fetch_permits: 1,
                },
            )
            .with_event_sink(events.clone())
        };
        let upstreams = match self.upstreams {
            Some(u) => {
                match self.runtime {
                    Some(custom) => u.set_runtime(custom),
                    None => u.set_runtime(default_runtime()),
                }
                u
            }
            None => {
                let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
                let runtime = match self.runtime {
                    Some(custom) => custom,
                    None => default_runtime(),
                };
                Arc::new(
                    UpstreamManager::try_new(repo, crypto.clone(), oauth.clone())
                        .map_err(FmcpError::Config)?
                        .try_with_upstream_allow_cidrs(cfg.upstream_allow_cidrs.clone())
                        .map_err(FmcpError::Config)?
                        .with_event_sink(events.clone())
                        .with_runtime(runtime),
                )
            }
        };
        let reset_mailer = self.reset_mailer.unwrap_or_else(|| {
            let built = cfg
                .resend_api_key
                .as_ref()
                .map(|key| key.expose().to_owned())
                .zip(cfg.reset_from_email.clone())
                .and_then(|(key, from)| {
                    crate::handlers::password_reset::ResendMailer::new(key, from)
                });
            match built {
                Some(mailer) => {
                    Arc::new(mailer) as Arc<dyn crate::handlers::password_reset::ResetMailer>
                }
                None => Arc::new(crate::handlers::password_reset::UnconfiguredMailer)
                    as Arc<dyn crate::handlers::password_reset::ResetMailer>,
            }
        });
        let google_client = self.google_client.or_else(|| {
            let client_id = cfg.google_client_id.clone()?;
            let secret = cfg.google_client_secret.as_ref()?.expose().to_owned();
            crate::handlers::auth_google::HttpGoogleClient::new(client_id, secret)
                .map(|c| Arc::new(c) as Arc<dyn crate::handlers::auth_google::GoogleClient>)
        });
        let trusted_hosts: Arc<[String]> = cfg.trusted_host_allowlist().into();
        // Account writes that bypass the admin handlers (direct repo use)
        // still invalidate the manager's view: the post-commit hook below
        // refreshes the account's metadata stamp so a rename rebuilds the
        // inbound view and its frozen telemetry labels.
        let account_write_hook: fmcp_store::AccountWriteHook = {
            let upstreams = upstreams.clone();
            Arc::new(move |account_id: String| {
                let upstreams = upstreams.clone();
                Box::pin(async move { upstreams.refresh_account_meta(&account_id).await })
            })
        };
        Ok(AppState {
            store,
            auth,
            crypto,
            cfg,
            throttle,
            google_client,
            reset_mailer,
            upstreams,
            oauth_flow: oauth,
            session_ttl,
            virtual_keys,
            events,
            telemetry,
            oauth_throttle: Arc::new(
                crate::handlers::mcp_servers::oauth::OAuthAttemptThrottle::new(),
            ),
            trusted_hosts,
            account_write_hook,
        })
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    async fn store(dir: &tempfile::TempDir) -> Store {
        Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap()
    }

    #[tokio::test]
    async fn build_requires_store_crypto_config() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            AppStateBuilder::new().build(),
            Err(FmcpError::Config(_))
        ));
        let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
        let store = store(&dir).await;
        let cfg = Arc::new(Config::from_parts(None, &[]).unwrap());
        let state = AppStateBuilder::new()
            .store(store)
            .crypto(crypto)
            .config(cfg)
            .build()
            .unwrap();
        assert_eq!(state.session_ttl, DEFAULT_SESSION_TTL);
        assert!(state.trusted_hosts.is_empty());
    }

    /// O2: the Host/Origin allowlist is built once, at startup, and every
    /// request reads the same `Arc<[String]>`. Before the fix both guards
    /// called `Config::trusted_host_allowlist()` per request, which cloned
    /// the Vec and re-parsed `public_base_url`'s host each time.
    ///
    /// The counter is per-`Config` (not process-global) so parallel tests
    /// cannot perturb it: one explicit read, one build, then requests must
    /// not add any.
    #[tokio::test]
    async fn trusted_hosts_are_built_once_from_config() {
        use axum::http::{Request, StatusCode, header::HOST};
        use tower::ServiceExt as _;

        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
        let store = store(&dir).await;
        let cfg = Arc::new(
            Config::from_parts(
                None,
                &[
                    ("FMCP_PUBLIC_BASE_URL", "https://mcp.example.com"),
                    ("FMCP_TRUSTED_HOSTS", "Alt.Example.com"),
                ],
            )
            .unwrap(),
        );
        let expected = cfg.trusted_host_allowlist();
        assert_eq!(cfg.trusted_host_allowlist_builds.count(), 1);
        let state = AppStateBuilder::new()
            .store(store)
            .crypto(crypto)
            .config(cfg.clone())
            .build()
            .unwrap();
        assert_eq!(
            cfg.trusted_host_allowlist_builds.count(),
            2,
            "AppStateBuilder::build must be the only caller"
        );
        assert_eq!(&*state.trusted_hosts, expected.as_slice());
        assert!(state.trusted_hosts.iter().any(|h| h == "alt.example.com"));
        assert!(state.trusted_hosts.iter().any(|h| h == "mcp.example.com"));

        // Both guards run per request; neither may rebuild the allowlist.
        let app = crate::router(state);
        for host in ["mcp.example.com", "evil.example.com"] {
            let admin = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/me")
                        .header(HOST, host)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                admin.status(),
                if host == "mcp.example.com" {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::FORBIDDEN
                }
            );
            let mount = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header(HOST, host)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                mount.status(),
                if host == "mcp.example.com" {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::FORBIDDEN
                }
            );
        }
        assert_eq!(
            cfg.trusted_host_allowlist_builds.count(),
            2,
            "a request rebuilt the allowlist"
        );
    }

    #[tokio::test]
    async fn upstream_allow_cidrs_reach_manager_and_oauth_flow() {
        // /ship test gap: the SEC-01 allowlist from config must actually
        // reach BOTH the upstream manager and the OAuth flow client —
        // a dropped clone here silently disables the SSRF guard.
        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
        let store = store(&dir).await;
        let cfg = Config::from_parts(
            None,
            &[("FMCP_UPSTREAM_ALLOW_CIDRS", "10.0.0.0/8,192.168.0.0/16")],
        )
        .unwrap();
        let expected = cfg.upstream_allow_cidrs.clone();
        assert_eq!(expected.len(), 2, "fixture CIDRs must parse");
        let state = AppStateBuilder::new()
            .store(store)
            .crypto(crypto)
            .config(Arc::new(cfg))
            .build()
            .unwrap();
        assert_eq!(state.upstreams.upstream_allow_cidrs(), expected.as_slice());
        assert_eq!(state.oauth_flow().allow_cidrs(), expected.as_slice());
    }

    #[tokio::test]
    async fn explicit_session_ttl_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
        let store = store(&dir).await;
        let state = AppStateBuilder::new()
            .store(store)
            .crypto(crypto)
            .config(Arc::new(Config::from_parts(None, &[]).unwrap()))
            .session_ttl(Duration::from_secs(60))
            .build()
            .unwrap();
        assert_eq!(state.session_ttl, Duration::from_secs(60));
    }

    #[tokio::test]
    async fn stdio_runtime_config_reaches_default_runtime_service() {
        // /ship test gap: the default builder must wire stdio keys from
        // Config into RuntimeService — a dropped clone silently
        // disables managed runtimes or uses wrong timeout/dir.
        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
        let store = store(&dir).await;
        let runtime_dir = dir.path().join("runtimes");
        let cfg = Arc::new(
            Config::from_parts(
                None,
                &[
                    ("FMCP_STDIO_FETCH_TIMEOUT_SECS", "45"),
                    ("FMCP_STDIO_RUNTIMES_ENABLED", "false"),
                    ("FMCP_STDIO_RUNTIME_DIR", runtime_dir.to_str().unwrap()),
                ],
            )
            .unwrap(),
        );
        let state = AppStateBuilder::new()
            .store(store)
            .crypto(crypto)
            .config(cfg)
            .build()
            .unwrap();
        let runtime = state.upstreams.runtime();
        assert_eq!(runtime.fetch_timeout(), Duration::from_secs(45));
        // Root wiring: install dirs resolve under the configured root,
        // never the process cwd — a dropped clone would fall back to
        // `./data/runtimes` and make this assertion machine-dependent.
        let rt = fmcp_mcp::connect::runtime::catalog()
            .iter()
            .find(|r| r.id == "node")
            .unwrap();
        let install = runtime.install_dir(
            rt,
            fmcp_mcp::connect::runtime::Arch::X86_64,
            fmcp_mcp::connect::runtime::Libc::Musl,
        );
        assert!(
            install.starts_with(&runtime_dir),
            "install dir {install:?} must be under configured root {runtime_dir:?}"
        );
        // Disabled + uncached (temp root is empty by construction):
        // probe for a catalog launcher reports the disabled detail
        // regardless of the host PATH (explicit empty search dirs).
        let probe = runtime.check_command_in_dirs("npx", &[]);
        assert_eq!(
            probe.status,
            fmcp_mcp::connect::runtime::CommandAvailability::Missing
        );
        assert!(probe.detail.contains("disabled"), "{}", probe.detail);
    }

    #[tokio::test]
    async fn injected_upstreams_receive_config_runtime() {
        // R4: a caller-injected manager must not bypass Config — the
        // builder installs the Config-derived runtime service into it.
        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
        let store = store(&dir).await;
        let runtime_dir = dir.path().join("runtimes");
        let cfg = Arc::new(
            Config::from_parts(
                None,
                &[
                    ("FMCP_STDIO_FETCH_TIMEOUT_SECS", "99"),
                    ("FMCP_STDIO_RUNTIME_DIR", runtime_dir.to_str().unwrap()),
                ],
            )
            .unwrap(),
        );
        let repo = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());
        let oauth = Arc::new(fmcp_mcp::fixture::test_support::oauth_flow_with_allowlist(
            Arc::new(fmcp_mcp::auth::InMemoryBackend::default()),
            fmcp_mcp::auth::PendingAuthRegistry::new(),
            None,
            Vec::new(),
        ));
        let injected = Arc::new(fmcp_mcp::fixture::test_support::upstream_manager(
            repo,
            crypto.clone(),
            oauth,
        ));
        let state = AppStateBuilder::new()
            .store(store)
            .crypto(crypto)
            .config(cfg)
            .upstreams(injected)
            .build()
            .unwrap();
        assert_eq!(
            state.upstreams.runtime().fetch_timeout(),
            Duration::from_secs(99),
            "injected manager must carry the Config runtime"
        );
    }
    #[tokio::test]
    async fn default_oauth_flow_wires_store_client_config_backend() {
        // The shipped binary (`serve` goes through this builder default)
        // must persist DCR-issued clients via McpServersRepo; a `None`
        // backend would make every automatic registration fail.
        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
        let store = store(&dir).await;
        let state = AppStateBuilder::new()
            .store(store)
            .crypto(crypto)
            .config(Arc::new(Config::from_parts(None, &[]).unwrap()))
            .build()
            .unwrap();
        assert!(
            state.oauth_flow().has_client_config_backend(),
            "default OAuthFlow must carry the store client-config backend"
        );
    }

    #[tokio::test]
    async fn injected_oauth_flow_without_client_backend_reports_none() {
        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
        let store = store(&dir).await;
        let injected = Arc::new(fmcp_mcp::fixture::test_support::oauth_flow_with_allowlist(
            Arc::new(fmcp_mcp::auth::InMemoryBackend::default()),
            fmcp_mcp::auth::PendingAuthRegistry::new(),
            None,
            Vec::new(),
        ));
        let state = AppStateBuilder::new()
            .store(store)
            .crypto(crypto)
            .config(Arc::new(Config::from_parts(None, &[]).unwrap()))
            .oauth_flow(injected)
            .build()
            .unwrap();
        assert!(!state.oauth_flow().has_client_config_backend());
    }
}
