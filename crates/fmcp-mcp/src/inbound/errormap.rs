//! Client error abstraction (plan 03 T18): the single exit point for
//! upstream failures leaving toward an MCP client.
//!
//! Every `UpstreamError` category maps to a fixed JSON-RPC `-32603`
//! message with no `data`; the raw detail is logged server-side only and
//! never interpolated into the client message. This module is the only
//! place that constructs client-facing `ErrorData` on the inbound path
//! (enforced by `fmcp-server`'s `mcp_error_abstraction` source-scan test;
//! the `-32601` method-not-found sentinel for unlisted tools stays in
//! the handler).

use rmcp::model::{ErrorCode, ErrorData};

use crate::error::UpstreamError;

/// Stable category for an upstream failure (contracts §25 telemetry
/// messages), never the raw upstream detail.
pub fn error_category(e: &UpstreamError) -> &'static str {
    match e {
        UpstreamError::Unavailable(_) => "upstream unavailable",
        UpstreamError::AuthRequired(_) => "upstream authorization required",
        UpstreamError::Protocol(_) => "upstream protocol error",
        UpstreamError::Config(_) => "upstream configuration error",
    }
}

/// Map an upstream failure to the fixed client wire error for its category.
pub fn client_rpc_error(e: &UpstreamError) -> ErrorData {
    let message = error_category(e);
    tracing::warn!(
        code = e.client_code(),
        detail = e.detail(),
        "upstream error"
    );
    ErrorData::new(ErrorCode::INTERNAL_ERROR, message, None)
}
