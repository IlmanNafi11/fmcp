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
/// (only when present) + managed defaults (runtime `bin/` prepend,
/// per-server `HOME`/`TMPDIR`) + record env entries, which win last.
/// Parent vars are injected so tests can assert filtering without
/// mutating process env; production passes `std::env::vars().collect()`.
pub fn child_env_for(
    managed_bin: Option<&std::path::Path>,
    per_server_home: Option<&std::path::Path>,
    parent: &[(String, String)],
    rec_env: &std::collections::BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = parent
        .iter()
        .filter(|(k, _)| ENV_WHITELIST.contains(&k.as_str()))
        .cloned()
        .collect();
    // Managed defaults: prepend the runtime bin to PATH and isolate
    // HOME/TMPDIR per server. The two are independent: a missing home
    // (root-level runtime dir) must not silently drop the PATH prepend
    // that lets managed siblings (npx -> node) find each other.
    // record env below wins on conflict.
    let set = |out: &mut Vec<(String, String)>, k: &str, v: String| {
        if let Some(slot) = out.iter_mut().find(|(ek, _)| ek == k) {
            slot.1 = v;
        } else {
            out.push((k.to_string(), v));
        }
    };
    if let Some(bin) = managed_bin {
        let parent_path = out
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.clone());
        let joined = match parent_path {
            Some(p) if !p.is_empty() => format!("{}:{p}", bin.display()),
            _ => bin.display().to_string(),
        };
        set(&mut out, "PATH", joined);
    }
    if let Some(home) = per_server_home {
        set(&mut out, "HOME", home.display().to_string());
        set(&mut out, "TMPDIR", home.join("tmp").display().to_string());
    }
    for (k, v) in rec_env {
        if let Some(slot) = out.iter_mut().find(|(ek, _)| ek == k) {
            slot.1.clone_from(v);
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    out
}

pub fn child_env(
    parent: &[(String, String)],
    rec_env: &std::collections::BTreeMap<String, String>,
) -> Vec<(String, String)> {
    child_env_for(None, None, parent, rec_env)
}

pub async fn connect(
    rec: &McpServerRecord,
    _secrets: &AuthSecrets,
    ct: CancellationToken,
) -> Result<UpstreamConnection, UpstreamError> {
    connect_wrapped(rec, ct, RelayClient::new(), None).await
}

// Caller-supplied relay (layer-1 wiring): the caller installs the
// `tools/list_changed` hook on this relay. `runtime` resolves the
// command before spawn (None = host/PATH only, still Config on miss).
pub async fn connect_wrapped(
    rec: &McpServerRecord,
    ct: CancellationToken,
    relay: RelayClient,
    runtime: Option<&crate::connect::runtime::RuntimeService>,
) -> Result<UpstreamConnection, UpstreamError> {
    use crate::connect::runtime::ResolvedCommand;

    let command = rec
        .command
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| UpstreamError::Config("stdio requires command".into()))?;

    // Resolve BEFORE spawn; never fall through to spawning the bare
    // record command after a failed resolution.
    let resolved = match runtime {
        Some(svc) => {
            svc.resolve_command_scoped_ct(command, Some(&rec.id), ct.clone())
                .await?
        }
        None => resolve_host_only(command)?,
    };

    let program = match &resolved {
        ResolvedCommand::HostPath(p) => p.clone(),
        ResolvedCommand::Managed { program, .. } => program.clone(),
    };

    let mut cmd = Command::new(&program);
    cmd.args(&rec.args).env_clear();
    let parent: Vec<(String, String)> = std::env::vars().collect();
    let env = match (&resolved, runtime) {
        (ResolvedCommand::Managed { bin_dir, .. }, Some(svc)) => {
            let home = svc.per_server_home(&rec.id);
            if let Some(home) = &home {
                std::fs::create_dir_all(home.join("tmp")).map_err(|e| {
                    UpstreamError::Unavailable(format!("create stdio home {}: {e}", home.display()))
                })?;
            }
            child_env_for(Some(bin_dir), home.as_deref(), &parent, &rec.env)
        }
        _ => child_env(&parent, &rec.env),
    };
    cmd.envs(env);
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

/// Host-only resolution for callers without a `RuntimeService`:
/// operator path as-is, else first `PATH` hit. A miss is `Config`
/// naming the command — the bare name is never spawned unchecked.
fn resolve_host_only(
    command: &str,
) -> Result<crate::connect::runtime::ResolvedCommand, UpstreamError> {
    use crate::connect::runtime::ResolvedCommand;
    if command.contains('/') {
        let p = std::path::PathBuf::from(command);
        return if p.is_file() {
            Ok(ResolvedCommand::HostPath(p))
        } else {
            Err(UpstreamError::Config(format!(
                "command '{command}' not found at the given path"
            )))
        };
    }
    let dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(hit) = dirs.iter().map(|d| d.join(command)).find(|p| p.is_file()) {
        return Ok(ResolvedCommand::HostPath(hit));
    }
    Err(UpstreamError::Config(format!(
        "command '{command}' not on PATH and no managed runtime is configured"
    )))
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

    fn get<'a>(env: &'a [(String, String)], k: &str) -> Option<&'a str> {
        env.iter().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn host_hit_keeps_todays_environment_exactly() {
        let parent = vec![
            ("PATH".into(), "/usr/bin".into()),
            ("HOME".into(), "/home/op".into()),
        ];
        let env = child_env_for(None, None, &parent, &std::collections::BTreeMap::new());
        assert_eq!(get(&env, "HOME"), Some("/home/op"));
        assert_eq!(get(&env, "PATH"), Some("/usr/bin"));
        assert_eq!(get(&env, "TMPDIR"), None);
    }

    #[test]
    fn managed_spawn_prepends_bin_and_isolates_home() {
        let parent = vec![
            ("PATH".into(), "/usr/bin".into()),
            ("HOME".into(), "/data".into()),
            ("FMCP_SECRET_KEY".into(), "top-secret".into()),
        ];
        let env = child_env_for(
            Some(std::path::Path::new(
                "/data/runtimes/x86_64-musl/node/26.15.0/bin",
            )),
            Some(std::path::Path::new("/data/stdio-homes/srv-1")),
            &parent,
            &std::collections::BTreeMap::new(),
        );
        assert_eq!(
            get(&env, "PATH"),
            Some("/data/runtimes/x86_64-musl/node/26.15.0/bin:/usr/bin")
        );
        assert_eq!(get(&env, "HOME"), Some("/data/stdio-homes/srv-1"));
        assert_eq!(get(&env, "TMPDIR"), Some("/data/stdio-homes/srv-1/tmp"));
        assert_eq!(get(&env, "FMCP_SECRET_KEY"), None);
    }

    #[test]
    fn record_env_still_wins_over_managed_defaults() {
        let rec_env =
            std::collections::BTreeMap::from([("HOME".to_string(), "/custom".to_string())]);
        let parent = vec![("FMCP_SECRET_KEY".into(), "top-secret".into())];
        let env = child_env_for(
            Some(std::path::Path::new("/rt/bin")),
            Some(std::path::Path::new("/h")),
            &parent,
            &rec_env,
        );
        assert!(env.iter().any(|(k, v)| k == "HOME" && v == "/custom"));
        assert!(!env.iter().any(|(k, _)| k == "FMCP_SECRET_KEY"));
        assert_eq!(get(&env, "PATH"), Some("/rt/bin"));
    }

    #[tokio::test]
    async fn unresolvable_command_maps_to_config_not_unavailable() {
        let svc = crate::connect::runtime::RuntimeService::host_only();
        let err = svc
            .resolve_command("definitely-not-a-binary-xyz")
            .await
            .unwrap_err();
        assert_eq!(
            err.client_code(),
            "upstream_config_error",
            "must park, not retry"
        );
        assert!(
            err.detail().contains("definitely-not-a-binary-xyz"),
            "detail names the command: {}",
            err.detail()
        );
    }

    #[test]
    fn resolve_host_only_missing_path_is_config() {
        let err = resolve_host_only("/no/such/bin/fmcp-xyz").unwrap_err();
        assert_eq!(err.client_code(), "upstream_config_error");
        assert!(
            err.detail().contains("not found at the given path"),
            "{}",
            err.detail()
        );
    }

    #[test]
    fn resolve_host_only_missing_bare_name_is_config() {
        let err = resolve_host_only("definitely-not-a-binary-xyz-abc").unwrap_err();
        assert_eq!(err.client_code(), "upstream_config_error");
        assert!(err.detail().contains("not on PATH"), "{}", err.detail());
    }
}
