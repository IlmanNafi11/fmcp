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
use crate::connect::{AuthSecrets, CallToolOutcome, Connector, RelayClient, UpstreamConnection};
use crate::error::UpstreamError;
use crate::types::{McpServerRecord, ServerStatus, ToolSnapshot};

pub use backoff::Backoff;

/// Registry reads the supervisor needs. `fmcp_store::McpServersRepo`
/// implements this (impl lives in `fmcp-store`).
pub trait ServerRepo: Send + Sync + 'static {
    /// Full record for one server.
    fn get(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<McpServerRecord>, FmcpError>> + Send;
    /// All enabled servers (boot set for [`UpstreamManager::start_all`]).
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
}

pub struct UpstreamManager<R: ServerRepo> {
    repo: R,
    oauth: Arc<OAuthFlow>,
    http: reqwest::Client,
    servers: tokio::sync::Mutex<HashMap<String, ServerHandle>>,
    sessions: tokio::sync::Mutex<HashMap<String, HashMap<String, CancellationToken>>>,
    snapshots: Arc<std::sync::Mutex<HashMap<String, ToolSnapshot>>>,
    /// Pooled clients carrying a record's static auth headers, keyed by
    /// `(server_id, updated_at)`. Static secrets only change when the record
    /// does, so `updated_at` is the cache stamp.
    clients: std::sync::Mutex<HashMap<String, (String, reqwest::Client)>>,
    root_ct: CancellationToken,
    /// Lifecycle event sink (connect/disconnect/reconnect/needs_reauth/
    /// refresh-tools); defaults to [`NoopSink`] until wired to the store
    /// repo via [`UpstreamManager::with_event_sink`].
    event_sink: Arc<dyn EventSink>,
}

fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

impl<R: ServerRepo> UpstreamManager<R> {
    pub fn new(repo: R, _crypto: Arc<fmcp_core::crypto::Crypto>, oauth: Arc<OAuthFlow>) -> Self {
        Self {
            repo,
            oauth,
            http: reqwest::Client::builder().build().expect("static client"),
            servers: tokio::sync::Mutex::new(HashMap::new()),
            sessions: tokio::sync::Mutex::new(HashMap::new()),
            snapshots: Arc::new(std::sync::Mutex::new(HashMap::new())),
            clients: std::sync::Mutex::new(HashMap::new()),
            root_ct: CancellationToken::new(),
            event_sink: Arc::new(NoopSink),
        }
    }

