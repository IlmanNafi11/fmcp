//! Client error abstraction facade (plan 03 T18).
//!
//! The canonical mapping lives in `fmcp_mcp::inbound::errormap` — the
//! only crate allowed to use `rmcp` types — and is re-exported here so
//! `fmcp-server` handler code has one obvious import path. Nothing in
//! this crate constructs client-facing MCP errors itself.

pub use fmcp_mcp::inbound::errormap::client_rpc_error;
