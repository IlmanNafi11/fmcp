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
fn dockerignore_excludes_build_junk() {
    let ignore = read(".dockerignore");
    for needle in ["target", "node_modules", ".git"] {
        assert!(
            ignore
                .lines()
                .any(|l| l.trim() == needle || l.trim().ends_with(&format!("/{needle}"))),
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