    /// Wire the lifecycle event sink (production: the store events repo).
    /// Must be called before `start_all`/`apply_change` spawn supervisors.
    pub fn with_event_sink(mut self, sink: Arc<dyn EventSink>) -> Self {
        self.event_sink = sink;
        self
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
        let mut cache = self.clients.lock().expect("client cache lock");
        if let Some((stamp, client)) = cache.get(&rec.id)
            && stamp == &rec.updated_at
        {
            return Ok(client.clone());
        }
        let client = crate::connect::build_reqwest_client(rec, secrets)?;
        cache.insert(rec.id.clone(), (rec.updated_at.clone(), client.clone()));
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
            if let Err(e) = self.spawn_supervisor(&rec, ct.clone()).await {
                tracing::error!(server_id = %rec.id, error = %e, "supervisor spawn failed");
            }
        }
    }

    async fn load_record(&self, server_id: &str) -> Result<McpServerRecord, FmcpError> {
        self.repo
            .get(server_id)
            .await?
            .ok_or_else(|| FmcpError::NotFound(format!("mcp server {server_id}")))
    }

    /// Full record for the inbound handler (slug needed for exposed
    /// names); `None` when the server is unknown.
    pub async fn record(&self, server_id: &str) -> Option<McpServerRecord> {
        self.repo.get(server_id).await.ok().flatten()
    }

    async fn spawn_supervisor(
        &self,
        rec: &McpServerRecord,
        ct: CancellationToken,
    ) -> Result<(), FmcpError> {
        let fresh = match self.repo.get(&rec.id).await? {
            Some(r) => r,
            None => return Err(FmcpError::NotFound(format!("mcp server {}", rec.id))),
        };
        if !fresh.enabled {
            return Ok(());
        }
        let (status_tx, status_rx) = watch::channel(ServerStatus::Connecting);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let (refresh_tx, refresh_rx) = mpsc::channel::<()>(4);
        self.servers.lock().await.insert(
            fresh.id.clone(),
            ServerHandle {
                cmd_tx,
                status_tx: status_tx.clone(),
                status_rx,
                ct: ct.child_token(),
            },
        );
        let snapshots = self.snapshots.clone();
        let secrets = self.repo.secrets(&fresh).await?;
        let client = self.client_for_static(&fresh, &secrets)?;
        tokio::spawn(supervisor_loop(
            fresh,
            secrets,
            self.oauth.clone(),
            client,
            SupervisorArgs {
                snapshots,
                status_tx,
                cmd_rx,
                refresh_tx,
                refresh_rx,
                event_sink: self.event_sink.clone(),
            },
            ct.child_token(),
        ));
        Ok(())
    }

    /// Registry change hook: idempotent, re-reads the DB.
    pub async fn apply_change(&self, server_id: &str, action: Change) -> Result<(), FmcpError> {
        match action {
            Change::Removed => {
                self.teardown(server_id).await;
                self.snapshots
                    .lock()
                    .expect("snapshots lock")
                    .remove(server_id);
                return Ok(());
            }
            Change::Disabled => {
                if let Some(h) = self.servers.lock().await.get(server_id) {
                    let _ = h.status_tx.send(ServerStatus::Disabled);
                    h.ct.cancel();
                }
                self.close_sessions(server_id).await;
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
            if let Some(h) = self.servers.lock().await.get(server_id) {
                let _ = h.status_tx.send(ServerStatus::Disabled);
            }
            self.teardown(server_id).await;
            return Ok(());
        }
        let old = self.servers.lock().await.remove(server_id);
        if let Some(old) = old {
            old.ct.cancel();
        }
        self.close_sessions(server_id).await;
        self.spawn_supervisor(&rec, self.root_ct.clone()).await
    }

    async fn teardown(&self, server_id: &str) {
        if let Some(h) = self.servers.lock().await.remove(server_id) {
            h.ct.cancel();
        }
        self.close_sessions(server_id).await;
    }

    /// Close every layer-2 session for one server (Updated/Removed/Disabled).
    async fn close_sessions(&self, server_id: &str) {
        let mut guard = self.sessions.lock().await;
        if let Some(map) = guard.remove(server_id) {
            for (_, token) in map {
                token.cancel();
            }
        }
    }

    pub fn status(&self, server_id: &str) -> Option<ServerStatus> {
        let guard = self.servers.try_lock().ok()?;
        let h = guard.get(server_id)?;
        Some(h.status_rx.borrow().clone())
    }

    pub fn statuses(&self) -> Vec<(String, ServerStatus)> {
        let Ok(guard) = self.servers.try_lock() else {
            return Vec::new();
        };
        guard
            .iter()
            .map(|(id, h)| (id.clone(), h.status_rx.borrow().clone()))
            .collect()
    }

    /// Layer-1 tool cache. `stale=true` while the server is not Connected.
    pub fn tools(&self, server_id: &str) -> Option<ToolSnapshot> {
        let snap = self
            .snapshots
            .lock()
            .expect("snapshots lock")
            .get(server_id)?
            .clone();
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
        let conn = connect_with_oauth(&rec, &secrets, &self.oauth, relay, client).await?;
        self.sessions
            .lock()
            .await
            .entry(server_id.to_string())
            .or_default()
            .insert(inbound_id.to_string(), conn.session_ct());
        Ok(conn)
    }

    /// UI "Test connection" probe: fresh session, one call, hard timeout.
    pub async fn call_probe(
        &self,
        server_id: &str,
        tool: &str,
        args: Option<serde_json::Map<String, serde_json::Value>>,
    ) -> Result<CallToolOutcome, UpstreamError> {
        let rec = self.load_record(server_id).await.map_err(upstream_of)?;
        if !rec.enabled {
            return Err(UpstreamError::Unavailable("server disabled".into()));
        }
        let secrets = self
            .repo
            .secrets(&rec)
            .await
            .map_err(|e| UpstreamError::Config(e.to_string()))?;
        let conn = connect_with_oauth(
            &rec,
            &secrets,
            &self.oauth,
            RelayClient::new(),
            self.client_for_static(&rec, &secrets)
                .map_err(|e| UpstreamError::Config(e.to_string()))?,
        )
        .await?;
        let outcome = tokio::time::timeout(Duration::from_millis(450), conn.call_tool(tool, args))
            .await
            .map_err(|_| UpstreamError::Unavailable("probe timed out".into()))?;
        conn.close().await;
        outcome
    }

    /// Force an immediate reconnect attempt.
    pub async fn reconnect_now(&self, server_id: &str) -> Result<(), UpstreamError> {
        let (reply_tx, mut reply_rx) = mpsc::channel(1);
        let cmd_tx = {
            let guard = self.servers.lock().await;
            guard.get(server_id).map(|h| h.cmd_tx.clone())
        };
        let Some(cmd_tx) = cmd_tx else {
            return Err(UpstreamError::Unavailable(
                "no supervisor for server".into(),
            ));
        };
        cmd_tx
            .send(Command::ReconnectNow { reply: reply_tx })
            .await
            .map_err(|_| UpstreamError::Unavailable("supervisor stopped".into()))?;
        reply_rx
            .recv()
            .await
            .unwrap_or(Err(UpstreamError::Unavailable("supervisor stopped".into())))
    }
}

