//! Test fixture binary: in-process STDIO echo upstream.
//!
//! Built only under `--features test-fixtures` (`[[bin]]` in
//! `crates/fmcp-mcp/Cargo.toml`). Speaks MCP over stdio with one `echo`
//! tool: returns the `text` argument verbatim. `--tools a,b,c` serves
//! that fixed tool set instead (the browser drive's multi-tool servers).

use clap::Parser;
use rmcp::{
    ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{Implementation, ServerCapabilities, ServerInfo},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct EchoArgs {
    /// text echoed back
    pub text: String,
}

#[derive(Clone)]
pub struct Echo {
    tool_router: ToolRouter<Self>,
}

impl Default for Echo {
    fn default() -> Self {
        Self::new()
    }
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

#[tool_handler(router = self.tool_router)]
impl rmcp::ServerHandler for Echo {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            capabilities: ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
            server_info: Implementation {
                name: "fmcp-test-echo-mcp".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Fixture CLI: `--tools a,b,c` selects a fixed tool set; absent serves `echo`.
#[derive(Debug, Parser)]
struct FixtureArgs {
    /// Comma-separated tool names served instead of the default `echo` tool.
    #[arg(long, value_delimiter = ',')]
    tools: Option<Vec<String>>,
}

/// Tool names from `--tools a,b,c`, when the flag is present.
fn tools_arg() -> Option<Vec<String>> {
    FixtureArgs::parse()
        .tools
        .map(|names| names.into_iter().filter(|name| !name.is_empty()).collect())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if let Some(names) = tools_arg() {
        let running = fmcp_mcp::fixture::EchoN::new(names)
            .serve(rmcp::transport::stdio())
            .await?;
        running.waiting().await?;
        return Ok(());
    }
    let service = Echo::new();
    let running = service.serve(rmcp::transport::stdio()).await?;
    running.waiting().await?;
    Ok(())
}
