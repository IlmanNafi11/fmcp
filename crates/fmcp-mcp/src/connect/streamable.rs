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
    let url = rec
        .url
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .ok_or_else(|| UpstreamError::Config("streamable http requires url".into()))?;
    let url = apply_query_api_key(rec, secrets, url);
    let client = build_reqwest_client(rec, secrets)?;
    let config = StreamableHttpClientTransportConfig::with_uri(url);
    let transport = StreamableHttpClientTransport::with_client(client, config);
    let relay = RelayClient::new();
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
