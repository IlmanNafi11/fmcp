//! Relay server-initiated (plan 03 T19): sampling, elicitation, roots and
//! notifications from two upstreams reach the one inbound client over a
//! single session, with per-upstream request ids remapped and the client's
//! progress token preserved.
//!
//! A real rmcp client (`ClientHandler`) talks to the real inbound service;
//! upstreams are in-process echo-style servers whose tools ask the client
//! (via the rmcp peer) to sample / elicit / list roots and emit progress,
//! logging and tool-list-changed notifications.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fmcp_core::crypto::Crypto;
use fmcp_core::grants::{GrantMode as CoreMode, GrantTarget as CoreTarget, ResolvedGrant};
use fmcp_mcp::auth::{InMemoryBackend, PendingAuthRegistry};
use fmcp_mcp::fixture::spawn_echo_http;
use fmcp_mcp::fixture::test_support;
use fmcp_mcp::inbound::{InboundDeps, InboundHandler, ResolvedScope, streamable_service_reaping};
use fmcp_mcp::manager::{ServerRepo, UpstreamManager};
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};
use fmcp_store::Store;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParam, CallToolResult, ClientCapabilities, ClientInfo, Content,
    CreateElicitationRequestParam, CreateElicitationResult, CreateMessageRequestParam,
    CreateMessageResult, ElicitationAction, ElicitationSchema, ErrorData, Implementation,
    ListRootsResult, LoggingLevel, LoggingMessageNotificationParam, Meta, PrimitiveSchema,
    ProgressNotificationParam, ProgressToken, Request, Role, Root, SamplingMessage, ServerInfo,
    StringSchema,
};
use rmcp::service::RunningService;
use rmcp::service::{NotificationContext, PeerRequestOptions, RequestContext};
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};
use rmcp::{ClientHandler, Peer, RoleClient, RoleServer, ServiceExt, tool, tool_router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio_util::sync::CancellationToken;

const TIMEOUT: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------------------
// Upstream fixture: tools that make server-initiated requests to the client.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct RelayUpstream {
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
    prefix: &'static str,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
struct PromptArgs {
    /// prompt (or message) sent to the client
    text: String,
    /// extra delay before sampling (concurrency tests)
    #[serde(default)]
    delay_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
struct EmptyArgs {}

fn content_text(content: &Content) -> String {
    serde_json::to_value(content)
        .ok()
        .and_then(|v| v.get("text").and_then(|t| t.as_str()).map(str::to_owned))
        .unwrap_or_default()
}

fn sample_params(text: &str) -> CreateMessageRequestParam {
    CreateMessageRequestParam {
        messages: vec![SamplingMessage {
            role: Role::User,
            content: Content::text(text.to_owned()),
        }],
        model_preferences: None,
        system_prompt: None,
        include_context: None,
        temperature: None,
        max_tokens: 64,
        stop_sequences: None,
        metadata: None,
    }
}

#[tool_router]
impl RelayUpstream {
    fn new(prefix: &'static str) -> Self {
        Self {
            tool_router: Self::tool_router(),
            prefix,
        }
    }

    #[tool(description = "asks the client to sample")]
    async fn sample_ask(
        &self,
        Parameters(args): Parameters<PromptArgs>,
        client: Peer<RoleServer>,
    ) -> Result<String, ErrorData> {
        let result = client
            .create_message(sample_params(&args.text))
            .await
            .map_err(|e| ErrorData::internal_error(format!("sample failed: {e}"), None))?;
        Ok(format!(
            "{}:{}",
            self.prefix,
            content_text(&result.message.content)
        ))
    }

    #[tool(description = "delays, then asks the client to sample")]
    async fn sample_wait(
        &self,
        Parameters(args): Parameters<PromptArgs>,
        client: Peer<RoleServer>,
    ) -> Result<String, ErrorData> {
        tokio::time::sleep(Duration::from_millis(args.delay_ms)).await;
        let result = client
            .create_message(sample_params(&args.text))
            .await
            .map_err(|e| ErrorData::internal_error(format!("sample failed: {e}"), None))?;
        Ok(format!(
            "{}:{}",
            self.prefix,
            content_text(&result.message.content)
        ))
    }

    #[tool(description = "asks the client for interactive input")]
    async fn elicit_ask(
        &self,
        Parameters(args): Parameters<PromptArgs>,
        client: Peer<RoleServer>,
    ) -> Result<String, ErrorData> {
        let schema = ElicitationSchema::builder()
            .required_property("answer", PrimitiveSchema::String(StringSchema::default()))
            .build()
            .map_err(|e| ErrorData::internal_error(format!("bad schema: {e}"), None))?;
        let result = client
            .create_elicitation(CreateElicitationRequestParam {
                message: args.text.clone(),
                requested_schema: schema,
            })
            .await
            .map_err(|e| ErrorData::internal_error(format!("elicit failed: {e}"), None))?;
        Ok(format!(
            "{}:action={}:content={}",
            self.prefix,
            serde_json::to_string(&result.action).unwrap_or_default(),
            serde_json::to_string(&result.content).unwrap_or_default()
        ))
    }

    #[tool(description = "asks the client for its roots")]
    async fn roots_ask(
        &self,
        _args: Parameters<EmptyArgs>,
        client: Peer<RoleServer>,
    ) -> Result<String, ErrorData> {
        let result = client
            .list_roots()
            .await
            .map_err(|e| ErrorData::internal_error(format!("roots failed: {e}"), None))?;
        Ok(result
            .roots
            .iter()
            .map(|r| r.uri.clone())
            .collect::<Vec<_>>()
            .join(","))
    }

    #[tool(description = "emits tool-list-changed, logging and progress")]
    async fn notify_all(
        &self,
        _args: Parameters<EmptyArgs>,
        meta: Meta,
        client: Peer<RoleServer>,
    ) -> Result<String, ErrorData> {
        client
            .notify_tool_list_changed()
            .await
            .map_err(|e| ErrorData::internal_error(format!("notify failed: {e}"), None))?;
        client
            .notify_logging_message(LoggingMessageNotificationParam {
                level: LoggingLevel::Info,
                logger: Some("relay-test".into()),
                data: json!("hello-log"),
            })
            .await
            .map_err(|e| ErrorData::internal_error(format!("notify failed: {e}"), None))?;
        let token = meta.get_progress_token().ok_or_else(|| {
            ErrorData::internal_error("no progress token on upstream request", None)
        })?;
        client
            .notify_progress(ProgressNotificationParam {
                progress_token: token,
                progress: 0.5,
                total: Some(1.0),
                message: Some("halfway".into()),
            })
            .await
            .map_err(|e| ErrorData::internal_error(format!("notify failed: {e}"), None))?;
        Ok("notified".into())
    }
}

#[rmcp::tool_handler(router = self.tool_router)]
impl rmcp::ServerHandler for RelayUpstream {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            capabilities: rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .enable_logging()
                .build(),
            ..Default::default()
        }
    }
}

