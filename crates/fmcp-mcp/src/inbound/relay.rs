//! Server-initiated relay (plan 03 T19): upstream sampling, elicitation
//! and roots requests are forwarded to the inbound client's peer.
//!
//! Each layer-2 session gets one [`RelayDelegate`] bound to this inbound
//! session's client peer. rmcp assigns fresh request ids per peer, so two
//! upstreams sampling on one inbound session never collide: the id space
//! is remapped by rmcp itself, and every answer returns on its own
//! session's delegate future.
//!
//! Capability gate: a client that did not declare sampling/elicitation/
//! roots in `initialize` gets a clean `-32603` decline here, instead of a
//! request it never agreed to receive (or a hang). The error answers the
//! upstream, never the client, so the T18 errormap does not apply here.
//!
//! Unlike `errormap.rs` this module constructs `ErrorData` directly: its
//! errors travel to the upstream peer, not to the FMCP client (same
//! exemption as `connect.rs` in the T18 source scan).

use rmcp::model::{
    CreateElicitationRequestParam, CreateElicitationResult, CreateMessageRequestParam,
    CreateMessageResult, ErrorCode, ErrorData, ListRootsResult,
};
use rmcp::service::ServiceError;
use rmcp::{Peer, RoleServer};

use crate::connect::{RelayDelegate, RelayRequest};

/// Build the delegate carrying upstream server-initiated requests to
/// `client_peer`. Capability checks read the peer's declared `ClientInfo`.
pub fn client_relay_delegate(client_peer: Peer<RoleServer>) -> RelayDelegate {
    RelayDelegate::new(move |req: RelayRequest| {
        let peer = client_peer.clone();
        async move {
            match req {
                RelayRequest::CreateMessage(value) => relay_create_message(&peer, value).await,
                RelayRequest::CreateElicitation(value) => {
                    relay_create_elicitation(&peer, value).await
                }
                RelayRequest::ListRoots => relay_list_roots(&peer).await,
            }
        }
    })
}

fn peer_capabilities(peer: &Peer<RoleServer>) -> Option<rmcp::model::ClientCapabilities> {
    peer.peer_info().map(|info| info.capabilities.clone())
}

fn unsupported(what: &str) -> ErrorData {
    ErrorData::new(
        ErrorCode::INTERNAL_ERROR,
        format!("client does not support {what}"),
        None,
    )
}

fn service_to_mcp(e: ServiceError) -> ErrorData {
    match e {
        ServiceError::McpError(m) => m,
        _other => ErrorData::new(ErrorCode::INTERNAL_ERROR, "client request failed", None),
    }
}

async fn relay_create_message(
    peer: &Peer<RoleServer>,
    value: serde_json::Value,
) -> Result<serde_json::Value, ErrorData> {
    let supported = peer_capabilities(peer).is_some_and(|c| c.sampling.is_some());
    if !supported {
        return Err(unsupported("sampling"));
    }
    let params: CreateMessageRequestParam =
        serde_json::from_value(value).map_err(|_| unsupported("sampling"))?;
    let result: CreateMessageResult = peer.create_message(params).await.map_err(service_to_mcp)?;
    serde_json::to_value(&result).map_err(|_| unsupported("sampling"))
}

async fn relay_create_elicitation(
    peer: &Peer<RoleServer>,
    value: serde_json::Value,
) -> Result<serde_json::Value, ErrorData> {
    let supported = peer_capabilities(peer).is_some_and(|c| c.elicitation.is_some());
    if !supported {
        return Err(unsupported("elicitation"));
    }
    let params: CreateElicitationRequestParam =
        serde_json::from_value(value).map_err(|_| unsupported("elicitation"))?;
    let result: CreateElicitationResult = peer
        .create_elicitation(params)
        .await
        .map_err(service_to_mcp)?;
    serde_json::to_value(&result).map_err(|_| unsupported("elicitation"))
}

async fn relay_list_roots(peer: &Peer<RoleServer>) -> Result<serde_json::Value, ErrorData> {
    let supported = peer_capabilities(peer).is_some_and(|c| c.roots.is_some());
    if !supported {
        return Err(unsupported("roots"));
    }
    let result: ListRootsResult = peer.list_roots().await.map_err(service_to_mcp)?;
    serde_json::to_value(&result).map_err(|_| unsupported("roots"))
}
