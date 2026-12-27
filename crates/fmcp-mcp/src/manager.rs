//! Upstream supervisor (plan 02 task 5): per-server connection lifecycle.
//!
//! Two connection layers, per design decision 3:
//! - **Layer 1 — probe & discovery** (owned here): one connection per
//!   enabled server, kept alive by a supervisor loop. It feeds the tool
//!   cache and health status; its state is what the UI reports.
//! - **Layer 2 — per inbound session** (owned by the caller): [`UpstreamManager::session`]
//!   opens a fresh upstream session lazily for one inbound MCP session and
//!   is dropped when the inbound session ends. All sessions share one
//!   pooled `reqwest::Client` (per manager), so sessions are cheap.
//!
//! Registry reads go through the [`ServerRepo`] trait — `fmcp-store` is a
//! dependent crate (it depends on `fmcp-mcp`), so it implements the trait
//! rather than the manager depending on the store.
//!
//! Tool-cache refresh: the layer-1 [`RelayClient`] gets a
//! `set_tool_changed` hook (see `connect`), so an upstream
//! `notifications/tools/list_changed` triggers a re-list + republish here.

pub mod backoff;
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use fmcp_core::error::FmcpError;
use fmcp_core::events::{EventLevel, EventSink, NewEvent, NoopSink};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::auth::OAuthFlow;
use crate::connect::{
    AuthSecrets, CallToolOutcome, Connector, RelayClient, UpstreamConnection, lock_recover,
};
use crate::error::UpstreamError;
use crate::types::{McpServerRecord, ServerStatus, ToolSnapshot};

pub use backoff::Backoff;

/// Default layer-1 health-ping cadence: a dead upstream is detected on
/// the next tick when its `ping` fails.
pub const DEFAULT_HEALTH_INTERVAL: Duration = Duration::from_secs(30);

/// How long a quiesced supervisor may take to exit after cancellation
/// before it is aborted (spec: 5 s; distinct from `reconnect_now`'s
/// 15 s ack budget).
const QUIESCE_BOUND: Duration = Duration::from_secs(5);

/// Registry reads the supervisor needs. `fmcp_store::McpServersRepo`
/// implements this (impl lives in `fmcp-store`).
pub trait ServerRepo: Send + Sync + 'static {
    /// Full record for one server.
    fn get(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<McpServerRecord>, FmcpError>> + Send;
    /// Full records for `ids`, keyed by id, in one round trip where the
    /// backend can (default: one `get` per id). An unknown id is simply
    /// absent from the map.
    fn get_many(
        &self,
        ids: &[String],
    ) -> impl Future<Output = Result<HashMap<String, McpServerRecord>, FmcpError>> + Send {
        async move {
            let mut out = HashMap::with_capacity(ids.len());
            for id in ids {
                if let Some(rec) = self.get(id).await? {
                    out.insert(id.clone(), rec);
                }
            }
            Ok(out)
        }
    }
    /// All enabled servers (boot set for [`UpstreamManager::start_all`]).
    /// Backends should exclude disabled rows in storage so their sealed
    /// secrets are never decrypted (D15).
    fn enabled(&self) -> impl Future<Output = Result<Vec<McpServerRecord>, FmcpError>> + Send;
    /// Decrypt the secrets for a record (api key value + custom headers).
    fn secrets(
        &self,
        rec: &McpServerRecord,
    ) -> impl Future<Output = Result<AuthSecrets, FmcpError>> + Send;
}

/// Registry change driving `apply_change`. REST handlers write the DB
/// first, then notify the supervisor — it re-reads the record itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Added,
    Updated,
    Removed,
    Enabled,
    Disabled,
}

#[derive(Debug)]
enum Command {
    ReconnectNow {
        reply: mpsc::Sender<Result<(), UpstreamError>>,
    },
}

struct ServerHandle {
    cmd_tx: mpsc::Sender<Command>,
    status_tx: watch::Sender<ServerStatus>,
    status_rx: watch::Receiver<ServerStatus>,
    ct: CancellationToken,
    /// Last time the supervisor task proved liveness (see
    /// [`SUPERVISOR_STALE_AFTER`]): bumped by a per-supervisor
    /// watchdog task so `status` can distinguish a live (if slow)
    /// loop from a dead/frozen one. The supervisor `JoinHandle` is
    /// retained in `task`, so a panicked/aborted task is observable
    /// here instead of silently freezing the last published status.
    last_seen: Arc<std::sync::Mutex<std::time::Instant>>,
    task: tokio::task::JoinHandle<()>,
}

impl ServerHandle {
    /// Status to report: the last published value while the
    /// supervisor is alive and ticking, `Failed` once its task has
    /// exited or it has been silent past [`SUPERVISOR_STALE_AFTER`].
    /// `Disabled`/`NeedsReauth` are intentional terminal parks of a
    /// live loop — they never go stale.
    fn effective_status(&self) -> ServerStatus {
        let current = self.status_rx.borrow().clone();
        if matches!(current, ServerStatus::Disabled | ServerStatus::NeedsReauth) {
            return current;
        }
        if self.task.is_finished() {
            return ServerStatus::Failed {
                last_error: "supervisor exited".into(),
            };
        }
        let stale = lock_recover(&self.last_seen).elapsed();
        if stale > SUPERVISOR_STALE_AFTER {
            return ServerStatus::Failed {
                last_error: "supervisor stale".into(),
            };
        }
        current
    }
}

pub struct UpstreamManager<R: ServerRepo> {
    repo: R,
    oauth: Arc<OAuthFlow>,
    http: reqwest::Client,
    servers: std::sync::Mutex<HashMap<String, ServerHandle>>,
    sessions: std::sync::Mutex<HashMap<String, HashMap<String, CancellationToken>>>,
    snapshots: Arc<std::sync::Mutex<HashMap<String, ToolSnapshot>>>,
    /// Monotonic per-server tools version, bumped on every snapshot
    /// publish (see `tools_stamp`).
    tool_versions: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// Pooled clients carrying a record's static auth headers, keyed by
    /// server id with a stamp that is a hash of the decrypted static
    /// secrets: two rotations inside the same `updated_at` second must
    /// still flip the stamp (updated_at has second precision), and a
    /// record touch that changes no secret must not rebuild the client.
    /// The `upstream_allow_cidrs` in effect when a client was built is
    /// baked into it; `with_upstream_allow_cidrs` must run before
    /// `start_all` (cached clients do not pick up a later allowlist).
    clients: std::sync::Mutex<HashMap<String, (u64, reqwest::Client)>>,
    /// Serializes `apply_change` mutations (teardown + respawn) so two
    /// concurrent changes can never double-spawn a supervisor.
    apply_lock: tokio::sync::Mutex<()>,
    /// Bound [`Self::teardown`] waits for a supervisor to exit before
    /// aborting it. `None` means [`QUIESCE_BOUND`]; the
    /// `test-fixtures` seam `set_teardown_bound` injects a shorter one.
    teardown_bound: std::sync::Mutex<Option<Duration>>,
    root_ct: CancellationToken,
    /// Lifecycle event sink (connect/disconnect/reconnect/needs_reauth/
    /// refresh-tools); defaults to [`NoopSink`] until wired to the store
    /// repo via [`UpstreamManager::with_event_sink`].
    event_sink: Arc<dyn EventSink>,
    /// Cadence of the layer-1 health ping that detects a dead upstream.
    health_interval: Duration,
    /// Per-server view stamp: hash of the record fields that shape the
    /// inbound tool view (`enabled`, `slug`, `updated_at`), refreshed
    /// whenever the manager (re)loads the record (spawn/apply). The
    /// inbound handler fingerprints from this stamp instead of reading
    /// the DB on every tool call. Absent = no supervisor/record loaded
    /// through this manager (stamp miss forces the slow path).
    view_stamps: std::sync::Mutex<HashMap<String, u64>>,
    /// SEC-01 connect-time SSRF allowlist (operator CIDRs exempt from the
    /// non-global rejection); threaded into every reqwest client this
    /// manager builds so DNS names resolving to private addresses are
    /// refused at dial time, not just at registration time.
    upstream_allow_cidrs: Vec<(std::net::IpAddr, u8)>,
    /// Managed STDIO runtime service; `host_only()` by default so
    /// tests/benches never download. Behind an RwLock so the state
    /// builder can inject the Config-derived service into an
    /// already-built manager (`set_runtime`) instead of silently
    /// bypassing config for injected managers. Clone the Arc out
    /// via `runtime()`; never hold the read lock across await.
    runtime: std::sync::RwLock<Arc<crate::connect::runtime::RuntimeService>>,
}