async fn spawn_relay_upstream(ct: CancellationToken, prefix: &'static str) -> String {
    use rmcp::transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    };
    let service: StreamableHttpService<RelayUpstream, LocalSessionManager> =
        StreamableHttpService::new(
            move || Ok(RelayUpstream::new(prefix)),
            Default::default(),
            StreamableHttpServerConfig {
                stateful_mode: true,
                sse_keep_alive: Some(Duration::from_secs(15)),
            },
        );
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    format!("http://{addr}/mcp")
}

// ---------------------------------------------------------------------------
// Client fixtures.
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Recorded {
    sampled_prompts: Arc<Mutex<Vec<String>>>,
    elicitations: Arc<Mutex<Vec<String>>>,
    progress: Arc<Mutex<Vec<ProgressNotificationParam>>>,
    logging: Arc<Mutex<Vec<String>>>,
    tool_changed: Arc<Mutex<usize>>,
}

// ---------------------------------------------------------------------------
/// Client declaring sampling + elicitation + roots and answering them.
#[derive(Clone, Default)]
struct CapableClient {
    rec: Recorded,
}

impl ClientHandler for CapableClient {
    async fn create_message(
        &self,
        params: CreateMessageRequestParam,
        _context: RequestContext<RoleClient>,
    ) -> Result<CreateMessageResult, ErrorData> {
        let prompt = params
            .messages
            .first()
            .map(|m| content_text(&m.content))
            .unwrap_or_default();
        self.rec
            .sampled_prompts
            .lock()
            .unwrap()
            .push(prompt.clone());
        Ok(CreateMessageResult {
            model: "relay-test-model".into(),
            stop_reason: Some(CreateMessageResult::STOP_REASON_END_TURN.into()),
            message: SamplingMessage {
                role: Role::Assistant,
                content: Content::text(format!("sampled:{prompt}")),
            },
        })
    }