fn upstream_of(e: FmcpError) -> UpstreamError {
    match e {
        FmcpError::NotFound(m) => UpstreamError::Unavailable(m),
        other => UpstreamError::Config(other.to_string()),
    }
}

/// Connect a record, injecting OAuth bearer tokens when the record is
/// OAuth2. The shared pooled client keeps layer-2 sessions cheap.
async fn connect_with_oauth(
    rec: &McpServerRecord,
    secrets: &AuthSecrets,
    oauth: &OAuthFlow,
    relay: RelayClient,
    shared_client: reqwest::Client,
) -> Result<UpstreamConnection, UpstreamError> {
    match rec.auth_mode {
        crate::types::AuthMode::OAuth2ClientCredentials | crate::types::AuthMode::OAuth2Code => {
            let token = oauth.get_valid_token(rec).await?;
            let mut secrets = secrets.clone();
            secrets
                .headers
                .entry("Authorization".to_string())
                .or_insert_with(|| format!("Bearer {token}"));
            Connector::connect_with(
                rec,
                &secrets,
                CancellationToken::new(),
                relay,
                Some(shared_client),
            )
            .await
        }
        _ => {
            Connector::connect_with(
                rec,
                secrets,
                CancellationToken::new(),
                relay,
                Some(shared_client),
            )
            .await
        }
    }
}

/// Emit one lifecycle event. Sink failures are logged, never propagated:
/// the event log must not take down supervision. `detail` carries only
/// stable client codes (see `UpstreamError::client_code`).
async fn emit(
    sink: &Arc<dyn EventSink>,
    level: EventLevel,
    server_id: &str,
    message: &str,
    detail: Option<String>,
) {
    let event = NewEvent {
        level,
        server_id: Some(server_id.to_owned()),
        message: message.to_owned(),
        detail,
    };
    if let Err(e) = sink.append(event).await {
        tracing::warn!(server_id, error = %e, "event sink append failed");
    }
}