/// Build the pooled static client through the fail-closed SEC-01
/// seam ([`crate::connect::guarded_client`]): a platform store
/// failure retries the guarded builder without it, and a double
/// failure is an `Err`. Never an unguarded client.
fn static_client_checked(
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<reqwest::Client, String> {
    crate::connect::guarded_client(allow_cidrs)
}

impl<R: ServerRepo> UpstreamManager<R> {
    /// Fallible constructor: `Err` only when the guarded pooled
    /// client cannot build even without the platform TLS store.
    /// There is deliberately no panicking wrapper on this public
    /// API — tests/benches use `fmcp_mcp::fixture::test_support`.
    pub fn try_new(
        repo: R,
        _crypto: Arc<fmcp_core::crypto::Crypto>,
        oauth: Arc<OAuthFlow>,
    ) -> Result<Self, String> {
        Ok(Self {
            repo,
            oauth,
            http: static_client_checked(&[])?,
            servers: std::sync::Mutex::new(HashMap::new()),
            sessions: std::sync::Mutex::new(HashMap::new()),
            snapshots: Arc::new(std::sync::Mutex::new(HashMap::new())),
            tool_versions: Arc::new(std::sync::Mutex::new(HashMap::new())),
            clients: std::sync::Mutex::new(HashMap::new()),
            apply_lock: tokio::sync::Mutex::new(()),
            teardown_bound: std::sync::Mutex::new(None),
            root_ct: CancellationToken::new(),
            event_sink: Arc::new(NoopSink),
            health_interval: DEFAULT_HEALTH_INTERVAL,
            upstream_allow_cidrs: Vec::new(),
            runtime: std::sync::RwLock::new(Arc::new(
                crate::connect::runtime::RuntimeService::host_only(),
            )),
            view_stamps: std::sync::Mutex::new(HashMap::new()),
        })
    }

    /// The manager's root cancellation token: cancelling it stops
    /// every supervisor spawned through `apply_change` (boot-spawned
    /// supervisors share this root — see `fmcp-server::boot`). The
    /// binary's `serve` cancels it on shutdown signal so supervisor
    /// tasks and their stdio children terminate with the process
    /// instead of being SIGKILLed mid-write.
    pub fn root_token(&self) -> CancellationToken {
        self.root_ct.clone()
    }

    /// Current view stamp for `server_id`, if the manager has loaded its
    /// record (see `view_stamps`). Synchronous by design: the inbound
    /// hot path must not await the DB to decide a cache hit.
    pub fn view_stamp(&self, server_id: &str) -> Option<u64> {
        lock_recover(&self.view_stamps).get(server_id).copied()
    }

    /// Refresh the view stamp from a freshly loaded record.
    ///
    /// Hashes only the fields the inbound view actually reads
    /// (`enabled`, `slug`): `updated_at` is deliberately NOT hashed —
    /// an unrelated record write (e.g. a secret rotation, which the
    /// client cache stamps by secret content, not this stamp) must
    /// not force a full view rebuild on the hot path. Same-second
    /// renames still flip the stamp because `slug` is hashed directly.
    fn refresh_view_stamp(&self, rec: &McpServerRecord) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        rec.enabled.hash(&mut h);
        rec.slug.hash(&mut h);
        lock_recover(&self.view_stamps).insert(rec.id.clone(), h.finish());
    }

    /// Monotonic tools version for `server_id`: bumped on every snapshot
    /// publish, removed with the snapshot. The inbound handler only
    /// needs this to fingerprint — tools are cloned only on a cache
    /// miss. A counter (not the `fetched_at` string) so two publishes
    /// inside the same timestamp second still flip the fingerprint
    /// (/ship R1).
    pub fn tools_stamp(&self, server_id: &str) -> Option<u64> {
        lock_recover(&self.tool_versions).get(server_id).copied()
    }

    /// Test-only: simulate a snapshot publish landing (bumps the tools
    /// version exactly like `publish_to` does) without a supervisor.
    #[cfg(test)]
    pub(crate) fn bump_tools_version_for_test(&self, server_id: &str) {
        let mut guard = lock_recover(&self.tool_versions);
        let v = guard.entry(server_id.to_owned()).or_insert(0);
        *v += 1;
    }

    /// Set the SEC-01 upstream CIDR allowlist used by every client this
    /// manager builds (pooled, per-record, and OAuth). Must be called
    /// before `start_all`/`session` so pooled clients pick it up.
    /// The SEC-01 CIDR allowlist this manager was wired with.
    pub fn upstream_allow_cidrs(&self) -> &[(std::net::IpAddr, u8)] {
        &self.upstream_allow_cidrs
    }

    /// Fallible allowlist wiring: on `Err` the
    /// manager is consumed and the caller must not proceed —
    /// continuing without the SSRF guard is never an option.
    pub fn try_with_upstream_allow_cidrs(
        mut self,
        allow_cidrs: Vec<(std::net::IpAddr, u8)>,
    ) -> Result<Self, String> {
        self.http = static_client_checked(&allow_cidrs)?;
        self.upstream_allow_cidrs = allow_cidrs;
        Ok(self)
    }

    /// Wire the lifecycle event sink (production: the store events repo).
    /// Must be called before `start_all`/`apply_change` spawn supervisors.
    pub fn with_event_sink(mut self, sink: Arc<dyn EventSink>) -> Self {
        self.event_sink = sink;
        self
    }

    /// Override the layer-1 health-ping cadence (default
    /// [`DEFAULT_HEALTH_INTERVAL`]). Must be called before `start_all`.
    pub fn with_health_interval(mut self, interval: Duration) -> Self {
        self.health_interval = interval;
        self
    }

    /// Install the managed STDIO runtime service. Must be called before
    /// `start_all`/`session`; supervisors spawned earlier keep the old one.
    pub fn with_runtime(self, rt: crate::connect::runtime::RuntimeService) -> Self {
        self.set_runtime(rt);
        self
    }

    /// Replace the managed STDIO runtime service in place. The state
    /// builder calls this on an injected manager so Config-derived
    /// runtime settings are never silently bypassed. Supervisors
    /// already spawned keep the service they captured at spawn time.
    pub fn set_runtime(&self, rt: crate::connect::runtime::RuntimeService) {
        *self.runtime.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(rt);
    }

    /// Clone out the current managed-runtime service (probe/connect
    /// paths, Task 6). Never hold the read lock across an await point.
    pub fn runtime(&self) -> Arc<crate::connect::runtime::RuntimeService> {
        self.runtime
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Pooled client carrying this record's static auth headers (api key +
    /// custom headers). Falls back to the bare pooled client when the record
    /// has no static secrets. OAuth records are excluded: their bearer token
    /// rotates, so [`connect_with_oauth`] builds a client per connect.
    fn client_for_static(
        &self,
        rec: &McpServerRecord,
        secrets: &AuthSecrets,
    ) -> Result<reqwest::Client, UpstreamError> {
        use crate::types::AuthMode;
        if matches!(
            rec.auth_mode,
            AuthMode::OAuth2Code | AuthMode::OAuth2ClientCredentials
        ) || (secrets.api_key.is_none() && secrets.headers.is_empty())
        {
            return Ok(self.http.clone());
        }
        // Stamp = hash of the decrypted static secrets actually baked
        // into the client, NOT `rec.updated_at`: that timestamp has
        // second precision, so two secret rotations within one second
        // would silently keep serving the stale api-key/headers client
        // until an unrelated change landed. The hash is in-memory only
        // (never persisted, never logged).
        let stamp = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            secrets.api_key.hash(&mut h);
            for (k, v) in &secrets.headers {
                k.hash(&mut h);
                v.hash(&mut h);
            }
            h.finish()
        };
        let mut cache = lock_recover(&self.clients);
        if let Some((cached_stamp, client)) = cache.get(&rec.id)
            && cached_stamp == &stamp
        {
            return Ok(client.clone());
        }
        let client =
            crate::connect::build_reqwest_client(rec, secrets, &self.upstream_allow_cidrs)?;
        cache.insert(rec.id.clone(), (stamp, client.clone()));
        Ok(client)
    }

    /// Spawn one layer-1 supervisor per enabled server.
    pub async fn start_all(&self, ct: CancellationToken) {
        let servers = match self.repo.enabled().await {
            Ok(list) => list,
            Err(e) => {
                tracing::error!(error = %e, "supervisor: loading enabled servers failed");
                return;
            }
        };
        for rec in servers {
            let server_id = rec.id.clone();
            let secrets = match self.repo.secrets(&rec).await {
                Ok(secrets) => secrets,
                Err(e) => {
                    tracing::error!(server_id = %server_id, error = %e, "supervisor spawn failed");
                    continue;
                }
            };
            if let Err(e) = self.spawn_supervisor_with(rec, secrets, ct.clone()).await {
                tracing::error!(server_id = %server_id, error = %e, "supervisor spawn failed");
            }
        }
    }

    async fn load_record(&self, server_id: &str) -> Result<McpServerRecord, FmcpError> {
        self.repo
            .get(server_id)
            .await?
            .ok_or_else(|| FmcpError::NotFound(format!("mcp server {server_id}")))
    }

    /// Full records for the inbound handler (slug needed for exposed
    /// names), one read for the whole set: an unknown id is absent from
    /// the map, `Err(..)` is a DB failure the caller MUST surface (never
    /// silently degrade to "unknown").
    pub async fn record_results(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, McpServerRecord>, FmcpError> {
        self.repo.get_many(ids).await
    }

    /// Forget every layer-2 session registered under `inbound_id`
    /// (called when an inbound session ends, so the session table cannot
    /// leak tokens for dead inbound sessions).
    pub async fn deregister_session(&self, inbound_id: &str) {
        self.deregister_session_sync(inbound_id);
    }

    /// The synchronous body of [`Self::deregister_session`]: inbound
    /// session ends are signalled from a `Drop`, which cannot await.
    pub fn deregister_session_sync(&self, inbound_id: &str) {
        let tokens: Vec<CancellationToken> = {
            let mut guard = lock_recover(&self.sessions);
            let mut out = Vec::new();
            for map in guard.values_mut() {
                if let Some(token) = map.remove(inbound_id) {
                    out.push(token);
                }
            }
            guard.retain(|_, map| !map.is_empty());
            out
        };
        for token in tokens {
            token.cancel();
        }
    }

    /// One server's observable runtime state for the verify harness:
    /// registered layer-2 sessions and whether the stdio home exists.
    #[cfg(feature = "test-fixtures")]
    pub fn debug_server_state(&self, server_id: &str) -> (usize, bool) {
        let sessions = lock_recover(&self.sessions)
            .get(server_id)
            .map_or(0, HashMap::len);
        let stdio_home = self
            .runtime()
            .per_server_home(server_id)
            .is_some_and(|home| home.is_dir());
        (sessions, stdio_home)
    }

    /// Size of the pooled static-auth client cache.
    #[cfg(feature = "test-fixtures")]
    pub fn debug_client_count(&self) -> usize {
        lock_recover(&self.clients).len()
    }

    /// Registered layer-2 session tokens for one server.
    #[cfg(feature = "test-fixtures")]
    pub fn debug_session_count(&self, server_id: &str) -> usize {
        lock_recover(&self.sessions)
            .get(server_id)
            .map_or(0, HashMap::len)
    }

    /// Spawn the supervisor for a record the caller already read (and
    /// whose secrets it already decrypted): boot and every registry
    /// change cost one record read, not two.
    async fn spawn_supervisor_with(
        &self,
        fresh: McpServerRecord,
        secrets: AuthSecrets,
        ct: CancellationToken,
    ) -> Result<(), FmcpError> {
        self.refresh_view_stamp(&fresh);
        if !fresh.enabled {
            return Ok(());
        }
        // All fallible preparation happens BEFORE the handle is inserted:
        // a failed client build must not leave an orphan `ServerHandle`
        // with no supervisor behind it.
        let client = self.client_for_static(&fresh, &secrets)?;
        let snapshots = self.snapshots.clone();
        let tool_versions = self.tool_versions.clone();
        let (status_tx, status_rx) = watch::channel(ServerStatus::Connecting);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let (refresh_tx, refresh_rx) = mpsc::channel::<()>(4);
        // Liveness: the supervisor's JoinHandle is retained (a dropped
        // handle made a panicked/aborted task invisible — status froze
        // at its last published value forever) and a watchdog task
        // bumps `last_seen` every health interval so `effective_status`
        // can report `Failed` for a dead or frozen loop instead of
        // lying with the stale value. The watchdog exits on teardown
        // (token cancel) or when the supervisor drops `status_tx`.
        let last_seen = Arc::new(std::sync::Mutex::new(std::time::Instant::now()));
        let supervisor_ct = ct.child_token();
        let server_id = fresh.id.clone();
        let task = tokio::spawn(supervisor_loop(
            fresh,
            secrets,
            self.oauth.clone(),
            client,
            SupervisorArgs {
                snapshots,
                tool_versions,
                status_tx: status_tx.clone(),
                cmd_rx,
                refresh_tx,
                refresh_rx,
                event_sink: self.event_sink.clone(),
                health_interval: self.health_interval,
                upstream_allow_cidrs: self.upstream_allow_cidrs.clone(),
                runtime: self.runtime(),
            },
            supervisor_ct.clone(),
        ));
        {
            // The watchdog must NOT keep bumping `last_seen` after the
            // supervisor task ends (panic/abort/teardown): that would
            // mask exactly the frozen/dead case it exists to detect.
            // It stops on token cancel (teardown) or when the status
            // channel closes (the loop returned/panicked and dropped
            // its sender clones; the handle's clone keeps `changed()`
            // from erroring spuriously only while the handle lives —
            // handles are replaced atomically on respawn, so a stale
            // watchdog exits with the old loop).
            let watchdog_seen = last_seen.clone();
            let watchdog_ct = supervisor_ct.clone();
            let mut watchdog_rx = status_rx.clone();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(5));
                loop {
                    tokio::select! {
                        _ = watchdog_ct.cancelled() => break,
                        _ = tick.tick() => {
                            *lock_recover(&watchdog_seen) = std::time::Instant::now();
                        }
                        changed = watchdog_rx.changed() => {
                            if changed.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
        lock_recover(&self.servers).insert(
            server_id,
            ServerHandle {
                cmd_tx,
                status_tx,
                status_rx,
                ct: supervisor_ct,
                last_seen,
                task,
            },
        );
        Ok(())
    }

    /// Registry change hook: idempotent, re-reads the DB.
    pub async fn apply_change(&self, server_id: &str, action: Change) -> Result<(), FmcpError> {
        // Held across remove/teardown/spawn so concurrent changes for
        // this manager serialize and can never double-spawn.
        let _apply_guard = self.apply_lock.lock().await;
        // Invalidate the view fingerprint FIRST (/ship R1): until the
        // fresh record is reloaded below, the inbound cache must not
        // serve a view keyed to the pre-change record. Removed and
        // Disabled take the same teardown path (status flip + handle
        // removal + stamp/snapshot/version purge) so a disabled server
        // can never linger as a stale cached view (/ship R3).
        lock_recover(&self.view_stamps).remove(server_id);
        match action {
            Change::Removed => {
                self.teardown(server_id).await;
                // The record is gone for good: reclaim the managed stdio
                // home (HOME/TMPDIR caches and credentials) it owned. A
                // disabled server keeps its home, since re-enabling must
                // reuse the same caches. Off the async worker: the tree
                // can hold thousands of entries.
                let runtime = self.runtime();
                let id = server_id.to_owned();
                let swept =
                    tokio::task::spawn_blocking(move || runtime.remove_server_home(&id)).await;
                if let Err(e) = swept {
                    tracing::warn!(server_id, error = %e, "stdio home reclaim task failed");
                }
                return Ok(());
            }
            Change::Disabled => {
                self.teardown(server_id).await;
                return Ok(());
            }
            _ => {}
        }
        let rec = self
            .repo
            .get(server_id)
            .await?
            .ok_or_else(|| FmcpError::NotFound(format!("mcp server {server_id}")))?;
        if !rec.enabled {
            {
                let guard = lock_recover(&self.servers);
                if let Some(h) = guard.get(server_id) {
                    let _ = h.status_tx.send(ServerStatus::Disabled);
                }
            }
            self.teardown(server_id).await;
            return Ok(());
        }
        let old = lock_recover(&self.servers).remove(server_id);
        if let Some(old) = old {
            old.ct.cancel();
        }
        self.close_sessions(server_id).await;
        let secrets = self.repo.secrets(&rec).await?;
        self.spawn_supervisor_with(rec, secrets, self.root_ct.clone())
            .await
    }

    /// Ask the live supervisor for `server_id` to reconnect and wait
    /// for its acknowledgement, bounded. `Ok(())` means the command was
    /// accepted (the supervisor has published a status by then), not
    /// that the next connect attempt succeeded. Used after a credential
    /// change so the endpoint answers with an observed status instead
    /// of the spawn-time `Connecting`.
    pub async fn ack_reconnect(
        &self,
        server_id: &str,
        ack_timeout: Duration,
    ) -> Result<(), UpstreamError> {
        self.reconnect_now_with_timeout(server_id, ack_timeout)
            .await
    }

    /// Stop one upstream without respawning it: remove its handle,
    /// cancel the supervisor, await its exit (bounded), abort on
    /// timeout, then close layer-2 sessions. A second call is a no-op.
    /// The bound keeps a supervisor stuck in a download from holding
    /// an HTTP request; tests inject a shorter one.
    #[cfg(feature = "test-fixtures")]
    pub async fn quiesce_with_timeout(&self, server_id: &str, bound: Duration) {
        self.quiesce_bounded(server_id, bound).await;
    }

    /// Registry-change bound for [`Self::teardown`], injectable so a
    /// test can prove the disable/remove path aborts a supervisor that
    /// ignores cancellation without waiting out the production bound.
    #[cfg(feature = "test-fixtures")]
    pub fn set_teardown_bound(&self, bound: Duration) {
        *lock_recover(&self.teardown_bound) = Some(bound);
    }

    pub async fn quiesce(&self, server_id: &str) {
        self.quiesce_bounded(server_id, QUIESCE_BOUND).await;
    }

    async fn quiesce_bounded(&self, server_id: &str, bound: Duration) {
        let old = lock_recover(&self.servers).remove(server_id);
        if let Some(h) = old {
            h.ct.cancel();
            // Timeout consumes the JoinHandle, and dropping it only
            // detaches the task; abort through a handle taken first.
            let abort = h.task.abort_handle();
            if tokio::time::timeout(bound, h.task).await.is_err() {
                abort.abort();
                tracing::warn!(server_id = %server_id, "supervisor ignored cancel; aborted at bound");
            }
        }
        self.close_sessions(server_id).await;
    }

    /// Disable/remove path: quiesce the supervisor under the same bound
    /// `quiesce` uses (cancel, wait, abort), then purge. Routing through
    /// `quiesce_bounded` is what keeps a supervisor that ignores its
    /// cancellation token from surviving its server; the old body only
    /// cancelled and walked away.
    async fn teardown(&self, server_id: &str) {
        lock_recover(&self.view_stamps).remove(server_id);
        let bound = lock_recover(&self.teardown_bound).unwrap_or(QUIESCE_BOUND);
        self.quiesce_bounded(server_id, bound).await;
        self.purge_server(server_id);
    }

    /// Drop every per-server cache entry: the view fingerprint, the
    /// tool snapshot, its version and the pooled client that carries
    /// the record's decrypted static secrets. One home for the purge so
    /// a new per-server cache cannot be added without landing here.
    fn purge_server(&self, server_id: &str) {
        lock_recover(&self.view_stamps).remove(server_id);
        lock_recover(&self.snapshots).remove(server_id);
        lock_recover(&self.tool_versions).remove(server_id);
        lock_recover(&self.clients).remove(server_id);
    }

    /// Close every layer-2 session for one server (Updated/Removed/Disabled).
    async fn close_sessions(&self, server_id: &str) {
        let tokens: Vec<CancellationToken> = {
            let mut guard = lock_recover(&self.sessions);
            match guard.remove(server_id) {
                Some(map) => map.into_values().collect(),
                None => Vec::new(),
            }
        };
        for token in tokens {
            token.cancel();
        }
    }

    pub fn status(&self, server_id: &str) -> Option<ServerStatus> {
        let guard = lock_recover(&self.servers);
        let h = guard.get(server_id)?;
        Some(h.effective_status())
    }

    /// Fingerprint-ready status stamp hashed under the lock, without
    /// cloning the full `ServerStatus` (incl. `since`/`last_error`
    /// strings) on the inbound hot path. Mirrors the handler's
    /// `status_stamp` discriminants exactly: None=0, Disabled=1,
    /// Connecting=2, Connected{tools}=3+tools, Reconnecting{attempt}
    /// =4+attempt, NeedsReauth=5, Failed=6.
    pub fn status_stamp(&self, server_id: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let guard = lock_recover(&self.servers);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match guard.get(server_id).map(|h| h.status_rx.borrow()) {
            None => 0u8.hash(&mut h),
            Some(s) => match &*s {
                ServerStatus::Disabled => 1u8.hash(&mut h),
                ServerStatus::Connecting => 2u8.hash(&mut h),
                ServerStatus::Connected { tools, .. } => {
                    3u8.hash(&mut h);
                    tools.hash(&mut h);
                }
                ServerStatus::Reconnecting { attempt, .. } => {
                    4u8.hash(&mut h);
                    attempt.hash(&mut h);
                }
                ServerStatus::NeedsReauth => 5u8.hash(&mut h),
                ServerStatus::Failed { .. } => 6u8.hash(&mut h),
            },
        }
        h.finish()
    }

    pub fn statuses(&self) -> Vec<(String, ServerStatus)> {
        let guard = lock_recover(&self.servers);
        guard
            .iter()
            .map(|(id, h)| (id.clone(), h.effective_status()))
            .collect()
    }

    /// Layer-1 tool cache. `stale=true` while the server is not Connected.
    pub fn tools(&self, server_id: &str) -> Option<ToolSnapshot> {
        let snap = lock_recover(&self.snapshots).get(server_id)?.clone();
        let connected = matches!(self.status(server_id), Some(ServerStatus::Connected { .. }));
        Some(ToolSnapshot {
            stale: !connected,
            ..snap
        })
    }

    /// Layer-2: a fresh upstream session for one inbound session.
    /// `inbound_id` keys the session table so `Updated`/`Removed` can
    /// close every open session for a server.
    pub async fn session(
        &self,
        inbound_id: &str,
        server_id: &str,
        relay: RelayClient,
    ) -> Result<UpstreamConnection, UpstreamError> {
        let rec = self.load_record(server_id).await.map_err(upstream_of)?;
        if !rec.enabled {
            return Err(UpstreamError::Unavailable("server disabled".into()));
        }
        let secrets = self
            .repo
            .secrets(&rec)
            .await
            .map_err(|e| UpstreamError::Config(e.to_string()))?;
        let client = self
            .client_for_static(&rec, &secrets)
            .map_err(|e| UpstreamError::Config(e.to_string()))?;
        // The registered token IS the connection token (a child of
        // the supervisor's token is not reachable from here, so the
        // session registers the very token the transport was served
        // with): `deregister_session`/`close_sessions` cancelling it
        // now really tears the session down.
        let session_ct = CancellationToken::new();
        let conn = connect_with_oauth(ConnectOauthArgs {
            rec: &rec,
            secrets: &secrets,
            oauth: &self.oauth,
            relay,
            shared_client: client,
            allow_cidrs: &self.upstream_allow_cidrs,
            ct: session_ct.clone(),
            runtime: Some(&self.runtime()),
        })
        .await?;
        lock_recover(&self.sessions)
            .entry(server_id.to_string())
            .or_default()
            .insert(inbound_id.to_string(), session_ct);
        Ok(conn)
    }

    /// UI "Test connection" probe: fresh session, one call, hard timeout.
    ///
    /// The 450 ms budget covers the *whole* probe — connect included.
    /// Threading the deadline as a cancellation token (not a timeout
    /// around only `call_tool`) is what bounds a first-connect STDIO
    /// managed download: the runtime install observes `ct` at every
    /// wait point (lock, permit, fetch) and aborts as Transient
    /// instead of holding the HTTP request open for the full fetch
    /// timeout. A spawn already in flight when the deadline fires is
    /// torn down via the same token the connection owns.
    pub async fn call_probe(
        &self,
        server_id: &str,
        tool: &str,
        args: Option<serde_json::Map<String, serde_json::Value>>,
    ) -> Result<CallToolOutcome, UpstreamError> {
        // The 450 ms budget covers the WHOLE probe, record loads
        // included: the clock and the cancellation token start
        // BEFORE any await, so a wedged DB cannot hang "Test
        // connection" indefinitely. Load timeouts surface as
        // Unavailable (back off), never as misleading detail.
        let timeout = Duration::from_millis(450);
        let ct = CancellationToken::new();
        let loads = async {
            let rec = self.load_record(server_id).await.map_err(upstream_of)?;
            if !rec.enabled {
                return Err(UpstreamError::Unavailable("server disabled".into()));
            }
            let secrets = self
                .repo
                .secrets(&rec)
                .await
                .map_err(|e| UpstreamError::Config(e.to_string()))?;
            Ok((rec, secrets))
        };
        let probe = async {
            let (rec, secrets) = loads.await?;
            let conn = connect_with_oauth(ConnectOauthArgs {
                rec: &rec,
                secrets: &secrets,
                oauth: &self.oauth,
                relay: RelayClient::new(),
                shared_client: self
                    .client_for_static(&rec, &secrets)
                    .map_err(|e| UpstreamError::Config(e.to_string()))?,
                allow_cidrs: &self.upstream_allow_cidrs,
                ct: ct.clone(),
                runtime: Some(&self.runtime()),
            })
            .await?;
            let outcome = conn.call_tool(tool, args).await;
            conn.close().await;
            outcome
        };
        // `select!` against the deadline instead of an outer
        // `tokio::time::timeout`: a timeout DROPS the probe future
        // at the deadline, detaching the in-flight spawn/install
        // the token exists to tear down (install guards live in a
        // blocking task that outlives a dropped caller). `select!` on
        // `&mut probe` leaves the future alive: the timeout arm
        // fires `ct.cancel()` first, then keeps awaiting the SAME
        // future through a bounded grace so the token — not our
        // drop — tears the probe down. Only a wedged await that
        // ignores ct entirely exhausts the grace and is dropped.
        //
        // The deadline is the `select!` arm's own sleep, NOT a
        // spawned timer task: a spawned timer must be aborted on the
        // success path (or it outlives the probe and cancels a token
        // its caller already dropped), and that abort was unobservable
        // in every test. No task, no orphan, nothing to abort.
        let mut probe: std::pin::Pin<
            Box<dyn Future<Output = Result<CallToolOutcome, UpstreamError>> + Send + '_>,
        > = Box::pin(probe);
        tokio::select! {
            biased;
            outcome = &mut probe => outcome,
            _ = tokio::time::sleep(timeout) => {
                ct.cancel();
                match tokio::time::timeout(Duration::from_secs(1), &mut probe).await {
                    Ok(outcome) => outcome,
                    Err(_) => {
                        // The probe ignored `ct` through the whole
                        // grace: dropping it here can detach a
                        // blocking install guard (ship #6 residual).
                        // Make the residual observable instead of
                        // silent.
                        tracing::warn!(
                            timeout_ms = timeout.as_millis() as u64,
                            "probe ignored cancellation through grace; dropped wedged probe future"
                        );
                        Err(UpstreamError::Unavailable("probe timed out".into()))
                    }
                }
            }
        }
    }

    /// Force an immediate reconnect attempt.
    pub async fn reconnect_now(&self, server_id: &str) -> Result<(), UpstreamError> {
        self.reconnect_now_with_timeout(server_id, Duration::from_secs(15))
            .await
    }

    /// [`Self::reconnect_now`] with an explicit acknowledgement
    /// bound (test seam): production callers use the 15 s default.
    pub async fn reconnect_now_with_timeout(
        &self,
        server_id: &str,
        ack_timeout: Duration,
    ) -> Result<(), UpstreamError> {
        let (reply_tx, mut reply_rx) = mpsc::channel(1);
        let cmd_tx = {
            let guard = lock_recover(&self.servers);
            guard.get(server_id).map(|h| h.cmd_tx.clone())
        };
        let Some(cmd_tx) = cmd_tx else {
            return Err(UpstreamError::Unavailable(
                "no supervisor for server".into(),
            ));
        };
        // Bound the SEND too, with the same ack budget: a supervisor
        // stuck in connect/download never drains `cmd_rx`, so once
        // the channel (capacity 8) fills, an unbounded `send` hangs
        // the handler before the reply bound below ever starts.
        let sent = tokio::time::timeout(
            ack_timeout,
            cmd_tx.send(Command::ReconnectNow { reply: reply_tx }),
        )
        .await;
        match sent {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                return Err(UpstreamError::Unavailable("supervisor stopped".into()));
            }
            Err(_) => {
                return Err(UpstreamError::Unavailable(
                    "reconnect command queue full; supervisor busy".into(),
                ));
            }
        }
        // Bounded wait: the supervisor replies from its watch loop
        // after a successful reconnect, from `park()` immediately
        // when parked, or when a backoff sleep is cut short. Without
        // this bound a request could hang on a supervisor stuck in
        // a minutes-long first-connect download. 15 s comfortably
        // exceeds a healthy reconnect's command acknowledgement
        // while keeping HTTP handlers responsive; the supervisor
        // still reconnects in the background either way.
        match tokio::time::timeout(ack_timeout, reply_rx.recv()).await {
            Ok(Some(result)) => result,
            Ok(None) => Err(UpstreamError::Unavailable("supervisor stopped".into())),
            Err(_) => Err(UpstreamError::Unavailable(
                "reconnect acknowledgement timed out".into(),
            )),
        }
    }
}

fn upstream_of(e: FmcpError) -> UpstreamError {
    // Unknown server AND transient store failures are both "unavailable"
    // from the client's seat (retryable); `Config` is reserved for real
    // operator misconfiguration (bad URL, missing base), which is raised
    // as `UpstreamError::Config` at its own sites.
    match e {
        FmcpError::NotFound(m) => UpstreamError::Unavailable(m),
        other => UpstreamError::Unavailable(other.to_string()),
    }
}

/// Connect a record, injecting OAuth bearer tokens when the record is
/// OAuth2. The shared pooled client keeps layer-2 sessions cheap.
///
/// `ct` is the connection's cancellation token: the supervisor passes
/// a child of its own token, layer-2 sessions pass the token their
/// caller registered for teardown. A fresh standalone token here
/// (the old behaviour) meant `UpstreamConnection::close` cancelled
/// nothing (the rmcp serve loop kept its own token alive) and
/// `apply_change` teardown could not reach the connection — child
/// processes and transports leaked past every reconnect, piling up
/// until the host OOM-killed the whole FMCP process.
struct ConnectOauthArgs<'a> {
    rec: &'a McpServerRecord,
    secrets: &'a AuthSecrets,
    oauth: &'a OAuthFlow,
    relay: RelayClient,
    shared_client: reqwest::Client,
    allow_cidrs: &'a [(std::net::IpAddr, u8)],
    ct: CancellationToken,
    runtime: Option<&'a crate::connect::runtime::RuntimeService>,
}

async fn connect_with_oauth(
    args: ConnectOauthArgs<'_>,
) -> Result<UpstreamConnection, UpstreamError> {
    let ConnectOauthArgs {
        rec,
        secrets,
        oauth,
        relay,
        shared_client,
        allow_cidrs,
        ct,
        runtime,
    } = args;
    match rec.auth_mode {
        crate::types::AuthMode::OAuth2ClientCredentials | crate::types::AuthMode::OAuth2Code => {
            // OAuth records must NOT reuse the shared pooled client: it
            // carries no per-connect bearer header, so the injected
            // Authorization secret would silently never reach the wire.
            // `None` makes the connector build a client from `secrets`.
            let attempt = |token: String| {
                let mut secrets = secrets.clone();
                // Overwrite, never `or_insert_with`: a stale Authorization
                // header already present in the record's static secrets
                // would otherwise swallow the fresh bearer and make the
                // 401 refresh+retry a no-op presenting the rejected token.
                secrets
                    .headers
                    .insert("Authorization".to_string(), format!("Bearer {token}"));
                secrets
            };
            let token = oauth.get_valid_token_ct(rec, &ct).await?;
            match Connector::connect_with(
                rec,
                &attempt(token),
                ct.clone(),
                relay.clone(),
                None,
                allow_cidrs,
                runtime,
            )
            .await
            {
                Ok(conn) => Ok(conn),
                Err(UpstreamError::AuthRequired(_)) => {
                    // Stale-but-unexpired token: `get_valid_token` only
                    // refreshes on expiry, so a upstream 401 here means
                    // the stored token was revoked/rotated elsewhere.
                    // Refresh exactly once and retry exactly once; a
                    // failed refresh surfaces as AuthRequired (park in
                    // NeedsReauth), a failed retry surfaces as-is.
                    let fresh = oauth.refresh_ct(rec, &ct).await?;
                    Connector::connect_with(
                        rec,
                        &attempt(fresh),
                        ct.clone(),
                        relay,
                        None,
                        allow_cidrs,
                        runtime,
                    )
                    .await
                }
                Err(e) => Err(e),
            }
        }
        _ => {
            Connector::connect_with(
                rec,
                secrets,
                ct,
                relay,
                Some(shared_client),
                allow_cidrs,
                runtime,
            )
            .await
        }
    }
}

/// Emit one lifecycle event. Sink failures are logged, never propagated:
/// the event log must not take down supervision. `detail` carries only
/// stable client codes (see `UpstreamError::client_code`).
///
/// The append is hard-bounded (5 s): the production sink writes SQLite,
/// and a wedged store (locked DB, hung pool acquisition) must never
/// stall the supervisor loop on a cosmetic event — an unbounded await
/// here froze the loop inside `select!` so the health ping, reconnect
/// commands, and cancellation were all starved behind event writes.
async fn emit(
    sink: &Arc<dyn EventSink>,
    level: EventLevel,
    server_id: &str,
    message: &str,
    detail: Option<String>,
) {
    let event = NewEvent::lifecycle(
        level,
        Some(server_id.to_owned()),
        message.to_owned(),
        detail,
    );
    match tokio::time::timeout(Duration::from_secs(5), sink.append(event)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            tracing::warn!(server_id, error = %e, "event sink append failed");
        }
        Err(_) => {
            tracing::warn!(server_id, "event sink append timed out; dropping event");
        }
    }
}

/// How long a supervisor task may stay silent before `status` reports
/// it as `Failed` instead of the last value it managed to publish.
/// The loop publishes at least every health interval (30 s by default)
/// plus on every transition, so 3× the interval bounds detection
/// without flapping on a slow-but-live loop.
const SUPERVISOR_STALE_AFTER: Duration = Duration::from_secs(90);

/// Layer-1 supervisor loop: connect → discover → publish → watch.
///
/// Waits on (a) cancellation, (b) health ping every 30 s, (c)
/// `tools/list_changed` refresh signals, (d) a ReconnectNow command.
/// Transient failures flip to `Reconnecting` and retry on the backoff
/// schedule; `AuthRequired` parks in `NeedsReauth` and `Config` parks in
/// `Failed` until a reconnect command (either never heals by waiting).
struct SupervisorArgs {
    snapshots: Arc<std::sync::Mutex<HashMap<String, ToolSnapshot>>>,
    tool_versions: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    status_tx: watch::Sender<ServerStatus>,
    cmd_rx: mpsc::Receiver<Command>,
    refresh_tx: mpsc::Sender<()>,
    refresh_rx: mpsc::Receiver<()>,
    event_sink: Arc<dyn EventSink>,
    health_interval: Duration,
    upstream_allow_cidrs: Vec<(std::net::IpAddr, u8)>,
    runtime: Arc<crate::connect::runtime::RuntimeService>,
}

async fn supervisor_loop(
    rec: McpServerRecord,
    secrets: AuthSecrets,
    oauth: Arc<OAuthFlow>,
    http: reqwest::Client,
    args: SupervisorArgs,
    ct: CancellationToken,
) {
    let SupervisorArgs {
        snapshots,
        tool_versions,
        status_tx,
        mut cmd_rx,
        refresh_tx,
        mut refresh_rx,
        event_sink,
        health_interval,
        upstream_allow_cidrs,
        runtime,
    } = args;
    let backoff = Backoff::default_policy();
    let mut attempt: u32 = 0;

    loop {
        if ct.is_cancelled() {
            return;
        }
        status_tx.send_replace(ServerStatus::Connecting);
        let conn = match connect_with_oauth(ConnectOauthArgs {
            rec: &rec,
            secrets: &secrets,
            oauth: &oauth,
            relay: layer1_relay(&refresh_tx),
            shared_client: http.clone(),
            allow_cidrs: &upstream_allow_cidrs,
            ct: ct.child_token(),
            runtime: Some(&runtime),
        })
        .await
        {
            Ok(c) => c,
            Err(UpstreamError::AuthRequired(d)) => {
                tracing::warn!(server_id = %rec.id, detail = %d, "upstream needs reauth");
                emit(
                    &event_sink,
                    EventLevel::Warn,
                    &rec.id,
                    "upstream needs reauth",
                    None,
                )
                .await;
                status_tx.send_replace(ServerStatus::NeedsReauth);
                match park(&mut cmd_rx, &ct).await {
                    Park::Cancelled => return,
                    Park::Command => continue,
                }
            }
            Err(UpstreamError::Config(d)) => {
                // A configuration error (missing binary, unresolvable
                // command, runtime fetch refused) never heals by waiting:
                // park as Failed until an operator command wakes the loop,
                // exactly like the NeedsReauth arm. Raw detail goes to
                // tracing only; status/event carry the stable code.
                tracing::warn!(server_id = %rec.id, code = "upstream_config_error", detail = %d, "connect failed, parking as config error");
                emit(
                    &event_sink,
                    EventLevel::Warn,
                    &rec.id,
                    "connect failed, configuration error",
                    Some("upstream_config_error".to_string()),
                )
                .await;
                status_tx.send_replace(ServerStatus::Failed {
                    last_error: "upstream_config_error".into(),
                });
                match park(&mut cmd_rx, &ct).await {
                    Park::Cancelled => return,
                    Park::Command => continue,
                }
            }
            Err(e) => {
                let delay = backoff.next(attempt);
                attempt = attempt.saturating_add(1);
                tracing::warn!(server_id = %rec.id, delay_ms = delay.as_millis() as u64,
                               code = %e.client_code(), detail = %e.detail(), "connect failed, backing off");
                emit(
                    &event_sink,
                    EventLevel::Warn,
                    &rec.id,
                    "connect failed, reconnecting",
                    Some(e.client_code().to_string()),
                )
                .await;
                status_tx.send_replace(ServerStatus::Reconnecting {
                    attempt,
                    last_error: e.client_code().to_string(),
                });
                if sleep_backoff_or_reconnect(delay, &mut cmd_rx, &ct).await {
                    return;
                }
                continue;
            }
        };

        // Connected: discover tools and publish the snapshot.
        match conn.list_tools().await {
            Ok(tools) => {
                attempt = 0;
                let tool_count = tools.len();
                status_tx.send_replace(ServerStatus::Connected {
                    tools: tool_count,
                    since: fmcp_core::datetime::now_rfc3339(),
                });
                publish_to(&snapshots, &tool_versions, &rec.id, tools);
                emit(
                    &event_sink,
                    EventLevel::Info,
                    &rec.id,
                    "connected",
                    Some(format!("{tool_count} tools")),
                )
                .await;
            }
            Err(e) => {
                conn.close().await;
                attempt = attempt.saturating_add(1);
                tracing::warn!(server_id = %rec.id, code = %e.client_code(), detail = %e.detail(), "tool discovery failed, reconnecting");
                emit(
                    &event_sink,
                    EventLevel::Warn,
                    &rec.id,
                    "tool discovery failed, reconnecting",
                    Some(e.client_code().to_string()),
                )
                .await;
                status_tx.send_replace(ServerStatus::Reconnecting {
                    attempt,
                    last_error: e.client_code().to_string(),
                });
                if sleep_backoff_or_reconnect(backoff.next(attempt), &mut cmd_rx, &ct).await {
                    return;
                }
                continue;
            }
        }

        // Watch phase: single 30 s health ping, tool-list refresh handled
        // internally (the connection stays up across a refresh).
        match watch_phase(
            &conn,
            WatchArgs {
                cmd_rx: &mut cmd_rx,
                refresh_rx: &mut refresh_rx,
                ct: &ct,
                snapshots: &snapshots,
                tool_versions: &tool_versions,
                rec_id: &rec.id,
                event_sink: &event_sink,
                status_tx: &status_tx,
                health_interval,
            },
        )
        .await
        {
            Watch::Cancelled => {
                conn.close().await;
                return;
            }
            Watch::Lost => {
                // `next()` is 0-based: first reconnect waits the base
                // delay; the counter increments after the sleep below.
                emit(
                    &event_sink,
                    EventLevel::Warn,
                    &rec.id,
                    "connection lost, reconnecting",
                    Some("upstream_unavailable".into()),
                )
                .await;
                status_tx.send_replace(ServerStatus::Reconnecting {
                    attempt: attempt.saturating_add(1),
                    last_error: "upstream_unavailable".into(),
                });
                conn.close().await;
                if sleep_backoff_or_reconnect(backoff.next(attempt), &mut cmd_rx, &ct).await {
                    return;
                }
                attempt = attempt.saturating_add(1);
            }
            Watch::Reconnect => {
                emit(
                    &event_sink,
                    EventLevel::Info,
                    &rec.id,
                    "reconnect requested",
                    None,
                )
                .await;
                conn.close().await;
            }
        }
    }
}

fn bump_version(versions: &Arc<std::sync::Mutex<HashMap<String, u64>>>, server_id: &str) {
    let mut guard = lock_recover(versions);
    let v = guard.entry(server_id.to_string()).or_insert(0);
    *v = v.wrapping_add(1);
}

fn publish_to(
    snapshots: &Arc<std::sync::Mutex<HashMap<String, ToolSnapshot>>>,
    versions: &Arc<std::sync::Mutex<HashMap<String, u64>>>,
    server_id: &str,
    tools: Vec<crate::types::ToolDef>,
) {
    bump_version(versions, server_id);
    lock_recover(snapshots).insert(
        server_id.to_string(),
        ToolSnapshot {
            server_id: server_id.to_string(),
            tools,
            fetched_at: fmcp_core::datetime::now_rfc3339(),
            stale: false,
        },
    );
}

enum Park {
    Cancelled,
    Command,
}

async fn park(cmd_rx: &mut mpsc::Receiver<Command>, ct: &CancellationToken) -> Park {
    tokio::select! {
        _ = ct.cancelled() => Park::Cancelled,
        maybe = cmd_rx.recv() => match maybe {
            Some(Command::ReconnectNow { reply }) => {
                // Acknowledge immediately: the caller (HTTP handler)
                // must never wait on the *next* connect attempt to
                // learn the command was accepted. The reconnect
                // itself proceeds when the loop iterates.
                let _ = reply.send(Ok(())).await;
                Park::Command
            }
            None => Park::Cancelled,
        },
    }
}

/// Backoff sleep that ALSO wakes early on a ReconnectNow command,
/// acknowledging it at once so `reconnect_now` callers never wait
/// out the remaining backoff. Returns `true` when cancelled.
async fn sleep_backoff_or_reconnect(
    delay: Duration,
    cmd_rx: &mut mpsc::Receiver<Command>,
    ct: &CancellationToken,
) -> bool {
    tokio::select! {
        _ = ct.cancelled() => true,
        maybe = cmd_rx.recv() => match maybe {
            Some(Command::ReconnectNow { reply }) => {
                let _ = reply.send(Ok(())).await;
                false
            }
            None => true,
        },
        () = tokio::time::sleep(delay) => false,
    }
}

enum Watch {
    Cancelled,
    Lost,
    Reconnect,
}

/// Watch a live layer-1 connection. A `tools/list_changed` refresh is
/// handled internally (re-list + republish + status update) and the loop
/// continues on the same connection; only cancellation, a failed 30 s
/// health ping, or an explicit reconnect request leaves the watch.
struct WatchArgs<'a> {
    cmd_rx: &'a mut mpsc::Receiver<Command>,
    refresh_rx: &'a mut mpsc::Receiver<()>,
    ct: &'a CancellationToken,
    snapshots: &'a Arc<std::sync::Mutex<HashMap<String, ToolSnapshot>>>,
    tool_versions: &'a Arc<std::sync::Mutex<HashMap<String, u64>>>,
    rec_id: &'a str,
    event_sink: &'a Arc<dyn EventSink>,
    status_tx: &'a watch::Sender<ServerStatus>,
    health_interval: Duration,
}

