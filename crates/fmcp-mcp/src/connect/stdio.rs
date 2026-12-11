//! STDIO connector: `TokioChildProcess` + env from the record.

use rmcp::transport::TokioChildProcess;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use super::{AuthSecrets, RelayClient, UpstreamConnection, map_init_error};
use crate::error::UpstreamError;
use crate::types::McpServerRecord;

/// Parent variables whitelisted into a stdio child. Everything else
/// (notably `FMCP_SECRET_KEY`) stays out of the child environment.
const ENV_WHITELIST: [&str; 6] = ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL", "TERM"];

/// Build the child environment: cleared slate + whitelisted parent vars
/// (only when present) + record env entries, which win on conflict.
/// Parent vars are injected so tests can assert filtering without
/// mutating process env; production passes `std::env::vars().collect()`.
pub fn child_env(
    parent: &[(String, String)],
    rec_env: &std::collections::BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = parent
        .iter()
        .filter(|(k, _)| ENV_WHITELIST.contains(&k.as_str()))
        .cloned()
        .collect();
    for (k, v) in rec_env {
        if let Some(slot) = out.iter_mut().find(|(ek, _)| ek == k) {
            slot.1.clone_from(v);
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    out
}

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
    cmd.args(&rec.args).env_clear();
    let parent: Vec<(String, String)> = std::env::vars().collect();
    cmd.envs(child_env(&parent, &rec.env));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_env_whitelists_parent_and_record_wins() {
        let parent = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("HOME".to_string(), "/home/x".to_string()),
            ("FMCP_SECRET_KEY".to_string(), "top-secret".to_string()),
            ("SOME_OTHER_SECRET".to_string(), "nope".to_string()),
        ];
        let mut rec_env = std::collections::BTreeMap::new();
        rec_env.insert("FOO".to_string(), "bar".to_string());
        rec_env.insert("PATH".to_string(), "/opt/bin".to_string());
        let env = child_env(&parent, &rec_env);
        let get = |k: &str| env.iter().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str());
        assert_eq!(get("FMCP_SECRET_KEY"), None, "secret leaked: {env:?}");
        assert_eq!(get("SOME_OTHER_SECRET"), None);
        assert_eq!(get("FOO"), Some("bar"));
        assert_eq!(get("HOME"), Some("/home/x"));
        assert_eq!(get("PATH"), Some("/opt/bin"), "record env must win");
    }

    #[test]
    fn child_env_omits_absent_whitelist_vars() {
        let parent = vec![("FMCP_SECRET_KEY".to_string(), "top-secret".into())];
        let env = child_env(&parent, &std::collections::BTreeMap::new());
        assert!(env.is_empty(), "{env:?}");
    }
}
