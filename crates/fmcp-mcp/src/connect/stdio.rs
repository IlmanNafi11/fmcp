//! STDIO connector: `TokioChildProcess` + env from the record.

use rmcp::transport::TokioChildProcess;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use super::{AuthSecrets, RelayClient, UpstreamConnection, map_init_error};
use crate::error::UpstreamError;
use crate::types::McpServerRecord;

pub async fn connect(
    rec: &McpServerRecord,
    _secrets: &AuthSecrets,
    ct: CancellationToken,
) -> Result<UpstreamConnection, UpstreamError> {
    connect_wrapped(rec, ct, RelayClient::new()).await
}

// Caller-supplied relay (layer-1 wiring): the caller installs the
// `tools/list_changed` hook on this relay.
pub async fn connect_wrapped(
    rec: &McpServerRecord,
    ct: CancellationToken,
    relay: RelayClient,
) -> Result<UpstreamConnection, UpstreamError> {
    let command = rec
        .command
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| UpstreamError::Config("stdio requires command".into()))?;

    let mut cmd = Command::new(command);
    cmd.args(&rec.args).envs(rec.env.clone());
    // TokioChildProcess::new installs piped stdin/stdout and inherited
    // stderr by default; no further wiring needed.
    let transport = TokioChildProcess::new(cmd)
        .map_err(|e| UpstreamError::Unavailable(format!("spawn {command}: {e}")))?;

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