async fn watch_phase(conn: &UpstreamConnection, args: WatchArgs<'_>) -> Watch {
    let WatchArgs {
        cmd_rx,
        refresh_rx,
        ct,
        snapshots,
        tool_versions,
        rec_id,
        event_sink,
        status_tx,
        health_interval,
    } = args;
    let mut health_tick = tokio::time::interval(health_interval);
    health_tick.tick().await;
    loop {
        tokio::select! {
            _ = ct.cancelled() => return Watch::Cancelled,
            cmd = cmd_rx.recv() => match cmd {
                Some(Command::ReconnectNow { reply }) => {
                    let _ = reply.send(Ok(())).await;
                    return Watch::Reconnect;
                }
                None => return Watch::Cancelled,
            },
            refresh = refresh_rx.recv() => {
                if refresh.is_some() {
                    match conn.list_tools().await {
                        Ok(tools) => {
                            let tool_count = tools.len();
                            publish_to(snapshots, tool_versions, rec_id, tools);
                            status_tx.send_replace(ServerStatus::Connected {
                                tools: tool_count,
                                since: fmcp_core::datetime::now_rfc3339(),
                            });
                            emit(
                                event_sink,
                                EventLevel::Info,
                                rec_id,
                                "tools refreshed",
                                Some(format!("{tool_count} tools")),
                            )
                            .await;
                        }
                        Err(e) => {
                            tracing::warn!(server_id = rec_id, code = %e.client_code(), "tool refresh failed");
                        }
                    }
                }
            },
            _ = health_tick.tick() => {
                if conn.is_transport_closed() {
                    return Watch::Lost;
                }
                // `ping` carries its own 10 s timeout; a failure is a
                // lost connection (no separate fast liveness cadence).
                if conn.ping().await.is_err() {
                    return Watch::Lost;
                }
            }
        }
    }
}

