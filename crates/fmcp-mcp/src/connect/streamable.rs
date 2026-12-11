//! Streamable HTTP connector: `reqwest` client with default headers +
//! `StreamableHttpClientTransport`.

use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};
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
        .ok_or_else(|| UpstreamError::Config("streamable http requires url".into()))?;
    let url = apply_query_api_key(rec, secrets, url);
    let client = match shared_client {
        Some(c) => c,
        None => build_reqwest_client(rec, secrets, allow_cidrs)?,
    };
    let config = StreamableHttpClientTransportConfig::with_uri(url);
    let transport = StreamableHttpClientTransport::with_client(client, config);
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

use rmcp::ServiceExt;
