//! In-process echo MCP upstream for integration tests.
//!
//! Keeps every `rmcp` type inside `fmcp-mcp`: callers only see the bound URL
//! and a cancellation token. The optional required header lets tests verify
//! that stored API keys are actually sent (401 → `needs_reauth`).

use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{tool, tool_router};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

/// Echo upstream whose served tool set is exactly `echo`.
#[derive(Clone)]
pub struct Echo {
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EchoArgs {
    /// text echoed back
    pub text: String,
}

#[tool_router]
impl Echo {
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
        }
    }

    #[tool(description = "echoes the text argument back")]
    fn echo(&self, Parameters(args): Parameters<EchoArgs>) -> String {
        args.text
    }
}

impl Default for Echo {
    fn default() -> Self {
        Self::new()
    }
}

#[rmcp::tool_handler(router = self.tool_router)]
impl rmcp::ServerHandler for Echo {
    fn get_info(&self) -> rmcp::model::ServerInfo {
        rmcp::model::ServerInfo {
            capabilities: rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .build(),
            ..Default::default()
        }
    }
}

/// 401 unless the request carries `name: value`; everything else passes.
async fn require_header(
    State(required): State<(String, String)>,
    req: Request,
    next: Next,
) -> Response {
    let ok = req
        .headers()
        .get(required.0.as_str())
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == required.1);
    if ok {
        next.run(req).await
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

/// Bind an in-process Streamable HTTP echo upstream on an ephemeral port.
/// `required_header = Some((name, value))` makes every request without that
/// exact header get a 401.
pub async fn spawn_echo_http(
    ct: CancellationToken,
    required_header: Option<(String, String)>,
) -> String {
    let service: StreamableHttpService<Echo, LocalSessionManager> = StreamableHttpService::new(
        || Ok(Echo::new()),
        Default::default(),
        StreamableHttpServerConfig {
            stateful_mode: true,
            sse_keep_alive: Some(Duration::from_secs(15)),
        },
    );
    let mut router = axum::Router::new().nest_service("/mcp", service);
    if let Some((name, value)) = required_header {
        router = router.layer(axum::middleware::from_fn_with_state(
            (name, value),
            require_header,
        ));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move { ct.cancelled_owned().await })
            .await;
    });
    format!("http://{addr}/mcp")
}