/// Build the layer-1 [`RelayClient`]: fires the refresh channel whenever the
/// upstream sends `notifications/tools/list_changed`. No inbound peer is
/// installed on layer 1, so server-initiated requests stay declined.
fn layer1_relay(refresh_tx: &mpsc::Sender<()>) -> RelayClient {
    let relay = RelayClient::new();
    let tx = refresh_tx.clone();
    relay.set_tool_changed(Arc::new(move || {
        let _ = tx.try_send(());
    }));
    relay
}

#[cfg(test)]
mod client_stamp_tests {
    use crate::fixture::test_support;

    use super::*;

    /// Boot-wiring pin: `try_new` + `try_with_upstream_allow_cidrs`
    /// must succeed on a healthy TLS stack and record the
    /// allowlist (the `Err` arm is pinned at the
    /// `client_or_guarded_fallback` seam; a mutant swallowing the
    /// `Err` into an unguarded client would lose the CIDR wiring
    /// asserted here).
    #[test]
    fn try_new_and_allowlist_wire_cidrs() {
        use crate::auth::{InMemoryBackend, PendingAuthRegistry};
        let oauth = std::sync::Arc::new(test_support::oauth_flow(
            InMemoryBackend::default(),
            PendingAuthRegistry::new(),
            None,
        ));
        let crypto = std::sync::Arc::new(fmcp_core::crypto::Crypto::from_raw_key([7u8; 32]));
        let cidrs = vec![("10.0.0.0".parse().unwrap(), 8u8)];
        let mgr = UpstreamManager::try_new(StubRepo, crypto, oauth)
            .expect("try_new must build on a healthy TLS stack")
            .try_with_upstream_allow_cidrs(cidrs.clone())
            .expect("allowlist wiring must build");
        assert_eq!(mgr.upstream_allow_cidrs(), cidrs.as_slice());
    }
    use crate::connect::AuthSecrets;
    use crate::types::{ApiKeyAuth, ApiKeyLocation, AuthConfig, AuthMode, Transport};
    use std::collections::BTreeMap;

