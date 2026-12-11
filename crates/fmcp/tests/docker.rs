//! Docker packaging contract (plan 04, task 6): `Dockerfile`,
//! `.dockerignore`, `docker/entrypoint.sh`, Makefile `docker-build`.
//!
//! Static artifact checks plus a behavioral entrypoint run against a stub
//! `fmcp` binary on PATH — no Docker daemon required.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()))
}

#[test]
fn dockerfile_is_multi_stage_musl_with_embedded_ui() {
    let dockerfile = read("Dockerfile");
    let froms: Vec<&str> = dockerfile
        .lines()
        .filter(|l| l.trim_start().starts_with("FROM "))
        .collect();
    assert!(
        froms.len() >= 3,
        "expected UI + musl builder + final stages, FROM lines: {froms:?}"
    );
    assert!(dockerfile.contains("node:"), "UI build stage missing");
    assert!(dockerfile.contains("npm ci"), "pinned UI install missing");
    assert!(
        dockerfile.contains("--features embed-ui"),
        "binary must embed the UI"
    );
    assert!(
        dockerfile.contains("x86_64-unknown-linux-musl"),
        "static musl target missing"
    );
    assert!(dockerfile.contains("EXPOSE 8080"), "EXPOSE missing");
    assert!(
        dockerfile.contains("VOLUME") && dockerfile.contains("/data"),
        "data volume missing"
    );
    assert!(
        dockerfile.contains("HEALTHCHECK") && dockerfile.contains("health"),
        "HEALTHCHECK via `fmcp health` missing"
    );
    assert!(
        dockerfile.contains("entrypoint.sh"),
        "entrypoint script must be wired into the image"
    );
    assert!(
        dockerfile.contains("ENTRYPOINT") && dockerfile.contains("CMD"),
        "ENTRYPOINT/CMD missing"
    );
    assert!(
        dockerfile.contains(r#"CMD ["/fmcp", "serve", "--config", "/data/fmcp.toml"]"#),
        "default CMD must be the absolute binary path with /data/fmcp.toml"
    );
    assert!(
        dockerfile.contains("USER fmcp"),
        "runtime stage must drop to the unprivileged fmcp user"
    );
}

#[test]
fn dockerfile_stages_are_ordered_and_wired() {
    // Parse (not substring-match) the Dockerfile: stages must be
    // ui -> builder -> runtime in that order, every `COPY --from`
    // must reference an earlier stage, and the unprivileged USER may
    // only appear in the final runtime stage.
    let dockerfile = read("Dockerfile");
    let mut stages: Vec<(String, String)> = Vec::new(); // (alias, image)
    for line in dockerfile.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("FROM ") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let image = parts.next().expect("FROM image").to_string();
        let alias = match (parts.next(), parts.next()) {
            (Some("AS"), Some(name)) => name.to_string(),
            _ => String::new(),
        };
        stages.push((alias, image));
    }
    let aliases: Vec<&str> = stages.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(
        aliases,
        vec!["ui", "builder", ""],
        "stage order must be ui -> builder -> runtime, got {aliases:?}"
    );
    assert!(
        stages[0].1.starts_with("node:"),
        "ui stage must build on node, got {}",
        stages[0].1
    );
    assert!(
        stages[1].1.starts_with("rust:"),
        "builder stage must build on rust, got {}",
        stages[1].1
    );

    // Every COPY --from=<stage> must name a stage defined earlier.
    let mut defined: Vec<&str> = Vec::new();
    for line in dockerfile.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("FROM ") {
            let mut parts = rest.split_whitespace();
            let _ = parts.next();
            if let (Some("AS"), Some(name)) = (parts.next(), parts.next()) {
                defined.push(name);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("COPY --from=") {
            let from = rest.split_whitespace().next().expect("COPY --from value");
            assert!(
                defined.contains(&from),
                "COPY --from={from} references a stage not defined earlier: {defined:?}"
            );
        }
    }

    // USER fmcp (privilege drop) must appear exactly once, after the
    // last FROM — never in a build stage.
    let last_from = dockerfile
        .lines()
        .enumerate()
        .filter(|(_, l)| l.trim_start().starts_with("FROM "))
        .map(|(i, _)| i)
        .last()
        .expect("a FROM exists");
    let user_lines: Vec<usize> = dockerfile
        .lines()
        .enumerate()
        .filter(|(_, l)| l.trim() == "USER fmcp")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(user_lines.len(), 1, "exactly one USER fmcp line");
    assert!(
        user_lines[0] > last_from,
        "USER fmcp must be in the runtime stage (after last FROM)"
    );

    // Runtime stage must COPY the binary from the builder stage and use
    // the entrypoint script (not a shell-form CMD that drops signals).
    assert!(
        dockerfile.contains("COPY --from=builder"),
        "runtime must copy the binary from builder"
    );
    assert!(
        dockerfile.contains("COPY --from=ui /ui/dist"),
        "builder must receive the UI dist from the ui stage"
    );
}

#[test]
fn dockerignore_excludes_build_junk_and_secrets() {
    let ignore = read(".dockerignore");
    for needle in ["target", "node_modules", ".git"] {
        assert!(
            ignore
                .lines()
                .any(|l| l.trim() == needle || l.trim().ends_with(&format!("/{needle}"))),
            ".dockerignore must exclude {needle}"
        );
    }
    // Secrets that must never enter the build context (COPY . . in the
    // builder stage): env files, the app's own key/SQLite state, TLS /
    // SSH private keys. A leak here bakes credentials into an image layer.
    for needle in [
        ".env",
        ".env.*",
        "secret.key",
        "*.sqlite",
        "*.sqlite3",
        "*.db-journal",
        "*.pem",
        "*.key",
        "id_rsa*",
        "id_ed25519*",
    ] {
        assert!(
            ignore.lines().any(|l| l.trim() == needle),
            ".dockerignore must exclude {needle}"
        );
    }
}

#[test]
fn makefile_has_docker_build_target() {
    let makefile = read("Makefile");
    assert!(
        makefile.contains("docker-build:"),
        "Makefile lacks a docker-build target"
    );
    assert!(
        makefile.contains("docker build"),
        "docker-build must invoke `docker build`"
    );
}

/// Write a stub `fmcp` that records argv and the `--config` file contents.
#[cfg(unix)]
fn write_stub(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let stub = dir.join("fmcp");
    std::fs::write(
        &stub,
        "#!/bin/sh\n\
         printf '%s\n' \"$@\" > \"$FMCP_STUB_LOG_ARGS\"\n\
         prev=\"\"\n\
         for a in \"$@\"; do\n\
         \x20 if [ \"$prev\" = \"--config\" ]; then cat \"$a\" > \"$FMCP_STUB_LOG_CONFIG\" 2>/dev/null || true; fi\n\
         \x20 prev=\"$a\"\n\
         done\n",
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn run_entrypoint(
    data_dir: &Path,
    stub_dir: &Path,
    args: &[&str],
) -> (std::process::Output, PathBuf, PathBuf) {
    let args_log = data_dir.join("stub-args.log");
    let cfg_log = data_dir.join("stub-config.log");
    let path = format!(
        "{}:{}",
        stub_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new("sh")
        .arg(root().join("docker/entrypoint.sh"))
        .args(args)
        .env("FMCP_DATA_DIR", data_dir)
        .env("FMCP_STUB_LOG_ARGS", &args_log)
        .env("FMCP_STUB_LOG_CONFIG", &cfg_log)
        .env("PATH", path)
        .output()
        .unwrap();
    (out, args_log, cfg_log)
}

#[cfg(unix)]
#[test]
fn entrypoint_writes_default_config_and_execs_fmcp() {
    use std::os::unix::fs::PermissionsExt;
    let entrypoint = root().join("docker/entrypoint.sh");
    assert!(entrypoint.exists(), "docker/entrypoint.sh missing");
    let mode = std::fs::metadata(&entrypoint).unwrap().permissions().mode();
    assert_ne!(mode & 0o111, 0, "entrypoint.sh must be executable");

    let syntax = Command::new("sh")
        .args(["-n"])
        .arg(&entrypoint)
        .output()
        .unwrap();
    assert!(syntax.status.success(), "entrypoint.sh fails `sh -n`");

    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let stub_dir = dir.path().join("bin");
    std::fs::create_dir_all(&stub_dir).unwrap();
    write_stub(&stub_dir);

    let config = data_dir.join("fmcp.toml");
    let config_arg = config.to_str().unwrap().to_owned();
    let stub_bin = stub_dir.join("fmcp").to_string_lossy().into_owned();
    let (out, args_log, cfg_log) = run_entrypoint(
        &data_dir,
        &stub_dir,
        &[&stub_bin, "serve", "--config", &config_arg],
    );
    assert!(
        out.status.success(),
        "entrypoint failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let recorded_args = std::fs::read_to_string(&args_log).unwrap();
    assert!(recorded_args.contains("serve"), "args: {recorded_args}");
    assert!(recorded_args.contains("--config"), "args: {recorded_args}");

    let recorded_config = std::fs::read_to_string(&cfg_log).unwrap();
    assert!(
        recorded_config.contains("0.0.0.0:8080"),
        "default config must listen on all interfaces: {recorded_config}"
    );
    assert!(
        recorded_config.contains(&data_dir.display().to_string()),
        "default config must point data_dir at the data dir: {recorded_config}"
    );
}

#[cfg(unix)]
#[test]
fn entrypoint_preserves_existing_config() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let stub_dir = dir.path().join("bin");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&stub_dir).unwrap();
    write_stub(&stub_dir);

    let config = data_dir.join("fmcp.toml");
    let sentinel = "sentinel = \"operator-owned\"\n";
    let config_arg = config.to_string_lossy().into_owned();
    std::fs::write(&config, sentinel).unwrap();
    let stub_bin = stub_dir.join("fmcp").to_string_lossy().into_owned();
    let (out, _, _) = run_entrypoint(
        &data_dir,
        &stub_dir,
        &[&stub_bin, "serve", "--config", &config_arg],
    );
    assert!(
        out.status.success(),
        "entrypoint failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        sentinel,
        "existing config must not be overwritten"
    );
}

/// Stub trio for the root-upgrade branch: `id` reports uid 0 (so the
/// script takes the migration path), `chown`/`su` record their argv to
/// `$FMCP_STUB_LOG_CALLS` in invocation order instead of acting.
#[cfg(unix)]
fn write_root_stubs(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    for (name, body) in [
        ("id", "#!/bin/sh\nprintf '0\\n'\n"),
        (
            "chown",
            "#!/bin/sh\nprintf 'chown %s\\n' \"$*\" >> \"$FMCP_STUB_LOG_CALLS\"\n",
        ),
        (
            "su",
            "#!/bin/sh\nprintf 'su %s\\n' \"$*\" >> \"$FMCP_STUB_LOG_CALLS\"\n",
        ),
    ] {
        let stub = dir.join(name);
        std::fs::write(&stub, body).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn entrypoint_root_start_migrates_volume_before_dropping_privileges() {
    let dir = tempfile::tempdir().unwrap();
    // Simulate a pre-USER root-owned volume: data dir with an existing
    // secret.key but no config yet.
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::write(data_dir.join("secret.key"), "root-owned-secret").unwrap();
    let stub_dir = dir.path().join("bin");
    std::fs::create_dir_all(&stub_dir).unwrap();
    write_stub(&stub_dir);
    write_root_stubs(&stub_dir);

    let calls_log = data_dir.join("stub-calls.log");
    let path = format!(
        "{}:{}",
        stub_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let stub_bin = stub_dir.join("fmcp").to_string_lossy().into_owned();
    let out = Command::new("sh")
        .arg(root().join("docker/entrypoint.sh"))
        .args([&stub_bin, "serve"])
        .env("FMCP_DATA_DIR", &data_dir)
        .env("FMCP_STUB_LOG_CALLS", &calls_log)
        .env("FMCP_STUB_LOG_ARGS", data_dir.join("stub-args.log"))
        .env("FMCP_STUB_LOG_CONFIG", data_dir.join("stub-config.log"))
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "root entrypoint failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let calls = std::fs::read_to_string(&calls_log).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    // 1. The recursive migration chown runs first (before anything else
    //    touches the volume), with symlink dereferencing disabled.
    assert!(
        lines.first().is_some_and(|l| l.starts_with("chown -R")),
        "first call must be the recursive chown: {calls}"
    );
    assert!(
        lines[0].contains("--no-dereference"),
        "recursive chown must not follow symlinks: {calls}"
    );
    assert!(
        lines[0].contains(&data_dir.display().to_string()),
        "recursive chown must target the data dir: {calls}"
    );
    // 2. The config file itself is chowned after being written.
    let config_chown = lines
        .iter()
        .position(|l| l.starts_with("chown") && l.contains("fmcp.toml"))
        .expect("config chown must run");
    assert!(config_chown > 0, "config chown must follow the -R chown");
    // 3. Privilege drop via su is the LAST call, targeting fmcp, and the
    //    server exec happens only through it.
    let last = lines.last().expect("calls recorded");
    assert!(last.starts_with("su fmcp"), "su must be last: {calls}");
    assert!(last.contains("exec"), "su must exec the server: {calls}");

    // Default config was written for the migrated volume.
    let config = std::fs::read_to_string(data_dir.join("fmcp.toml")).unwrap();
    assert!(config.contains("0.0.0.0:8080"), "config: {config}");
    // The pre-existing root-owned secret survived untouched.
    assert_eq!(
        std::fs::read_to_string(data_dir.join("secret.key")).unwrap(),
        "root-owned-secret"
    );
}

#[cfg(unix)]
#[test]
fn entrypoint_root_start_preserves_existing_config() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let config_path = data_dir.join("fmcp.toml");
    let sentinel = "sentinel = \"operator-owned\"\n";
    std::fs::write(&config_path, sentinel).unwrap();
    let stub_dir = dir.path().join("bin");
    std::fs::create_dir_all(&stub_dir).unwrap();
    write_stub(&stub_dir);
    write_root_stubs(&stub_dir);

    let calls_log = data_dir.join("stub-calls.log");
    let path = format!(
        "{}:{}",
        stub_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let stub_bin = stub_dir.join("fmcp").to_string_lossy().into_owned();
    let out = Command::new("sh")
        .arg(root().join("docker/entrypoint.sh"))
        .args([&stub_bin, "serve"])
        .env("FMCP_DATA_DIR", &data_dir)
        .env("FMCP_STUB_LOG_CALLS", &calls_log)
        .env("FMCP_STUB_LOG_ARGS", data_dir.join("stub-args.log"))
        .env("FMCP_STUB_LOG_CONFIG", data_dir.join("stub-config.log"))
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "root entrypoint failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        sentinel,
        "operator config must never be overwritten, even on the root path"
    );
    let calls = std::fs::read_to_string(&calls_log).unwrap();
    assert!(
        calls
            .lines()
            .last()
            .is_some_and(|l| l.starts_with("su fmcp")),
        "privilege drop must still happen last: {calls}"
    );
}