    async fn create_elicitation(
        &self,
        request: CreateElicitationRequestParam,
        _context: RequestContext<RoleClient>,
    ) -> Result<CreateElicitationResult, ErrorData> {
        self.rec
            .elicitations
            .lock()
            .unwrap()
            .push(request.message.clone());
        Ok(CreateElicitationResult {
            action: ElicitationAction::Accept,
            content: Some(json!({"answer": "relay-answer"})),
        })
    }

    async fn list_roots(
        &self,
        _context: RequestContext<RoleClient>,
    ) -> Result<ListRootsResult, ErrorData> {
        Ok(ListRootsResult {
            roots: vec![Root {
                uri: "file:///workspace".into(),
                name: Some("ws".into()),
            }],
        })
    }

    async fn on_progress(
        &self,
        params: ProgressNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        self.rec.progress.lock().unwrap().push(params);
    }

    async fn on_logging_message(
        &self,
        params: LoggingMessageNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        self.rec
            .logging
            .lock()
            .unwrap()
            .push(serde_json::to_string(&params.data).unwrap_or_default());
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        *self.rec.tool_changed.lock().unwrap() += 1;
    }

    fn get_info(&self) -> ClientInfo {
        ClientInfo {
            protocol_version: rmcp::model::ProtocolVersion::LATEST,
            capabilities: ClientCapabilities::builder()
                .enable_sampling()
                .enable_elicitation()
                .enable_roots()
                .build(),
            client_info: Implementation {
                name: "relay-test-client".into(),
                title: None,
                version: "0".into(),
                icons: None,
                website_url: None,
            },
        }
    }
}

/// Client declaring no capabilities: sampling must fail cleanly downstream.
#[derive(Clone, Default)]
struct IncapableClient;

impl ClientHandler for IncapableClient {
    fn get_info(&self) -> ClientInfo {
        ClientInfo {
            protocol_version: rmcp::model::ProtocolVersion::LATEST,
            capabilities: ClientCapabilities::default(),
            client_info: Implementation {
                name: "relay-test-client".into(),
                title: None,
                version: "0".into(),
                icons: None,
                website_url: None,
            },
        }
    }
}

// ---------------------------------------------------------------------------
// FMCP fixture: two relay upstreams behind the inbound service, one session
// granting both servers.
// ---------------------------------------------------------------------------