    struct StubRepo;

    impl ServerRepo for StubRepo {
        async fn get(
            &self,
            _id: &str,
        ) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok(None)
        }
        async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok(Vec::new())
        }
        async fn secrets(
            &self,
            rec: &McpServerRecord,
        ) -> Result<AuthSecrets, fmcp_core::error::FmcpError> {
            Ok(AuthSecrets {
                api_key: rec.auth_config.api_key.as_ref().map(|k| k.value.clone()),
                headers: rec.auth_config.headers.clone(),
            })
        }
    }

    fn rec_with_key(value: &str) -> McpServerRecord {
        McpServerRecord {
            id: "srv-static".into(),
            slug: "static".into(),
            name: "Static".into(),
            transport: Transport::StreamableHttp,
            url: Some("https://example.invalid/mcp".into()),
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            auth_mode: AuthMode::ApiKey,
            auth_config: AuthConfig {
                api_key: Some(ApiKeyAuth {
                    location: ApiKeyLocation::Header,
                    name: "x-api-key".into(),
                    value: value.into(),
                }),
                oauth2: None,
                headers: BTreeMap::new(),
            },
            enabled: true,
            // Fixed timestamp: the regression is two rotations inside the
            // same `updated_at` second. The stamp must still flip.
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        }
    }

    fn manager() -> UpstreamManager<StubRepo> {
        test_support::upstream_manager(
            StubRepo,
            Arc::new(fmcp_core::crypto::Crypto::from_raw_key([5u8; 32])),
            Arc::new(crate::fixture::test_support::oauth_flow_from_backend(
                Arc::new(crate::auth::InMemoryBackend::default()),
                crate::auth::PendingAuthRegistry::new(),
                None,
            )),
        )
    }

    /// B3: the pooled static client must be rebuilt when the decrypted
    /// secrets change even though `updated_at` (second precision) does
    /// not — the stamp is a hash of the secrets, not the timestamp.
    #[test]
    fn static_client_stamp_flips_on_same_second_secret_rotation() {
        let m = manager();
        let rec1 = rec_with_key("key-one");
        let s1 = AuthSecrets {
            api_key: Some("key-one".into()),
            headers: BTreeMap::new(),
        };
        m.client_for_static(&rec1, &s1).unwrap();
        let stamp1 = lock_recover(&m.clients).get("srv-static").unwrap().0;

        // Same record timestamp, rotated secret value.
        let rec2 = rec_with_key("key-two");
        assert_eq!(rec2.updated_at, rec1.updated_at);
        let s2 = AuthSecrets {
            api_key: Some("key-two".into()),
            headers: BTreeMap::new(),
        };
        m.client_for_static(&rec2, &s2).unwrap();
        let stamp2 = lock_recover(&m.clients).get("srv-static").unwrap().0;
        assert_ne!(stamp1, stamp2, "secret rotation must flip the cache stamp");

        // Unchanged secrets reuse the cached client (stamp stable).
        m.client_for_static(&rec2, &s2).unwrap();
        let stamp3 = lock_recover(&m.clients).get("srv-static").unwrap().0;
        assert_eq!(stamp2, stamp3, "unchanged secrets keep the cached client");
    }

    /// G4: the header-hash loop is part of the stamp — rotating a
    /// custom header value (same api key, same `updated_at`) must flip
    /// the stamp, or the pooled client would keep sending the old
    /// header until an unrelated change landed.
    #[test]
    fn static_client_stamp_flips_on_header_rotation() {
        let m = manager();
        let rec = rec_with_key("key-one");
        let s1 = AuthSecrets {
            api_key: Some("key-one".into()),
            headers: BTreeMap::from([("x-tenant".to_owned(), "alpha".to_owned())]),
        };
        m.client_for_static(&rec, &s1).unwrap();
        let stamp1 = lock_recover(&m.clients).get("srv-static").unwrap().0;

        let s2 = AuthSecrets {
            api_key: Some("key-one".into()),
            headers: BTreeMap::from([("x-tenant".to_owned(), "beta".to_owned())]),
        };
        m.client_for_static(&rec, &s2).unwrap();
        let stamp2 = lock_recover(&m.clients).get("srv-static").unwrap().0;
        assert_ne!(stamp1, stamp2, "header rotation must flip the cache stamp");

        // Removing the header flips it too (loop shorter, not just values).
        let s3 = AuthSecrets {
            api_key: Some("key-one".into()),
            headers: BTreeMap::new(),
        };
        m.client_for_static(&rec, &s3).unwrap();
        let stamp3 = lock_recover(&m.clients).get("srv-static").unwrap().0;
        assert_ne!(stamp2, stamp3, "header removal must flip the cache stamp");
    }

    /// M1: removing a server must purge the pooled client carrying its
    /// decrypted api key. The teardown path removed the view stamp,
    /// snapshot and version but not this cache entry, so the secret
    /// lived on in the manager after the record was gone.
    #[tokio::test]
    async fn removed_server_purges_its_pooled_client() {
        let m = manager();
        let rec = rec_with_key("key-one");
        let s = AuthSecrets {
            api_key: Some("key-one".into()),
            headers: BTreeMap::new(),
        };
        m.client_for_static(&rec, &s).unwrap();
        assert_eq!(lock_recover(&m.clients).len(), 1, "client cached");

        m.apply_change("srv-static", Change::Removed).await.unwrap();

        assert!(
            lock_recover(&m.clients).is_empty(),
            "removed server kept its decrypted-secret client"
        );
    }

    /// Q3: `status_stamp` folds discriminants only — a Failed message
    /// change must NOT flip it (error text does not shape the view),
    /// while a tools-count change on Connected must.
    /// Dead-task fixture: a `JoinHandle` that is already finished.
    /// `tokio::spawn` needs a reactor, so these stamp tests build the
    /// handle on a current-thread runtime and leak it — `status_stamp`
    /// only reads discriminants, never task liveness.
    fn finished_task() -> tokio::task::JoinHandle<()> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let h = rt.spawn(async {});
        std::mem::forget(rt);
        h
    }

    #[test]
    fn status_stamp_ignores_error_text_but_tracks_tools() {
        let m = manager();
        // No handle registered: None-discriminant stamp.
        let none_stamp = m.status_stamp("srv-static");
        assert_eq!(
            none_stamp,
            m.status_stamp("srv-static"),
            "stable when absent"
        );

        // Register a handle directly and drive its status watch channel.
        let (tx, rx) = tokio::sync::watch::channel(ServerStatus::Failed {
            last_error: "boom-1".into(),
        });
        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::channel(1);
        {
            let mut servers = lock_recover(&m.servers);
            servers.insert(
                "srv-static".into(),
                ServerHandle {
                    cmd_tx,
                    status_tx: tx.clone(),
                    status_rx: rx,
                    ct: CancellationToken::new(),
                    last_seen: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
                    task: finished_task(),
                },
            );
        }
        let failed1 = m.status_stamp("srv-static");
        assert_ne!(failed1, none_stamp);
        tx.send(ServerStatus::Failed {
            last_error: "boom-2-different-text".into(),
        })
        .unwrap();
        assert_eq!(
            m.status_stamp("srv-static"),
            failed1,
            "error text must not flip the fingerprint"
        );
        tx.send(ServerStatus::Connected {
            since: "2026-12-09T00:00:00Z".into(),
            tools: 3,
        })
        .unwrap();
        let conn3 = m.status_stamp("srv-static");
        assert_ne!(conn3, failed1);
        tx.send(ServerStatus::Connected {
            since: "2026-12-09T00:01:00Z".into(),
            tools: 4,
        })
        .unwrap();
        assert_ne!(
            m.status_stamp("srv-static"),
            conn3,
            "tools-count change must flip the fingerprint"
        );
    }

    /// G3: every other `ServerStatus` variant must produce its own
    /// distinct stamp — a transposed discriminant for an untested arm
    /// would silently break view-cache invalidation for that state.
    /// The discriminant literals themselves are pinned (None=0,
    /// Disabled=1, Connecting=2, Reconnecting=4+attempt, NeedsReauth=5)
    /// by re-hashing them the same way `status_stamp` does.
    #[test]
    fn status_stamp_distinguishes_every_variant() {
        use std::hash::{Hash, Hasher};
        fn hash1(d: u8) -> u64 {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            d.hash(&mut h);
            h.finish()
        }
        fn hash2(d: u8, n: u32) -> u64 {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            d.hash(&mut h);
            n.hash(&mut h);
            h.finish()
        }
        let m = manager();
        let (tx, rx) = tokio::sync::watch::channel(ServerStatus::Disabled);
        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::channel(1);
        {
            let mut servers = lock_recover(&m.servers);
            servers.insert(
                "srv-static".into(),
                ServerHandle {
                    cmd_tx,
                    status_tx: tx.clone(),
                    status_rx: rx,
                    ct: CancellationToken::new(),
                    last_seen: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
                    task: finished_task(),
                },
            );
        }
        assert_eq!(m.status_stamp("absent"), hash1(0), "None discriminant");
        assert_eq!(m.status_stamp("srv-static"), hash1(1), "Disabled");
        tx.send(ServerStatus::Connecting).unwrap();
        assert_eq!(m.status_stamp("srv-static"), hash1(2), "Connecting");
        tx.send(ServerStatus::Reconnecting {
            attempt: 3,
            last_error: "flap".into(),
        })
        .unwrap();
        assert_eq!(
            m.status_stamp("srv-static"),
            hash2(4, 3),
            "Reconnecting folds attempt"
        );
        tx.send(ServerStatus::Reconnecting {
            attempt: 4,
            last_error: "flap".into(),
        })
        .unwrap();
        assert_ne!(
            m.status_stamp("srv-static"),
            hash2(4, 3),
            "attempt change must flip the stamp"
        );
        tx.send(ServerStatus::NeedsReauth).unwrap();
        assert_eq!(m.status_stamp("srv-static"), hash1(5), "NeedsReauth");
    }

    /// Send-bound: a supervisor stuck in connect/download never drains
    /// `cmd_rx` (capacity 8 in production). The reconnect command must
    /// time out on SEND within the same bound, not hang the handler —
    /// the reply bound alone never starts when the queue is full.
    #[tokio::test]
    async fn reconnect_now_times_out_when_command_queue_is_full() {
        let m = manager();
        let (cmd_tx, _cmd_rx) = mpsc::channel(8);
        let (status_tx, status_rx) = watch::channel(ServerStatus::Connecting);
        let handle = ServerHandle {
            cmd_tx: cmd_tx.clone(),
            status_tx,
            status_rx,
            ct: CancellationToken::new(),
            last_seen: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
            task: finished_task(),
        };
        lock_recover(&m.servers).insert("srv-full".into(), handle);
        // Fill the channel to capacity; `_cmd_rx` is held (never
        // drained) so the next send blocks on a full queue.
        for i in 0..8 {
            let (rtx, _rrx) = mpsc::channel(1);
            cmd_tx
                .try_send(Command::ReconnectNow { reply: rtx })
                .unwrap_or_else(|_| panic!("slot {i} must fit"));
        }
        let started = std::time::Instant::now();
        let err = m
            .reconnect_now_with_timeout("srv-full", Duration::from_millis(200))
            .await
            .expect_err("full queue must time out on send, not hang");
        assert!(
            matches!(err, UpstreamError::Unavailable(_)),
            "expected Unavailable, got {err:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "send bound must fire promptly, took {:?}",
            started.elapsed()
        );
    }

    /// Ack-timeout seam: a supervisor that never replies must surface
    /// `Unavailable` within the bound, not hang the HTTP handler.
    #[tokio::test]
    async fn reconnect_now_times_out_when_supervisor_never_acks() {
        let m = manager();
        let (cmd_tx, mut cmd_rx) = mpsc::channel(4);
        let (status_tx, status_rx) = watch::channel(ServerStatus::Connecting);
        let handle = ServerHandle {
            cmd_tx,
            status_tx,
            status_rx,
            ct: CancellationToken::new(),
            last_seen: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
            task: finished_task(),
        };
        lock_recover(&m.servers).insert("srv-silent".into(), handle);
        // Drain one command and drop the reply channel without acking
        // would close it; instead hold the receiver and never reply.
        tokio::spawn(async move {
            let _ = cmd_rx.recv().await;
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let started = std::time::Instant::now();
        let err = m
            .reconnect_now_with_timeout("srv-silent", Duration::from_millis(150))
            .await
            .expect_err("silent supervisor must time out");
        assert!(
            matches!(err, UpstreamError::Unavailable(_)),
            "expected Unavailable, got {err:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "ack bound must fire promptly, took {:?}",
            started.elapsed()
        );
    }

    /// A supervisor parked in backoff exits promptly on cancel (no
    /// abort needed), the handle is gone, and a second quiesce is a
    /// no-op.
    #[tokio::test]
    async fn quiesce_cancels_a_parked_supervisor_and_is_idempotent() {
        let m = manager();
        let ct = CancellationToken::new();
        let parked_ct = ct.clone();
        // Stands in for the supervisor's backoff sleep: exits only on
        // cancellation.
        let task = tokio::spawn(async move {
            parked_ct.cancelled().await;
        });
        let (cmd_tx, _cmd_rx) = mpsc::channel(1);
        let (status_tx, status_rx) = watch::channel(ServerStatus::Reconnecting {
            attempt: 3,
            last_error: "backoff".into(),
        });
        lock_recover(&m.servers).insert(
            "srv-parked".into(),
            ServerHandle {
                cmd_tx,
                status_tx,
                status_rx,
                ct,
                last_seen: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
                task,
            },
        );
        let started = std::time::Instant::now();
        m.quiesce_with_timeout("srv-parked", Duration::from_secs(5))
            .await;
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "a parked supervisor must exit on cancel, took {:?}",
            started.elapsed()
        );
        assert!(m.status("srv-parked").is_none(), "handle must be removed");
        // Second call: no handle, no-op, no panic.
        m.quiesce_with_timeout("srv-parked", Duration::from_secs(5))
            .await;
    }

    /// A supervisor that ignores cancellation is aborted at the bound
    /// instead of holding the request forever.
    #[tokio::test]
    async fn quiesce_aborts_a_never_acking_supervisor_at_the_bound() {
        let m = manager();
        let task = tokio::spawn(async {
            // Ignores cancellation entirely.
            std::future::pending::<()>().await;
        });
        let (cmd_tx, _cmd_rx) = mpsc::channel(1);
        let (status_tx, status_rx) = watch::channel(ServerStatus::Connecting);
        lock_recover(&m.servers).insert(
            "srv-stuck".into(),
            ServerHandle {
                cmd_tx,
                status_tx,
                status_rx,
                ct: CancellationToken::new(),
                last_seen: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
                task,
            },
        );
        let started = std::time::Instant::now();
        m.quiesce_with_timeout("srv-stuck", Duration::from_millis(100))
            .await;
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(100) && took < Duration::from_secs(2),
            "must wait the bound then abort, took {took:?}"
        );
        assert!(m.status("srv-stuck").is_none());
    }
}