/// Layer-1 supervisor loop: connect → discover → publish → watch.
///
/// Waits on (a) cancellation, (b) health ping every 30 s, (c)
/// `tools/list_changed` refresh signals, (d) a ReconnectNow command.
/// Failures flip to `Reconnecting` and retry on the backoff schedule;
/// `AuthRequired` parks in `NeedsReauth` until a reconnect command.
struct SupervisorArgs {
    snapshots: Arc<std::sync::Mutex<HashMap<String, ToolSnapshot>>>,
    status_tx: watch::Sender<ServerStatus>,
    cmd_rx: mpsc::Receiver<Command>,
    refresh_tx: mpsc::Sender<()>,
    refresh_rx: mpsc::Receiver<()>,
    event_sink: Arc<dyn EventSink>,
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
        status_tx,
        mut cmd_rx,
        refresh_tx,
        mut refresh_rx,
        event_sink,
    } = args;
    let backoff = Backoff::default_policy();
    let mut attempt: u32 = 0;

    loop {
        if ct.is_cancelled() {
            return;
        }
        status_tx.send_replace(ServerStatus::Connecting);
        let conn = match connect_with_oauth(
            &rec,
            &secrets,
            &oauth,
            layer1_relay(&refresh_tx),
            http.clone(),
        )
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
            Err(e) => {
                let delay = backoff.next(attempt);
                attempt = attempt.saturating_add(1);
                tracing::warn!(server_id = %rec.id, delay_ms = delay.as_millis() as u64,
                               code = %e.client_code(), "connect failed, backing off");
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
                if sleep_or_cancel(delay, &ct).await {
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
                    since: now_rfc3339(),
                });
                publish_to(&snapshots, &rec.id, tools);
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
                if sleep_or_cancel(backoff.next(attempt), &ct).await {
                    return;
                }
                continue;
            }
        }

        // Watch phase: ping every 30 s, refresh on tool-list changes.
        match watch_phase(&conn, &mut cmd_rx, &mut refresh_rx, &ct).await {
            Watch::Cancelled => {
                conn.close().await;
                return;
            }
            Watch::Lost => {
                emit(
                    &event_sink,
                    EventLevel::Warn,
                    &rec.id,
                    "connection lost, reconnecting",
                    Some("upstream_unavailable".into()),
                )
                .await;
                status_tx.send_replace(ServerStatus::Reconnecting {
                    attempt: 1,
                    last_error: "upstream_unavailable".into(),
                });
                conn.close().await;
                if sleep_or_cancel(backoff.next(0), &ct).await {
                    return;
                }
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
            Watch::Refresh => {
                if let Ok(tools) = conn.list_tools().await {
                    let tool_count = tools.len();
                    publish_to(&snapshots, &rec.id, tools);
                    emit(
                        &event_sink,
                        EventLevel::Info,
                        &rec.id,
                        "tools refreshed",
                        Some(format!("{tool_count} tools")),
                    )
                    .await;
                }
            }
        }
    }
}

fn publish_to(
    snapshots: &Arc<std::sync::Mutex<HashMap<String, ToolSnapshot>>>,
    server_id: &str,
    tools: Vec<crate::types::ToolDef>,
) {
    snapshots.lock().expect("snapshots lock").insert(
        server_id.to_string(),
        ToolSnapshot {
            server_id: server_id.to_string(),
            tools,
            fetched_at: now_rfc3339(),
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
            Some(_) => Park::Command,
            None => Park::Cancelled,
        },
    }
}

async fn sleep_or_cancel(delay: Duration, ct: &CancellationToken) -> bool {
    tokio::select! {
        _ = ct.cancelled() => true,
        _ = tokio::time::sleep(delay) => false,
    }
}

enum Watch {
    Cancelled,
    Lost,
    Reconnect,
    Refresh,
}

async fn watch_phase(
    conn: &UpstreamConnection,
    cmd_rx: &mut mpsc::Receiver<Command>,
    refresh_rx: &mut mpsc::Receiver<()>,
    ct: &CancellationToken,
) -> Watch {
    let mut health_tick = tokio::time::interval(Duration::from_secs(30));
    health_tick.tick().await;
    let mut liveness = tokio::time::interval(Duration::from_millis(250));
    liveness.tick().await;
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
                    return Watch::Refresh;
                }
            },
            _ = liveness.tick() => {
                // stateless streamable HTTP has no transport state; a ping
                // is the only liveness signal.
                if conn.ping().await.is_err() {
                    return Watch::Lost;
                }
            },
            _ = health_tick.tick() => {
                if conn.is_transport_closed() {
                    return Watch::Lost;
                }
                match conn.ping().await {
                    Ok(()) => {}
                    Err(_) => return Watch::Lost,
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
