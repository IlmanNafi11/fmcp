//! STDIO connector: `TokioChildProcess` + env from the record.

use rmcp::transport::TokioChildProcess;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use super::{RelayClient, UpstreamConnection, map_init_error};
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
/// Drop empty PATH components: an empty component means the
/// child's cwd to execvp-style lookups, silently widening command
/// resolution to the working directory. Applied to BOTH the
/// inherited parent PATH and record-env PATH (ship #6 round 2):
/// `record env wins last` must not reintroduce the cwd hole the
/// parent filter closes — an administrator-authored `"::"` PATH
/// is still a cwd lookup for the child.
fn filter_path_components(value: &str) -> String {
    value
        .split(':')
        .filter(|c| !c.is_empty())
        .collect::<Vec<_>>()
        .join(":")
}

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
    for slot in out.iter_mut() {
        if slot.0 == "PATH" {
            slot.1 = filter_path_components(&slot.1);
        }
    }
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
        // Record-env PATH gets the same empty-component filter as
        // the parent PATH (ship #6 round 2): admin-authored, but an
        // empty component is still a cwd lookup for the child.
        let v = if k == "PATH" {
            filter_path_components(v)
        } else {
            v.clone()
        };
        if let Some(slot) = out.iter_mut().find(|(ek, _)| ek == k) {
            slot.1 = v;
        } else {
            out.push((k.clone(), v));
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

/// Managed-spawn environment: create the per-server home (failure is
/// `Unavailable`, so the supervisor backs off instead of spawning
/// with a broken `HOME`) and layer the managed defaults over the
/// parent environment. Pulled out of `connect_wrapped` so the
/// home-create failure and the sibling-preserving prepend are
/// unit-testable without a real spawn.
fn managed_env(
    svc: &crate::connect::runtime::RuntimeService,
    server_id: &str,
    bin_dir: &std::path::Path,
    parent: &[(String, String)],
    rec_env: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<(String, String)>, UpstreamError> {
    let home = svc.per_server_home(server_id);
    if let Some(home) = &home {
        ensure_private_stdio_home(home)?;
    }
    Ok(child_env_for(
        Some(bin_dir),
        home.as_deref(),
        parent,
        rec_env,
    ))
}

/// Create (or verify) the per-server stdio home chain at mode 0700,
/// refusing any symlinked component. The home is the child's
/// `HOME`/`TMPDIR` and accumulates caches/credentials the child
/// writes there; process-umask (typically 0755) would expose it to
/// every other OS user on a multi-user host, and `create_dir_all`
/// happily follows a pre-planted symlink out of the data dir.
fn ensure_private_stdio_home(home: &std::path::Path) -> Result<(), UpstreamError> {
    let unavailable = |e: std::io::Error| {
        UpstreamError::Unavailable(format!("create stdio home {}: {e}", home.display()))
    };
    let tmp = home.join("tmp");
    // Create missing ancestors one component at a time (starting at
    // the first existing ancestor): a bare `create(home)` fails when
    // `stdio-homes/` does not exist yet, and `create_dir_all` would
    // follow a pre-planted symlink in any component.
    let mut chain: Vec<&std::path::Path> = Vec::new();
    let mut cursor: Option<&std::path::Path> = Some(home);
    while let Some(p) = cursor {
        chain.push(p);
        cursor = p.parent();
    }
    chain.reverse();
    // Refuse any existing symlinked (or non-directory) ancestor:
    // creating below it would follow the link out of the data dir.
    // (`exists()` follows links, so check with symlink_metadata.)
    for p in &chain {
        match std::fs::symlink_metadata(p) {
            Ok(md) if md.file_type().is_symlink() || !md.is_dir() => {
                return Err(UpstreamError::Unavailable(format!(
                    "create stdio home {}: {} is not a plain directory; refusing to use it",
                    home.display(),
                    p.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(unavailable(e)),
        }
    }
    // Skip the contiguous existing prefix (root down to the deepest
    // existing ancestor); everything after it is missing and gets
    // created below, one component at a time.
    let start = chain
        .iter()
        .take_while(|p| std::fs::symlink_metadata(p).is_ok())
        .count()
        .min(chain.len());
    for dir in &chain[start..] {
        // A concurrent connect may have created this component after
        // the prefix scan; EEXIST is fine, and an existing dir is
        // verified by the loop below.
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            match std::fs::DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(unavailable(e)),
            }
        }
        #[cfg(not(unix))]
        match std::fs::create_dir(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(unavailable(e)),
        }
    }
    for dir in [home, &tmp] {
        match std::fs::symlink_metadata(dir) {
            Ok(md) if md.file_type().is_symlink() || !md.is_dir() => {
                return Err(UpstreamError::Unavailable(format!(
                    "stdio home {} is not a plain directory; refusing to use it",
                    dir.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt as _;
                    std::fs::DirBuilder::new()
                        .mode(0o700)
                        .create(dir)
                        .map_err(unavailable)?;
                }
                #[cfg(not(unix))]
                std::fs::create_dir(dir).map_err(unavailable)?;
            }
            Err(e) => return Err(unavailable(e)),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(unavailable)?;
        }
    }
    Ok(())
}

// NOTE: there is deliberately no `connect` shortcut that passes
// `runtime: None` here — callers must name a `RuntimeService`
// (host-only when that is the intent) so managed resolution cannot
// be silently bypassed. Reach this module through
// `Connector::connect_with`, which threads the service through.

// Caller-supplied relay (layer-1 wiring): the caller installs the
// `tools/list_changed` hook on this relay. `runtime` resolves the
// command before spawn. `None` is host/PATH-only resolution (still
// `Config` on miss) and is reserved for in-crate/test paths that
// explicitly want host-only semantics; production entry points pass
// `Some(&svc)`.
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
            managed_env(svc, &rec.id, bin_dir, &parent, &rec.env)?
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
/// Exec-bit semantics match the managed/probe paths (`is_executable_file`
/// via a host-only service): a non-executable file is *not* a hit, so
/// it parks as `Config` instead of spawn-failing into an
/// `Unavailable` retry loop.
fn resolve_host_only(
    command: &str,
) -> Result<crate::connect::runtime::ResolvedCommand, UpstreamError> {
    use crate::connect::runtime::{ResolvedCommand, RuntimeService};
    if command.contains('/') {
        let p = std::path::PathBuf::from(command);
        return if crate::connect::runtime::is_executable_file_pub(&p) {
            Ok(ResolvedCommand::HostPath(p))
        } else {
            Err(UpstreamError::Config(format!(
                "command '{command}' not found at the given path"
            )))
        };
    }
    let dirs = RuntimeService::host_path_dirs();
    if let Some(hit) = dirs
        .iter()
        .map(|d| d.join(command))
        .find(|p| crate::connect::runtime::is_executable_file_pub(p))
    {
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

    #[test]
    fn child_env_filters_empty_path_components() {
        // Ship #5: resolve drops empty PATH components, but the
        // inherited parent PATH was forwarded verbatim to the
        // child, whose own execvp lookups treat empty as cwd.
        // The assembled child PATH must never carry one.
        let parent = vec![("PATH".into(), ":/usr/bin::/bin:".into())];
        let env = child_env_for(None, None, &parent, &std::collections::BTreeMap::new());
        assert_eq!(get(&env, "PATH"), Some("/usr/bin:/bin"));
        let env = child_env_for(
            Some(std::path::Path::new("/rt/bin")),
            None,
            &parent,
            &std::collections::BTreeMap::new(),
        );
        assert_eq!(get(&env, "PATH"), Some("/rt/bin:/usr/bin:/bin"));
        // A PATH of only separators collapses to nothing (no entry
        // may survive as an empty component); with a managed bin
        // the prepend alone remains.
        let only = vec![("PATH".into(), "::".into())];
        let env = child_env_for(
            Some(std::path::Path::new("/rt/bin")),
            None,
            &only,
            &std::collections::BTreeMap::new(),
        );
        assert_eq!(get(&env, "PATH"), Some("/rt/bin"));
        // Ship #6 round 2: only-separators WITHOUT a managed bin
        // collapses to an empty PATH slot — no residual empty
        // component may survive as a cwd lookup.
        let env = child_env_for(None, None, &only, &std::collections::BTreeMap::new());
        assert_eq!(get(&env, "PATH"), Some(""));
        // Record-env PATH is filtered identically (ship #6 round
        // 2): `record wins last` must not reintroduce cwd.
        let mut rec_env = std::collections::BTreeMap::new();
        rec_env.insert("PATH".to_string(), ":/opt/tool::/usr/bin:".to_string());
        let env = child_env_for(None, None, &parent, &rec_env);
        assert_eq!(get(&env, "PATH"), Some("/opt/tool:/usr/bin"));
    }

    #[test]
    fn child_env_for_bin_without_home_keeps_sibling_prepend() {
        // Managed bin, no home (root-level service): the PATH prepend
        // must survive — npx -> node sibling lookup depends on it.
        let parent = vec![("PATH".into(), "/usr/bin".into())];
        let env = child_env_for(
            Some(std::path::Path::new("/rt/bin")),
            None,
            &parent,
            &std::collections::BTreeMap::new(),
        );
        assert_eq!(get(&env, "PATH"), Some("/rt/bin:/usr/bin"));
        assert_eq!(get(&env, "HOME"), None);
        assert_eq!(get(&env, "TMPDIR"), None);
    }

    #[test]
    fn child_env_for_home_without_bin_isolates_home_only() {
        // Home isolated, no managed bin: PATH stays the parent's, but
        // HOME/TMPDIR still point at the per-server home.
        let parent = vec![
            ("PATH".into(), "/usr/bin".into()),
            ("HOME".into(), "/home/op".into()),
        ];
        let env = child_env_for(
            None,
            Some(std::path::Path::new("/data/stdio-homes/srv-1")),
            &parent,
            &std::collections::BTreeMap::new(),
        );
        assert_eq!(get(&env, "PATH"), Some("/usr/bin"));
        assert_eq!(get(&env, "HOME"), Some("/data/stdio-homes/srv-1"));
        assert_eq!(get(&env, "TMPDIR"), Some("/data/stdio-homes/srv-1/tmp"));
    }

    #[test]
    #[cfg(unix)]
    fn resolve_host_only_hits_executable_and_rejects_non_executable() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("tool");
        std::fs::write(&bin, b"x").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o644)).unwrap();
        // Operator path without the exec bit: Config, not a bare
        // spawn that would fail into an Unavailable retry loop.
        let err = resolve_host_only(bin.to_str().unwrap()).unwrap_err();
        assert_eq!(err.client_code(), "upstream_config_error");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        match resolve_host_only(bin.to_str().unwrap()).unwrap() {
            crate::connect::runtime::ResolvedCommand::HostPath(p) => assert_eq!(p, bin),
            other => panic!("executable path must resolve HostPath, got {other:?}"),
        }
    }

    #[test]
    fn empty_command_is_config_everywhere() {
        // An empty record command must park as Config via every
        // resolution surface — never spawn an empty program name.
        let err = resolve_host_only("").unwrap_err();
        assert_eq!(err.client_code(), "upstream_config_error");
        assert!(err.detail().contains("not on PATH"), "{}", err.detail());
    }

    #[tokio::test]
    async fn empty_command_via_service_is_config() {
        let dir = tempfile::tempdir().unwrap();
        let svc = crate::connect::runtime::RuntimeService::for_test_enabled(dir.path());
        let err = svc.resolve_command("").await.unwrap_err();
        assert_eq!(err.client_code(), "upstream_config_error");
        assert!(err.detail().contains("not on PATH"), "{}", err.detail());
    }

    #[cfg(unix)]
    #[test]
    fn stdio_home_symlinked_ancestor_is_refused() {
        // Pre-planted symlink at any home-chain component must be
        // refused: creating/writing under it would follow the link
        // out of the data dir into wherever the attacker pointed.
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let homes = dir.path().join("stdio-homes");
        std::os::unix::fs::symlink(&outside, &homes).unwrap();
        let err = ensure_private_stdio_home(&homes.join("srv-1"))
            .expect_err("symlinked ancestor refused");
        assert_eq!(err.client_code(), "upstream_unavailable", "{err:?}");
        assert!(
            err.detail().contains("not a plain directory"),
            "{}",
            err.detail()
        );
        assert!(
            !outside.join("srv-1").exists(),
            "nothing may be created through the planted symlink"
        );
    }

    #[cfg(unix)]
    #[test]
    fn stdio_home_symlinked_home_dir_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let homes = dir.path().join("stdio-homes");
        std::fs::create_dir_all(&homes).unwrap();
        std::os::unix::fs::symlink(&outside, homes.join("srv-1")).unwrap();
        let err = ensure_private_stdio_home(&homes.join("srv-1"))
            .expect_err("symlinked home dir refused");
        assert_eq!(err.client_code(), "upstream_unavailable", "{err:?}");
    }

    #[test]
    fn managed_env_home_create_failure_is_unavailable() {
        // Parent of the runtime root is a regular file: per-server
        // homes live under that parent (`stdio-homes/<id>` sibling of
        // the root), so `create_dir_all` must fail, and managed_env
        // surfaces Unavailable (back off) — not a silent host HOME
        // fallback and not a panic. This is the same seam
        // `connect_wrapped` uses for managed spawns.
        let dir = tempfile::tempdir().unwrap();
        let file_parent = dir.path().join("data-file");
        std::fs::write(&file_parent, b"x").unwrap();
        let file_root = file_parent.join("runtimes");
        let svc = crate::connect::runtime::RuntimeService::for_test(
            &file_root,
            true,
            crate::connect::runtime::Arch::X86_64,
            crate::connect::runtime::Libc::Musl,
        );
        let parent = vec![("PATH".into(), "/usr/bin".into())];
        let err = managed_env(
            &svc,
            "srv-1",
            std::path::Path::new("/rt/bin"),
            &parent,
            &std::collections::BTreeMap::new(),
        )
        .unwrap_err();
        assert_eq!(
            err.client_code(),
            "upstream_unavailable",
            "home-create failure must back off, got {err:?}"
        );
        assert!(
            err.detail().contains("create stdio home"),
            "{}",
            err.detail()
        );
    }
}
