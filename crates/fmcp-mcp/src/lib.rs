//! `fmcp-mcp`: upstream MCP domain types and error mapping.
//!
//! This is the only crate allowed to depend on the pinned `rmcp` SDK
//! (connectors land in T9). Types here are JSON-own so `rmcp` types never
//! leak to `fmcp-server`/`fmcp-store`/clients.

pub mod auth;
pub mod connect;
pub mod error;
#[cfg(feature = "test-fixtures")]
pub mod fixture;
pub mod inbound;
pub mod manager;
pub mod stdio_bridge;
pub mod types;