fn record(id: &str, slug: &str, url: String) -> McpServerRecord {
    McpServerRecord {
        id: id.into(),
        slug: slug.into(),
        name: slug.into(),
        transport: Transport::StreamableHttp,
        url: Some(url),
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        auth_mode: AuthMode::None,
        auth_config: AuthConfig::default(),
        enabled: true,
        created_at: "2026-12-09T00:00:00Z".into(),
        updated_at: "2026-12-09T00:00:00Z".into(),
        verified_at: None,
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    _store: Store,
    manager: Arc<UpstreamManager<fmcp_store::McpServersRepo>>,
    account_one: String,
    ct: CancellationToken,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let crypto = Arc::new(Crypto::from_raw_key([7u8; 32]));
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    let registry = fmcp_store::McpServersRepo::new(store.pool().clone(), crypto.clone());

    let ct = CancellationToken::new();
    let url1 = spawn_relay_upstream(ct.clone(), "one").await;
    let url2 = spawn_relay_upstream(ct.clone(), "two").await;
    // A plain echo upstream keeps the fixture honest about tool listing.
    let _echo = spawn_echo_http(CancellationToken::new(), None).await;
    let rec1 = record("id-one", "one", url1);
    let rec2 = record("id-two", "two", url2);
    registry.insert(&rec1).await.unwrap();
    registry.insert(&rec2).await.unwrap();
    let accounts = fmcp_store::AccountsRepo::new(store.pool().clone(), crypto.clone());
    let account_one = accounts
        .primary_for_server(&rec1.id)
        .await
        .unwrap()
        .expect("primary account auto-created")
        .id;

    let oauth = Arc::new(test_support::oauth_flow(
        InMemoryBackend::default(),
        PendingAuthRegistry::new(),
        None,
    ));
    let manager = Arc::new(test_support::upstream_manager(registry, crypto, oauth));
    let mct = CancellationToken::new();
    manager.start_all(mct.clone()).await;
    wait_for_tools(&manager, &rec1.id).await;
    wait_for_tools(&manager, &rec2.id).await;

    Fixture {
        _dir: dir,
        _store: store,
        manager,
        account_one,
        ct,
    }
}

async fn wait_for_tools<R: ServerRepo>(manager: &UpstreamManager<R>, server_id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if manager
            .tools(server_id)
            .is_some_and(|s| !s.tools.is_empty())
        {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "tools never cached");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn grant_all(server_id: &str) -> ResolvedGrant {
    ResolvedGrant {
        target: CoreTarget::Server(server_id.into()),
        server_id: None,
        account_id: None,
        tool_pattern: None,
        mode: CoreMode::All,
    }
}

/// Bind the inbound streamable service (union scope granting both upstreams).
async fn spawn_inbound(fx: &Fixture) -> String {
    let (url, _first) = spawn_inbound_with_handler(fx).await;
    url
}

/// Like [`spawn_inbound`], but hands back the first session's handler so
/// a test can tear that session down while one of its calls is still in
/// flight.
type CapturedHandler = InboundHandler<fmcp_store::McpServersRepo>;

async fn spawn_inbound_with_handler(fx: &Fixture) -> (String, Arc<Mutex<Option<CapturedHandler>>>) {
    let scope = ResolvedScope::Union {
        grants: vec![grant_all("id-one"), grant_all("id-two")],
        rules: Vec::new(),
    };
    let deps = Arc::new(InboundDeps {
        upstreams: fx.manager.clone(),
        scope,
        sessions_active: None,
        gateway_sink: Arc::new(fmcp_core::events::NoopGatewaySink),
    });
    let first: Arc<Mutex<Option<CapturedHandler>>> = Arc::new(Mutex::new(None));
    let first_slot = first.clone();
    let service = streamable_service_reaping(
        move || {
            let handler = InboundHandler::new((*deps).clone());
            let mut guard = first_slot.lock().unwrap();
            if guard.is_none() {
                *guard = Some(handler.clone());
            }
            Ok(handler)
        },
        Arc::new(|_| {}),
    );
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ct = fx.ct.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    (format!("http://{addr}/mcp"), first)
}

async fn connect_client<H>(handler: H, url: &str) -> RunningService<RoleClient, H>
where
    H: ClientHandler,
{
    let transport = StreamableHttpClientTransport::with_client(
        reqwest::Client::new(),
        StreamableHttpClientTransportConfig::with_uri(url),
    );
    tokio::time::timeout(TIMEOUT, handler.serve(transport))
        .await
        .expect("initialize timed out")
        .expect("client initialize failed")
}

fn result_text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .map(|c| serde_json::to_string(c).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" ")
}

async fn call_tool(
    peer: &Peer<RoleClient>,
    exposed: &str,
    arguments: serde_json::Value,
) -> Result<CallToolResult, String> {
    let param = CallToolRequestParam {
        name: exposed.to_owned().into(),
        arguments: Some(arguments.as_object().cloned().unwrap_or_default()),
    };
    match tokio::time::timeout(TIMEOUT, peer.call_tool(param)).await {
        Ok(Ok(r)) => Ok(r),
        Ok(Err(e)) => Err(format!("call failed: {e}")),
        Err(_) => Err("call timed out (relay hang)".into()),
    }
}

async fn wait_until(mut pred: impl FnMut() -> bool, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if pred() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what} never arrived"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn one_upstream_sampling_reaches_client() {
    let fx = fixture().await;
    let url = spawn_inbound(&fx).await;
    let client = CapableClient::default();
    let rec = client.rec.clone();
    let service = connect_client(client, &url).await;

    let result = call_tool(
        service.peer(),
        "__one__sample_u_ask",
        json!({"text": "hello"}),
    )
    .await
    .expect("sample call");
    let text = result_text(&result);
    assert!(
        text.contains("one:sampled:hello"),
        "upstream must receive the client's sampled text: {text}"
    );
    let prompts = rec.sampled_prompts.lock().unwrap().clone();
    assert!(
        prompts.iter().any(|p| p == "hello"),
        "client must see the upstream prompt: {prompts:?}"
    );
}

