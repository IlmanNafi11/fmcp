//! Legacy SSE inbound (protocol 2024-11-05): `GET <base>/sse` opens a
//! stream whose first event is `endpoint` with the POST URL; client
//! messages go to `POST <base>/messages?sessionId=<id>`; server messages
//! return as `event: message` on the GET stream.
//!
//! Implemented directly on [`SinkStreamTransport`] rather than rmcp's
//! `SseServer`: that transport binds its own listener, while FMCP mounts
//! inbound routes on the shared axum app (auth middleware included).
//! Disconnect detection: a watcher on the to-client sender's `closed()`
//! removes the session row, ending the transport stream, which ends the
//! service loop and closes the handler's layer-2 sessions.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use fmcp_core::events::{GatewayContext, GatewaySink};
use futures_util::StreamExt;
use rmcp::ServiceExt;
use rmcp::model::ClientJsonRpcMessage;
use rmcp::service::TxJsonRpcMessage;
use rmcp::transport::sink_stream::SinkStreamTransport;
use serde::Deserialize;
use tokio::sync::{Mutex, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::PollSender;
use uuid::Uuid;

use super::handler::InboundHandler;
use super::{InboundDeps, ResolvedScope};
use crate::manager::{ServerRepo, UpstreamManager};

type RoleServerRx = ClientJsonRpcMessage;
type SessionTx = mpsc::Sender<RoleServerRx>;

/// One live SSE session: the client-message sender plus the handler
/// relay whose scope the POST path refreshes from the mount
/// middleware's per-request `ResolvedScope` (see `sse_post`).
struct SseSession {
    tx: SessionTx,
    relay: crate::inbound::handler::SessionRelay,
}

/// Axum extension carrying the authenticated key id that owns an inbound
/// session. Installed by the mount middleware (fmcp-server) after key
/// auth; never an HTTP header — a client cannot forge it.
#[derive(Debug, Clone)]
pub struct SessionOwnerKey(pub String);

/// Dependencies for the legacy SSE transport.
// Clone impl is manual below (derived would require `R: Clone`).
pub struct SseInboundDeps<R: ServerRepo> {
    pub upstreams: Arc<UpstreamManager<R>>,
    pub scope: ResolvedScope,
    pub sessions_active: Arc<AtomicUsize>,
    pub gateway_sink: Arc<dyn GatewaySink>,
}

impl<R: ServerRepo> Clone for SseInboundDeps<R> {
    fn clone(&self) -> Self {
        Self {
            upstreams: self.upstreams.clone(),
            scope: self.scope.clone(),
            sessions_active: self.sessions_active.clone(),
            gateway_sink: self.gateway_sink.clone(),
        }
    }
}

// Clone impl is manual (derived would require `R: Clone`).
struct SseState<R: ServerRepo> {
    deps: SseInboundDeps<R>,
    /// Mount prefix (`/mcp` union, `/mcp/<slug>` per-slug).
    base: String,
    sessions: Arc<Mutex<HashMap<String, SseSession>>>,
    /// session_id → owning key id (bound at GET /sse when the mount
    /// middleware installed a [`SessionOwnerKey`]).
    owners: Arc<Mutex<HashMap<String, String>>>,
}

impl<R: ServerRepo> Clone for SseState<R> {
    fn clone(&self) -> Self {
        Self {
            deps: self.deps.clone(),
            base: self.base.clone(),
            sessions: self.sessions.clone(),
            owners: self.owners.clone(),
        }
    }
}

// (SseState Clone above is manual because the derived bound would
// require `R: Clone`; SseInboundDeps keeps its derived Clone.)

/// same scope; each `GET …/sse` gets a fresh handler.
pub struct SseInbound<R: ServerRepo> {
    state: SseState<R>,
}

impl<R: ServerRepo> SseInbound<R> {
    pub fn new(deps: SseInboundDeps<R>, base: impl Into<String>) -> Self {
        Self {
            state: SseState {
                deps,
                base: base.into(),
                sessions: Arc::new(Mutex::new(HashMap::new())),
                owners: Arc::new(Mutex::new(HashMap::new())),
            },
        }
    }

    /// Routes: `GET {base}/sse`, `POST {base}/messages?sessionId=…`.
    pub fn router(&self) -> Router {
        let inner = Router::new()
            .route("/sse", get(sse_get::<R>))
            .route("/messages", post(sse_post::<R>))
            .with_state(self.state.clone());
        Router::new().nest(&self.state.base.clone(), inner)
    }

    /// Routes with absolute paths (`{prefix}/sse`, `{prefix}/messages`)
    /// for merging into a larger router that owns middleware layering.
    pub fn routes_at(&self, prefix: &str) -> Router {
        Router::new()
            .route(&format!("{prefix}/sse"), get(sse_get::<R>))
            .route(&format!("{prefix}/messages"), post(sse_post::<R>))
            .with_state(self.state.clone())
    }

    /// Bind `session_id` to its owning key id.
    pub async fn bind_session_owner(&self, session_id: &str, key_id: &str) {
        self.state
            .owners
            .lock()
            .await
            .insert(session_id.to_string(), key_id.to_string());
    }

    /// Owning key id for `session_id`, if one was bound.
    pub async fn session_owner(&self, session_id: &str) -> Option<String> {
        self.state.owners.lock().await.get(session_id).cloned()
    }

    /// Drop the owner binding for `session_id` (streamable session
    /// ended; SSE rows are removed on disconnect by the transport).
    pub async fn unbind_session_owner(&self, session_id: &str) {
        self.state.owners.lock().await.remove(session_id);
    }

    /// End a live session from the server side: the same purge a
    /// process-side lifecycle performs (removing the row drops the
    /// client sender, which ends the transport and the service loop).
    /// Returns false when no such session is live. Test seam: no
    /// production path ends an SSE session from inside the process.
    #[cfg(feature = "test-fixtures")]
    pub async fn end_session(&self, session_id: &str) -> bool {
        self.state
            .sessions
            .lock()
            .await
            .remove(session_id)
            .is_some()
    }
    fn handler(&self) -> InboundHandler<R> {
        let deps = InboundDeps {
            upstreams: self.state.deps.upstreams.clone(),
            grants: self.state.deps.scope.grants().to_vec(),
            vmcp_rules: self.state.deps.scope.rules().to_vec(),
            scope: self.state.deps.scope.clone(),
            sessions_active: Some(self.state.deps.sessions_active.clone()),
            slug: None,
            gateway_sink: self.state.deps.gateway_sink.clone(),
        };
        InboundHandler::new(deps)
    }
}

#[derive(Debug, Deserialize)]
struct SessionQuery {
    #[serde(alias = "sessionId")]
    session_id: String,
}

async fn sse_get<R: ServerRepo>(
    State(state): State<SseState<R>>,
    parts: axum::http::request::Parts,
) -> axum::response::Response {
    let inbound = SseInbound {
        state: state.clone(),
    };
    let handler = inbound.handler();
    // Middleware-resolved scope (fmcp-server) overrides the static one.
    if let Some(scope) = parts.extensions.get::<ResolvedScope>().cloned() {
        handler.relay().set_scope(scope).await;
    }
    if let Some(context) = parts.extensions.get::<GatewayContext>().cloned() {
        handler.relay().set_gateway_context(context).await;
    }
    handler.relay().mark_active();

    let session_id = Uuid::new_v4().to_string();
    // Bind the session to the authenticated key (when the mount
    // middleware installed one) before anything else can post to it.
    if let Some(owner) = parts.extensions.get::<SessionOwnerKey>() {
        state
            .owners
            .lock()
            .await
            .insert(session_id.clone(), owner.0.clone());
    }
    let (client_tx, client_rx) = mpsc::channel::<RoleServerRx>(64);
    let (server_tx, server_rx) = mpsc::channel::<TxJsonRpcMessage<rmcp::RoleServer>>(64);

    state.sessions.lock().await.insert(
        session_id.clone(),
        SseSession {
            tx: client_tx,
            relay: handler.relay(),
        },
    );

    let sessions = state.sessions.clone();
    let owners = state.owners.clone();
    let sid_for_cleanup = session_id.clone();
    let endpoint = format!("{}/messages?sessionId={session_id}", state.base);

    // Disconnect watcher: fires when axum drops the GET body (receiver
    // gone). Removing the session row drops the client sender, which
    // ends the transport stream and the service loop.
    let watch_tx = server_tx.clone();
    let sessions_watch = sessions.clone();
    let owners_watch = owners.clone();
    let sid_watch = session_id.clone();
    let watcher = tokio::spawn(async move {
        watch_tx.closed().await;
        sessions_watch.lock().await.remove(&sid_watch);
        owners_watch.lock().await.remove(&sid_watch);
    });

    // Serve the MCP session over the (sink, stream) pair.
    let handler_for_spawn = handler.clone();
    tokio::spawn(async move {
        let sink = PollSender::new(server_tx);
        let transport = SinkStreamTransport::new(sink, ReceiverStream::new(client_rx));
        match handler_for_spawn.clone().serve(transport).await {
            Ok(running) => {
                let _ = running.waiting().await;
            }
            Err(e) => {
                tracing::debug!(error = %e, "sse inbound session ended");
            }
        }
        handler_for_spawn.close().await;
        sessions.lock().await.remove(&sid_for_cleanup);
        owners.lock().await.remove(&sid_for_cleanup);
        // The watcher holds its own sender clone: leaving it waiting
        // would keep the body open (keep-alives only) after a
        // server-side end. Once the session is gone the watcher has
        // nothing left to do, so aborting it drops that clone and the
        // response terminates.
        watcher.abort();
    });

    let stream = futures_util::stream::once(futures_util::future::ok(
        Event::default().event("endpoint").data(endpoint),
    ))
    .chain(ReceiverStream::new(server_rx).map(|msg| {
        let data = serde_json::to_string(&msg).unwrap_or_default();
        Ok::<Event, std::io::Error>(Event::default().event("message").data(data))
    }));

    Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
        .into_response()
}

async fn sse_post<R: ServerRepo>(
    State(state): State<SseState<R>>,
    Query(q): Query<SessionQuery>,
    parts: axum::http::request::Parts,
    axum::Json(message): axum::Json<ClientJsonRpcMessage>,
) -> StatusCode {
    // Owner binding, fail-closed under mount auth: when the mount
    // middleware installed a `SessionOwnerKey`, the session MUST have a
    // recorded owner and it must be this caller. A missing record means
    // the session was never bound (expired map entry, non-mount usage
    // that nevertheless carries an owner extension) — allow nothing.
    // Without an owner extension (bare tests/non-mount embedders) the
    // historical open behavior is preserved.
    if let Some(caller) = parts.extensions.get::<SessionOwnerKey>() {
        let owner = state.owners.lock().await.get(&q.session_id).cloned();
        if owner.as_deref() != Some(caller.0.as_str()) {
            return StatusCode::FORBIDDEN;
        }
    }
    // Refresh the session scope BEFORE dispatch: the mount middleware
    // re-resolves grants per request and stamps them in extensions,
    // so an open SSE session tracks narrowing/revocation immediately
    // instead of keeping its initialize-time scope until disconnect.
    // Without an extension (bare embedders) the initialize-time scope
    // stands — same fallback streamable has without Parts.
    let session = {
        let guard = state.sessions.lock().await;
        guard
            .get(&q.session_id)
            .map(|s| (s.tx.clone(), s.relay.clone()))
    };
    let Some((tx, relay)) = session else {
        return StatusCode::NOT_FOUND;
    };
    if let Some(scope) = parts.extensions.get::<ResolvedScope>().cloned() {
        relay.set_scope(scope).await;
    }
    // Re-stamp the authenticated gateway context per POST (it can change
    // when a key rotates while the SSE stream stays open).
    if let Some(context) = parts.extensions.get::<GatewayContext>().cloned() {
        relay.set_gateway_context(context).await;
    }
    // `ClientJsonRpcMessage` is `RxJsonRpcMessage<RoleServer>` by alias.
    match tx.send(message).await {
        Ok(()) => StatusCode::ACCEPTED,
        Err(_) => StatusCode::GONE,
    }
}