#[cfg(all(test, feature = "test-fixtures"))]
mod teardown_bound_tests {
    use super::*;
    use crate::connect::AuthSecrets;
    use crate::fixture::test_support;

    /// `Change::Disabled` returns before any repo read, so the stub
    /// never needs a record.
    struct StubRepo;

    impl ServerRepo for StubRepo {
        async fn get(
            &self,
            _id: &str,
        ) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok(None)
        }
        async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
            Ok(Vec::new())
        }
        async fn secrets(
            &self,
            _rec: &McpServerRecord,
        ) -> Result<AuthSecrets, fmcp_core::error::FmcpError> {
            Ok(AuthSecrets {
                api_key: None,
                headers: Default::default(),
            })
        }
    }

    fn manager() -> UpstreamManager<StubRepo> {
        test_support::upstream_manager(
            StubRepo,
            Arc::new(fmcp_core::crypto::Crypto::from_raw_key([6u8; 32])),
            Arc::new(crate::fixture::test_support::oauth_flow_from_backend(
                Arc::new(crate::auth::InMemoryBackend::default()),
                crate::auth::PendingAuthRegistry::new(),
                None,
            )),
        )
    }

    /// Insert a supervisor task that ignores cancellation, exactly the
    /// shape a download stuck inside a connect holds.
    fn stuck_handle(m: &UpstreamManager<StubRepo>) {
        let task = tokio::spawn(std::future::pending::<()>());
        let (cmd_tx, _cmd_rx) = mpsc::channel(1);
        let (status_tx, status_rx) = watch::channel(ServerStatus::Connecting);
        lock_recover(&m.servers).insert(
            "srv-stuck".into(),
            ServerHandle {
                cmd_tx,
                status_tx,
                status_rx,
                ct: CancellationToken::new(),
                last_seen: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
                task,
            },
        );
    }

    /// H2: the disable/remove path must abort a supervisor that ignores
    /// its cancellation token at the bound. The old `teardown` only
    /// cancelled and walked away, so the task outlived its server.
    #[tokio::test]
    async fn disabled_server_aborts_a_never_acking_supervisor_at_the_bound() {
        let m = manager();
        m.set_teardown_bound(Duration::from_millis(100));
        stuck_handle(&m);
        let task = lock_recover(&m.servers)
            .get("srv-stuck")
            .expect("handle inserted")
            .task
            .abort_handle();
        assert!(!task.is_finished(), "task is pending before teardown");

        let started = std::time::Instant::now();
        m.apply_change("srv-stuck", Change::Disabled).await.unwrap();
        let took = started.elapsed();

        assert!(
            took >= Duration::from_millis(100) && took < Duration::from_secs(2),
            "must wait the bound then abort, took {took:?}"
        );
        assert!(m.status("srv-stuck").is_none(), "handle removed");
        // The abort is observed through the task, not just the map: a
        // teardown that cancelled and walked away would leave it pending.
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !task.is_finished() {
            assert!(
                std::time::Instant::now() < deadline,
                "supervisor task survived its server"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