#[tokio::test]
async fn two_upstreams_sampling_same_session_both_answered() {
    let fx = fixture().await;
    let url = spawn_inbound(&fx).await;
    let client = CapableClient::default();
    let rec = client.rec.clone();
    let service = connect_client(client, &url).await;
    let peer = service.peer().clone();

    // Both upstreams sample on the same inbound session, overlapping in
    // flight: ids must be remapped per upstream and answers must not cross.
    let (r1, r2) = tokio::join!(
        call_tool(
            &peer,
            "__one__sample_u_wait",
            json!({"text": "prompt-one", "delay_ms": 250}),
        ),
        call_tool(
            &peer,
            "__two__sample_u_wait",
            json!({"text": "prompt-two", "delay_ms": 250}),
        ),
    );
    let t1 = result_text(&r1.expect("one call"));
    let t2 = result_text(&r2.expect("two call"));
    assert!(
        t1.contains("one:sampled:prompt-one"),
        "one must get its own answer: {t1}"
    );
    assert!(
        t2.contains("two:sampled:prompt-two"),
        "two must get its own answer: {t2}"
    );
    let prompts = rec.sampled_prompts.lock().unwrap().clone();
    assert!(prompts.iter().any(|p| p == "prompt-one"), "{prompts:?}");
    assert!(prompts.iter().any(|p| p == "prompt-two"), "{prompts:?}");
}

#[tokio::test]
async fn client_without_sampling_capability_gets_clean_error() {
    let fx = fixture().await;
    let url = spawn_inbound(&fx).await;
    let service = connect_client(IncapableClient, &url).await;

    // Must answer (abstract error), never hang or panic.
    let param = CallToolRequestParam {
        name: "__one__sample_u_ask".into(),
        arguments: Some(json!({"text": "hello"}).as_object().unwrap().clone()),
    };
    let outcome = tokio::time::timeout(TIMEOUT, service.peer().call_tool(param)).await;
    let outcome = outcome.expect("sampling call must not hang");
    match outcome {
        Err(rmcp::service::ServiceError::McpError(e)) => {
            assert_eq!(e.code.0, -32603, "abstracted error: {e:?}");
            assert_eq!(e.message, "upstream protocol error", "abstracted: {e:?}");
            assert!(e.data.is_none(), "no detail on the client path: {e:?}");
        }
        other => panic!("expected abstracted protocol error, got {other:?}"),
    }
}

#[tokio::test]
async fn elicitation_and_roots_reach_client() {
    let fx = fixture().await;
    let url = spawn_inbound(&fx).await;
    let client = CapableClient::default();
    let rec = client.rec.clone();
    let service = connect_client(client, &url).await;

    let elicited = call_tool(
        service.peer(),
        "__one__elicit_u_ask",
        json!({"text": "your answer?"}),
    )
    .await
    .expect("elicit call");
    let text = result_text(&elicited);
    assert!(
        text.contains("relay-answer"),
        "upstream must receive the elicited content: {text}"
    );
    assert!(
        text.contains("accept"),
        "upstream must receive accept action: {text}"
    );
    assert_eq!(
        rec.elicitations.lock().unwrap().clone(),
        vec!["your answer?".to_string()]
    );

    let roots = call_tool(service.peer(), "__two__roots_u_ask", json!({}))
        .await
        .expect("roots call");
    let text = result_text(&roots);
    assert!(
        text.contains("file:///workspace"),
        "upstream must receive client roots: {text}"
    );
}

