//! Legacy SSE connector: `SseClientTransport::start_with_client` with a
//! reqwest client carrying default headers.

use rmcp::transport::sse_client::{SseClientConfig, SseClientTransport};
use tokio_util::sync::CancellationToken;

use super::{
    AuthSecrets, RelayClient, UpstreamConnection, apply_query_api_key, build_reqwest_client,
    map_init_error,
};
use crate::error::UpstreamError;
use crate::types::McpServerRecord;

pub async fn connect(
    rec: &McpServerRecord,
    secrets: &AuthSecrets,
    ct: CancellationToken,
) -> Result<UpstreamConnection, UpstreamError> {
    connect_wrapped(rec, secrets, ct, RelayClient::new(), None, &[]).await
}

pub async fn connect_wrapped(
    rec: &McpServerRecord,
    secrets: &AuthSecrets,
    ct: CancellationToken,
    relay: RelayClient,
    shared_client: Option<reqwest::Client>,
    allow_cidrs: &[(std::net::IpAddr, u8)],
) -> Result<UpstreamConnection, UpstreamError> {
    let url = rec
        .url
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .ok_or_else(|| UpstreamError::Config("sse requires url".into()))?;
    let url = apply_query_api_key(rec, secrets, url);
    let client = match shared_client {
        Some(c) => c,
        None => build_reqwest_client(rec, secrets, allow_cidrs)?,
    };
    let config = SseClientConfig {
        sse_endpoint: url.into(),
        ..Default::default()
    };
    let transport = match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        SseClientTransport::start_with_client(client, config),
    )
    .await
    {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return Err(map_sse_error(&e)),
        Err(_) => return Err(UpstreamError::Unavailable("connect timed out".into())),
    };
    match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        relay.clone().serve_with_ct(transport, ct.clone()),
    )
    .await
    {
        Ok(Ok(service)) => Ok(UpstreamConnection::new(service, rec.id.clone(), ct)),
        Ok(Err(e)) => Err(map_init_error(&e, None)),
        Err(_) => Err(UpstreamError::Unavailable("connect timed out".into())),
    }
}

fn map_sse_error(
    e: &rmcp::transport::sse_client::SseTransportError<reqwest::Error>,
) -> UpstreamError {
    use rmcp::transport::sse_client::SseTransportError as E;
    match e {
        E::Client(err) => {
            if let Some(status) = err.status()
                && (status.as_u16() == 401 || status.as_u16() == 403)
            {
                return UpstreamError::AuthRequired(format!("http {status}"));
            }
            UpstreamError::Unavailable(format!("{err}"))
        }
        E::UnexpectedEndOfStream => UpstreamError::Unavailable("sse stream ended".into()),
        E::Sse(_) | E::Io(_) => UpstreamError::Unavailable("sse transport error".into()),
        E::UnexpectedContentType(_) | E::InvalidUri(_) | E::InvalidUriParts(_) => {
            UpstreamError::Protocol("bad sse endpoint".into())
        }
        // An `auth`-feature error is a rejected credential exchange, not a
        // reachability problem; everything else without a status is a dead
        // transport and must stay retryable (`Unavailable`).
        E::Auth(_) => UpstreamError::AuthRequired("sse auth failed".into()),
    }
}

use rmcp::ServiceExt;