#[tokio::test]
async fn tool_list_changed_progress_and_logging_forwarded() {
    let fx = fixture().await;
    let url = spawn_inbound(&fx).await;
    let client = CapableClient::default();
    let rec = client.rec.clone();
    let service = connect_client(client, &url).await;

    // Client sends its own progress token; it must reach the inbound
    // client unchanged (never remapped to an upstream-side token).
    let mut meta = Meta::new();
    meta.set_progress_token(ProgressToken(rmcp::model::NumberOrString::String(
        "tok-abc".into(),
    )));
    let options = PeerRequestOptions {
        timeout: Some(TIMEOUT),
        meta: Some(meta),
    };
    let request = rmcp::model::ClientRequest::CallToolRequest(Request::new(CallToolRequestParam {
        name: "__one__notify_u_all".into(),
        arguments: Some(serde_json::Map::new()),
    }));
    let handle = service
        .peer()
        .send_cancellable_request(request, options)
        .await
        .expect("send call");
    let response = tokio::time::timeout(TIMEOUT, handle.await_response())
        .await
        .expect("notify call must not hang")
        .expect("notify response");
    let rmcp::model::ServerResult::CallToolResult(result) = response else {
        panic!("expected call result, got {response:?}");
    };
    assert!(
        result_text(&result).contains("notified"),
        "notify result: {:?}",
        result.content
    );

    let rec_progress = rec.clone();
    wait_until(
        move || !rec_progress.progress.lock().unwrap().is_empty(),
        "progress notification",
    )
    .await;
    let rec_changed = rec.clone();
    wait_until(
        move || *rec_changed.tool_changed.lock().unwrap() >= 1,
        "tool list changed notification",
    )
    .await;
    let rec_logging = rec.clone();
    wait_until(
        move || !rec_logging.logging.lock().unwrap().is_empty(),
        "logging notification",
    )
    .await;

    let progress = rec.progress.lock().unwrap().clone();
    assert_eq!(progress.len(), 1, "exactly one progress: {progress:?}");
    assert_eq!(
        serde_json::to_value(&progress[0].progress_token).unwrap(),
        json!("tok-abc"),
        "progress token must not be remapped: {progress:?}"
    );
    assert_eq!(progress[0].progress, 0.5);
    let logging = rec.logging.lock().unwrap().clone();
    assert!(
        logging.iter().any(|l| l.contains("hello-log")),
        "upstream logging forwarded: {logging:?}"
    );
}

#[tokio::test]
async fn torn_down_session_forgets_progress_token_through_its_sink() {
    let fx = fixture().await;
    let (url, first) = spawn_inbound_with_handler(&fx).await;
    let service = connect_client(CapableClient::default(), &url).await;

    let mut meta = Meta::new();
    meta.set_progress_token(ProgressToken(rmcp::model::NumberOrString::String(
        "tok-leak".into(),
    )));
    let options = PeerRequestOptions {
        timeout: Some(TIMEOUT),
        meta: Some(meta),
    };
    let request = rmcp::model::ClientRequest::CallToolRequest(Request::new(CallToolRequestParam {
        name: "__one__sample_u_wait".into(),
        arguments: Some(
            json!({"text": "hold", "delay_ms": 2000})
                .as_object()
                .cloned()
                .expect("object"),
        ),
    }));
    let handle = service
        .peer()
        .send_cancellable_request(request, options)
        .await
        .expect("send call");

    let handler = {
        let guard = first.lock().unwrap();
        guard.clone().expect("session created")
    };
    let relay = handler.relay();
    // Wait until the call has registered its token on the layer-2 sink.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let sink = loop {
        if let Some(candidate) = relay.debug_layer2_sink(&fx.account_one).await
            && candidate.registered_progress_tokens() == 1
        {
            break candidate;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "token never registered on the layer-2 sink"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    // Force the inbound session's teardown while the call is in flight:
    // `peers` is drained and the layer-2 transport is cancelled, so the
    // post-call `session_for` lookup in the old cleanup path found none.
    handler.close().await;
    let _ = tokio::time::timeout(TIMEOUT, handle.await_response())
        .await
        .expect("in-flight call must finish after teardown");

    wait_until(
        move || sink.registered_progress_tokens() == 0,
        "progress token forgotten through the sink that registered it",
    )
    .await;
}
