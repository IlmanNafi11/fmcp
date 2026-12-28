//! Tests for the managed-runtime module, kept whole so every test name stays
//! `connect::runtime::tests::*` (the module split is a move, not a rename).

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::catalog::{Arch, ArchiveFormat, Libc, ManagedRuntime, catalog, runtime_for_command};
use super::fetch::{FetchError, Fetcher};
use super::install::{PendingInstall, finish_install, trash_path_for};
use super::layout::{PYTHON_SHIM_BODY, nonce_temp_path, write_create_new};
use super::service::{fetcher_or_disabled, new_fetch_semaphore, split_path_dirs};
use super::trust::{
    RootTrust, cache_root_trust, cache_root_trust_with_euid, normalize_test_root, restrict_dir_0700,
};
use super::{CommandAvailability, InstallError, ResolvedCommand, RuntimeConfig, RuntimeService};

fn write_file(path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
        // Fixture dirs must pass the chain-trust gate (no
        // group/other write bits): tighten every ancestor the
        // fixture creates, mirroring what finish_install does
        // for real installs. 0775-umask hosts would otherwise
        // seed a chain the gate itself refuses.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // Tighten from the leaf up to (and including) the
            // tempdir root: stop once the parent stops being
            // under the system temp dir the fixture lives in.
            let mut cur = Some(parent.to_path_buf());
            while let Some(dir) = cur {
                let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
                cur = dir.parent().and_then(|p| {
                    (p != Path::new("/tmp") && p != Path::new("/")).then(|| p.to_path_buf())
                });
            }
        }
    }
    std::fs::write(path, b"x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
    }
}

/// Seed a `.ok` marker the way `finish_install` does (0644, so
/// the file-trust gate accepts it on permissive-umask hosts).
fn write_ok_marker(path: &Path, digest: &str) {
    std::fs::write(path, format!("{digest}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644));
    }
}

fn service_in(root: &Path, enabled: bool, arch: Arch, libc: Libc) -> RuntimeService {
    RuntimeService::for_test(root, enabled, arch, libc)
}

#[test]
fn catalog_entries_are_pinned_to_official_https_assets() {
    let expected: &[(&str, &str, usize)] = &[
        ("node", "26.15.0", 3),
        ("uv", "0.13.15", 4),
        ("bun", "1.4.5", 4),
    ];
    assert_eq!(catalog().len(), expected.len());
    for (id, version, asset_count) in expected {
        let rt = catalog()
            .iter()
            .find(|r| r.id == *id)
            .unwrap_or_else(|| panic!("missing runtime {id}"));
        assert_eq!(rt.version, *version, "{id}");
        assert_eq!(rt.assets.len(), *asset_count, "{id}");
    }
    assert!(
        catalog().iter().all(|r| r.id != "deno"),
        "deno is host-only (no musl build) and must not be in the catalog"
    );
    for rt in catalog() {
        assert_ne!(rt.version, "latest", "{}", rt.id);
        for a in rt.assets {
            assert_eq!(a.sha256.len(), 64, "{}", a.url);
            assert!(a.sha256.chars().all(|c| c.is_ascii_hexdigit()), "{}", a.url);
            assert!(a.url.starts_with("https://"), "{}", a.url);
            assert!(!a.hosts.is_empty(), "{}", a.url);
            assert!(
                a.url.contains(rt.version),
                "{} not pinned to {}",
                a.url,
                rt.version
            );
            let host = a
                .url
                .strip_prefix("https://")
                .unwrap()
                .split('/')
                .next()
                .unwrap();
            assert!(
                a.hosts.contains(&host),
                "{} host {host} not allowlisted",
                a.url
            );
        }
    }
}

#[test]
fn node_has_no_arm64_musl_asset() {
    let node = catalog().iter().find(|r| r.id == "node").unwrap();
    assert!(
        node.assets
            .iter()
            .all(|a| !(a.arch == Arch::Aarch64 && a.libc == Libc::Musl)),
        "a fabricated arm64-musl entry would 404 at fetch time"
    );
}

#[test]
fn launcher_names_map_to_runtimes_and_paths_never_do() {
    for cmd in ["npx", "npm", "node"] {
        assert_eq!(
            runtime_for_command(cmd).map(|r| r.id),
            Some("node"),
            "{cmd}"
        );
    }
    for cmd in ["uv", "uvx", "python", "python3"] {
        assert_eq!(runtime_for_command(cmd).map(|r| r.id), Some("uv"), "{cmd}");
    }
    for cmd in ["bun", "bunx"] {
        assert_eq!(runtime_for_command(cmd).map(|r| r.id), Some("bun"), "{cmd}");
    }
    assert_eq!(runtime_for_command("/opt/bin/npx").map(|r| r.id), None);
    assert_eq!(runtime_for_command("my-server").map(|r| r.id), None);
    assert_eq!(runtime_for_command("deno").map(|r| r.id), None);
}

#[test]
fn probe_reports_missing_arch_asset_without_fetching() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::Aarch64, Libc::Musl);
    let st = svc.check_command_in("npx", &[]);
    assert_eq!(st.status, CommandAvailability::Missing);
    assert!(st.detail.contains("aarch64"), "{}", st.detail);
    assert!(st.detail.contains("musl"), "{}", st.detail);
    assert!(st.detail.contains("node"), "{}", st.detail);
    assert!(st.detail.contains("26.15.0"), "{}", st.detail);
}

#[test]
fn probe_reports_will_download_when_asset_exists_and_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
    let st = svc.check_command_in("npx", &[]);
    assert_eq!(st.status, CommandAvailability::Missing);
    assert!(st.detail.contains("npx"), "{}", st.detail);
    assert!(st.detail.contains("node"), "{}", st.detail);
    assert!(st.detail.contains("26.15.0"), "{}", st.detail);
    assert!(st.detail.contains("will download"), "{}", st.detail);
}

#[test]
fn probe_reports_downloads_disabled_when_disabled_and_not_cached() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl);
    let st = svc.check_command_in("npx", &[]);
    assert_eq!(st.status, CommandAvailability::Missing);
    assert!(st.detail.contains("disabled"), "{}", st.detail);

    let host_only = RuntimeService::host_only();
    let st = host_only.check_command_in("uvx", &[]);
    assert_eq!(st.status, CommandAvailability::Missing);
    assert!(st.detail.contains("uv"), "{}", st.detail);
}

#[test]
fn probe_reports_managed_only_with_digest_marker_and_launcher() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
    let install = dir.path().join("x86_64-musl").join("node").join("26.15.0");
    let launcher = install.join("bin").join("npx");
    let digest = catalog()
        .iter()
        .find(|r| r.id == "node")
        .unwrap()
        .asset(Arch::X86_64, Libc::Musl)
        .unwrap()
        .sha256;

    // Launcher without .ok: not installed.
    write_file(&launcher);
    let st = svc.check_command_in("npx", &[]);
    assert_eq!(st.status, CommandAvailability::Missing, "{}", st.detail);

    // Digest .ok + launcher: managed.
    write_ok_marker(&install.join(".ok"), digest);
    let st = svc.check_command_in("npx", &[]);
    assert_eq!(st.status, CommandAvailability::Managed, "{}", st.detail);

    // .ok without launcher: not managed.
    std::fs::remove_file(&launcher).unwrap();
    let st = svc.check_command_in("npx", &[]);
    assert_eq!(st.status, CommandAvailability::Missing, "{}", st.detail);
}

#[test]
fn probe_reports_host_from_path_dirs_and_path_commands() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
    let bin = dir.path().join("hostbin");
    write_file(&bin.join("npx"));

    let st = svc.check_command_in("npx", std::slice::from_ref(&bin));
    assert_eq!(st.status, CommandAvailability::Host, "{}", st.detail);

    let st = svc.check_command_in(bin.join("npx").to_str().unwrap(), &[]);
    assert_eq!(st.status, CommandAvailability::Host, "{}", st.detail);

    let missing_path: PathBuf = dir.path().join("nope").join("npx");
    let st = svc.check_command_in(missing_path.to_str().unwrap(), &[]);
    assert_eq!(st.status, CommandAvailability::Missing, "{}", st.detail);
    assert_eq!(
        st.detail, "not found at the given path",
        "path probes never echo the raw path"
    );
}

#[test]
fn probe_unknown_command_is_missing_with_curated_detail() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
    let st = svc.check_command_in("my-server", &[]);
    assert_eq!(st.status, CommandAvailability::Missing);
    assert!(st.detail.contains("my-server"), "{}", st.detail);
}

#[test]
fn command_availability_serializes_snake_case() {
    let json = |a: CommandAvailability| serde_json::to_string(&a).unwrap();
    assert_eq!(json(CommandAvailability::Host), "\"host\"");
    assert_eq!(json(CommandAvailability::Managed), "\"managed\"");
    assert_eq!(json(CommandAvailability::Missing), "\"missing\"");
}

fn tiny_uv_tar_gz() -> Vec<u8> {
    crate::connect::runtime::fetch::tiny_uv_tar_gz_for_test()
}

fn digest_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct CountingFetcher {
    calls: std::sync::atomic::AtomicUsize,
    body: Vec<u8>,
}

#[async_trait::async_trait]
impl Fetcher for CountingFetcher {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, FetchError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self.body.clone())
    }
}

#[tokio::test]
async fn resolve_prefers_path_host_then_managed() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);

    // Operator path command passes through as host.
    write_file(&dir.path().join("mybin").join("tool"));
    let p = dir.path().join("mybin").join("tool");
    match svc.resolve_command(p.to_str().unwrap()).await.unwrap() {
        ResolvedCommand::HostPath(got) => assert_eq!(got, p),
        other => panic!("path cmd must be HostPath, got {other:?}"),
    }

    // Missing path command -> Config naming it.
    let missing = dir.path().join("nope").join("tool");
    let err = svc
        .resolve_command(missing.to_str().unwrap())
        .await
        .unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error");
    assert!(err.detail().contains("tool"), "{}", err.detail());

    // Host-PATH hit wins over a managed cache hit (precedence is
    // asserted properly in `resolve_host_path_beats_managed_cache`;
    // here we only pin that a PATH hit short-circuits download).
    let host_bin = dir.path().join("hostbin2");
    write_file(&host_bin.join("uvx"));
    let resolved = svc
        .resolve_command_scoped_in("uvx", std::slice::from_ref(&host_bin), None, None)
        .await
        .unwrap();
    match resolved {
        ResolvedCommand::HostPath(got) => assert_eq!(got, host_bin.join("uvx")),
        other => panic!("host PATH must win, got {other:?}"),
    }
}

#[tokio::test]
async fn resolve_fetches_once_then_resolves_managed_python_shim() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc.set_expected_sha256_for_test(digest_hex(&body));

    // `python` on most hosts exists; use resolve_in with empty PATH
    // via the private helper to force the managed path.
    let resolved = svc.resolve_command_in("python3", &[]).await.unwrap();
    match &resolved {
        ResolvedCommand::Managed { program, bin_dir } => {
            assert_eq!(program, &bin_dir.join("python3"));
            assert!(program.is_file(), "shim written: {program:?}");
            let shim = std::fs::read_to_string(program).unwrap();
            assert!(shim.contains("uv"), "{shim}");
            assert!(shim.contains("bin"), "{shim}");
        }
        other => panic!("expected Managed, got {other:?}"),
    }
    assert_eq!(
        fetcher.calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "exactly one fetch"
    );
    // Second resolve hits cache: no refetch.
    let _ = svc.resolve_command_in("python3", &[]).await.unwrap();
    assert_eq!(fetcher.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    // check_command now reports managed (uvx launcher present in cache).
    assert_eq!(
        svc.check_command_in("uvx", &[]).status,
        CommandAvailability::Managed
    );
}

#[tokio::test]
async fn resolve_disabled_and_missing_is_config() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl);
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error");
    assert!(err.detail().contains("npx"), "{}", err.detail());
    let err = svc.resolve_command_in("my-server", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error");
    assert!(err.detail().contains("my-server"), "{}", err.detail());
}

#[test]
fn per_server_home_rejects_traversal_ids() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, true, Arch::X86_64, Libc::Musl);
    for bad in ["..", "a/b", "", "a\\b", ".", "/abs"] {
        assert_eq!(
            svc.per_server_home(bad),
            None,
            "server id {bad:?} must be rejected before any path join"
        );
    }
    assert_eq!(svc.per_server_home(&"x".repeat(129)), None);
    assert!(
        svc.per_server_home(&"x".repeat(128)).is_some(),
        "128-char id is the accepted boundary"
    );
}

#[cfg(test)]
fn service_without_arch(root: &Path) -> RuntimeService {
    let mut svc = service_in(root, true, Arch::X86_64, Libc::Musl);
    svc.arch = None;
    svc
}

#[tokio::test]
async fn arch_none_probe_and_resolve_report_unavailable_host() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_without_arch(dir.path());
    let st = svc.check_command_in("npx", &[]);
    assert_eq!(st.status, CommandAvailability::Missing, "{}", st.detail);
    assert!(
        st.detail
            .contains("not available for this host architecture"),
        "{}",
        st.detail
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error");
    assert!(
        err.detail()
            .contains("not available for this host architecture"),
        "{}",
        err.detail()
    );
}

#[cfg(unix)]
fn seed_valid_node_cache(svc: &RuntimeService) -> PathBuf {
    let rt = catalog().iter().find(|r| r.id == "node").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("npx"));
    let digest = rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256;
    let ok = install.join(".ok");
    std::fs::write(&ok, format!("{digest}\n")).unwrap();
    // Mirror finish_install: the file-trust gate refuses
    // group/other-writable `.ok` markers, so seed it 0644.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&ok, std::fs::Permissions::from_mode(0o644));
    }
    // `write_file` creates root/flavor parents under the host
    // umask; normalize the root so ordinary cache-hit tests model
    // a trusted cache. Refusal tests chmod afterwards.
    if let Some(root) = &svc.root {
        normalize_test_root(root);
    }
    install
}

#[cfg(unix)]
fn chmod_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
#[cfg(unix)]
async fn world_writable_root_is_never_executed_from_cache_hit() {
    // F1 regression: the cache-hit branch must enforce the trust
    // gate BEFORE returning Managed — a 0777 root with a forged
    // (public-digest) marker must not resolve for spawn, and the
    // probe must not report it ready either.
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    seed_valid_node_cache(&svc);
    chmod_mode(&root, 0o777);
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing,
        "probe must not bless an untrusted cache"
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(
        err.client_code(),
        "upstream_config_error",
        "world-writable root must park, not spawn: {err:?}"
    );
    let _ = std::fs::metadata(&root).unwrap().permissions().mode();
}

#[tokio::test]
#[cfg(unix)]
async fn group_writable_root_fails_closed_on_cache_hit_and_ensure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(&root, true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    // NOTE: no digest override on this service - the node cache
    // seed carries the real catalog digest. Ensure-refusal is
    // asserted on a second service with the uv override.
    seed_valid_node_cache(&svc);
    // 0775: group-writable must fail closed exactly like 0777 —
    // tightening to 0700 would bless binaries planted earlier.
    chmod_mode(&root, 0o775);
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error", "{err:?}");
    assert_eq!(
        fetcher.calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "refused trust decision must not fetch"
    );
    // ensure path (fresh service so the override cannot poison
    // the node-digest assertions above).
    let root2 = dir.path().join("runtimes2");
    let svc2 = service_in(&root2, true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc2.set_expected_sha256_for_test(digest_hex(&body));
    std::fs::create_dir_all(&root2).unwrap();
    chmod_mode(&root2, 0o775);
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let err = svc2
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, InstallError::Permanent(_)),
        "0775 root must be refused permanently, got {err:?}"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn symlinked_cache_root_is_refused_on_trust_paths() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real-runtimes");
    let svc_real = service_in(&real, false, Arch::X86_64, Libc::Musl);
    seed_valid_node_cache(&svc_real);
    chmod_mode(&real, 0o700);
    let link = dir.path().join("runtimes-link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let svc = service_in(&link, false, Arch::X86_64, Libc::Musl);
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing,
        "a symlinked cache root must never be trusted"
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error", "{err:?}");
}

#[cfg(unix)]
#[test]
fn foreign_owned_root_is_refused_via_euid_seam() {
    // Ownership branch of the F1 gate, proven through the seam:
    // a root owned by a different uid than the injected euid
    // refuses — the branch the mode/symlink tests cannot reach.
    use std::os::unix::fs::MetadataExt as _;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    std::fs::create_dir_all(&root).unwrap();
    chmod_mode(&root, 0o700);
    let owner = std::fs::symlink_metadata(&root).unwrap().uid();
    assert_eq!(
        cache_root_trust_with_euid(&root, None, Some(owner)),
        RootTrust::Trusted,
        "matching owner trusts"
    );
    match cache_root_trust_with_euid(&root, None, Some(owner.wrapping_add(1))) {
        RootTrust::Refused(reason) => {
            assert!(reason.contains("owned by uid"), "{reason}")
        }
        other => panic!("foreign-owned root must refuse, got {other:?}"),
    }
    // Undiscoverable euid (no /proc): owner check skipped, the
    // remaining mode+symlink gates still apply.
    assert_eq!(
        cache_root_trust_with_euid(&root, None, None),
        RootTrust::Trusted
    );
}

#[cfg(unix)]
#[test]
fn stat_error_on_root_is_refused_not_trusted() {
    // A stat failure other than NotFound (here: a path through a
    // regular file yields ENOTDIR) must fail closed as Refused —
    // never silently Trusted. NotFound stays NotInstalled.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a-file");
    std::fs::write(&file, b"x").unwrap();
    let root = file.join("runtimes");
    match cache_root_trust(&root) {
        RootTrust::Refused(reason) => {
            assert!(reason.contains("stat"), "{reason}")
        }
        other => panic!("stat error must refuse, got {other:?}"),
    }
    let missing = dir.path().join("does-not-exist");
    assert_eq!(cache_root_trust(&missing), RootTrust::NotInstalled);
}

#[tokio::test]
async fn tls_failure_degrades_to_disabled_fetcher() {
    // Production degradation seam: a failed TLS client build
    // yields a fetcher that refuses permanently (host-only
    // resolution continues) instead of panicking at startup.
    let fetcher = fetcher_or_disabled(Err("broken platform store".into()));
    let err = fetcher
        .fetch(
            "https://nodejs.org/x",
            &["nodejs.org"],
            1024,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, FetchError::Permanent(_)),
        "degraded fetcher refuses permanently, got {err:?}"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn symlinked_flavor_dir_is_refused_on_cache_hit() {
    // F1 subpath regression: the trust gate must cover the whole
    // root->flavor->id->version chain, not just the cache root.
    // A symlinked flavor dir (e.g. from a `cp -a` pre-seed) must
    // never resolve to Managed nor spawn.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let install = seed_valid_node_cache(&svc);
    let flavor = install
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .unwrap()
        .to_path_buf();
    let real_flavor = dir.path().join("real-flavor");
    std::fs::rename(&flavor, &real_flavor).unwrap();
    std::os::unix::fs::symlink(&real_flavor, &flavor).unwrap();
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing,
        "probe must not bless a cache reached through a symlinked flavor dir"
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(
        err.client_code(),
        "upstream_config_error",
        "symlinked flavor dir must park, not spawn: {err:?}"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn group_writable_version_dir_is_refused_on_cache_hit() {
    // Root 0700 (passes the root gate) but a group-writable
    // version dir planted by a loose pre-seed: any writer in the
    // group could swap `bin/` under a trusted root.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let install = seed_valid_node_cache(&svc);
    chmod_mode(&install, 0o775);
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing,
        "probe must not bless a group-writable version dir"
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error", "{err:?}");
}

#[tokio::test]
#[cfg(unix)]
async fn symlinked_launcher_is_refused_on_cache_hit() {
    // The gate covers the final component too: a launcher that is
    // a symlink (even to a real executable) is never trusted —
    // `is_executable_file` follows links, so without this check
    // the probe would report Managed and spawn the link target.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let install = seed_valid_node_cache(&svc);
    let launcher = install.join("bin").join("npx");
    let target = dir.path().join("elsewhere-npx");
    std::fs::rename(&launcher, &target).unwrap();
    std::os::unix::fs::symlink(&target, &launcher).unwrap();
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing,
        "probe must not bless a symlinked launcher"
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error", "{err:?}");
}

#[tokio::test]
#[cfg(unix)]
async fn symlinked_in_tree_node_launchers_heal_and_resolve() {
    // Upstream Node tarballs ship `bin/npm`, `bin/npx`, and
    // `bin/corepack` as symlinks into `lib/node_modules/...`
    // (verified against node-v26.15.0-linux-x64-musl.tar.xz).
    // `file_trust` refuses every symlinked launcher, so a fresh
    // install bricked on the SECOND connect: the first connect
    // spawned fine (post-ensure path only checks
    // `is_executable_file`, which follows links), every later
    // cache hit parked Config forever with no re-download path
    // (the `.ok` digest matches). Fresh installs must
    // materialize in-tree symlink launchers as plain copies,
    // and a cache already bricked by a pre-fix install must
    // heal on the next locked ensure — no refetch, digest still
    // verified. The out-of-tree twin above stays refused.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "node").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    // Real `bin/node` binary (regular file, as upstream ships).
    write_file(&install.join("bin").join("node"));
    // Upstream npm payloads at their real in-tree targets.
    for name in ["npm", "npx", "corepack"] {
        let payload = install
            .join("lib")
            .join("node_modules")
            .join("npm")
            .join("bin")
            .join(format!("{name}-cli.js"));
        write_file(&payload);
        std::fs::write(&payload, b"#!/bin/sh\necho payload\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&payload, std::fs::Permissions::from_mode(0o755));
        }
        let link = install.join("bin").join(name);
        let target = format!("../lib/node_modules/npm/bin/{name}-cli.js");
        std::os::unix::fs::symlink(&target, &link).unwrap();
    }
    write_ok_marker(
        &install.join(".ok"),
        rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256,
    );
    normalize_test_root(&root);
    // Heal path: locked ensure (downloads disabled — a refetch
    // must not be the mechanism) materializes the launchers.
    let got = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .expect("locked ensure must heal in-tree symlinked launchers");
    assert_eq!(got, install);
    for name in ["npm", "npx", "corepack"] {
        let launcher = install.join("bin").join(name);
        let md = std::fs::symlink_metadata(&launcher).unwrap();
        assert!(
            !md.file_type().is_symlink(),
            "{name} must be materialized as a plain file"
        );
        assert_eq!(
            std::fs::read(&launcher).unwrap(),
            b"#!/bin/sh\necho payload\n",
            "{name} copy must carry the payload body"
        );
    }
    // And the exec path resolves (second-connect scenario).
    let resolved = svc.resolve_command_in("npx", &[]).await.unwrap();
    match resolved {
        ResolvedCommand::Managed { program, .. } => {
            assert_eq!(program, install.join("bin").join("npx"));
        }
        other => panic!("healed npx must resolve Managed, got {other:?}"),
    }
    assert_eq!(
        svc.check_command_in("npm", &[]).status,
        CommandAvailability::Managed,
        "probe must bless the healed launcher"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn bunx_backfill_replaces_planted_symlink_without_writing_through() {
    // Ship #5: `std::fs::copy` follows a symlinked destination,
    // so backfill could truncate/overwrite the link TARGET
    // (arbitrary local file) before the per-launcher gate ran.
    // The synthesis must replace the link itself (temp+rename)
    // and leave the target bytes untouched.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "bun").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("bun"));
    let victim = dir.path().join("victim.txt");
    std::fs::write(&victim, b"do-not-touch").unwrap();
    std::os::unix::fs::symlink(&victim, install.join("bin").join("bunx")).unwrap();
    write_ok_marker(
        &install.join(".ok"),
        rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256,
    );
    normalize_test_root(&root);
    let got = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .expect("backfill must heal a planted bunx symlink");
    assert_eq!(got, install);
    assert_eq!(
        std::fs::read(&victim).unwrap(),
        b"do-not-touch",
        "bunx synthesis must never write through a symlink"
    );
    let bunx = install.join("bin").join("bunx");
    assert!(
        !std::fs::symlink_metadata(&bunx)
            .unwrap()
            .file_type()
            .is_symlink(),
        "bunx must be a plain file after backfill"
    );
}

#[test]
#[cfg(unix)]
fn temp_names_are_unpredictable_nonces() {
    // Ship #6 round 2: the pid+timestamp temp names were
    // predictable to a same-uid planter, who could pre-plant
    // the temp as a symlink and redirect the copy/write into
    // its target. Temp names must carry a 128-bit nonce and
    // differ across calls.
    let dir = tempfile::tempdir().unwrap();
    let a = nonce_temp_path(dir.path(), "bunx");
    let b = nonce_temp_path(dir.path(), "bunx");
    assert_ne!(a, b, "temp names must not repeat predictably");
    let name = a.file_name().unwrap().to_string_lossy().into_owned();
    let suffix = name
        .strip_prefix(".bunx.tmp-")
        .expect("nonce temp keeps the tagged prefix");
    assert_eq!(suffix.len(), 32, "128-bit nonce as 32 hex chars: {name}");
    assert!(
        suffix.chars().all(|c| c.is_ascii_hexdigit()),
        "nonce must be hex: {name}"
    );
}

#[test]
#[cfg(unix)]
fn probe_reports_healable_symlink_cache_as_refresh_not_untrusted() {
    // Ship #5: probe and resolve disagreed on a pre-upgrade
    // Node cache with in-tree symlinks — resolve heals via the
    // locked ensure, but probe reported "not trusted", scaring
    // the operator about a cache first connect will fix. The
    // probe detail must name the refresh instead.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "node").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("node"));
    let payload = install
        .join("lib")
        .join("node_modules")
        .join("npm")
        .join("bin")
        .join("npx-cli.js");
    write_file(&payload);
    std::os::unix::fs::symlink(
        "../lib/node_modules/npm/bin/npx-cli.js",
        install.join("bin").join("npx"),
    )
    .unwrap();
    write_ok_marker(
        &install.join(".ok"),
        rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256,
    );
    normalize_test_root(&root);
    let status = svc.check_command_in("npx", &[]);
    assert_eq!(status.status, CommandAvailability::Missing);
    assert!(
        status.detail.contains("refresh"),
        "healable cache must be reported as refresh-on-connect: {}",
        status.detail
    );
    assert!(
        !status.detail.contains("not trusted"),
        "healable cache must not read as untrusted: {}",
        status.detail
    );
}

#[test]
fn legacy_ok_marker_is_not_installed() {
    // Ship #5: README promises legacy `ok`/empty `.ok` markers
    // are ignored and the runtime re-downloads; pin the
    // literal marker so the claim cannot rot.
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("uv"));
    for marker in ["ok\n", "ok", "\n", ""] {
        std::fs::write(install.join(".ok"), marker).unwrap();
        assert!(
            !svc.is_installed_for(rt, Arch::X86_64, Libc::Musl, Some("uv")),
            "legacy marker {marker:?} must not count as installed"
        );
    }
    // Second layer: a well-formed 64-hex marker whose digest
    // simply differs from the catalog must also refuse (the
    // length/hex gate alone cannot catch it).
    std::fs::write(install.join(".ok"), "0".repeat(64)).unwrap();
    assert!(
        !svc.is_installed_for(rt, Arch::X86_64, Libc::Musl, Some("uv")),
        "64-hex mismatch marker must not count as installed"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn resolve_fast_path_heals_in_tree_symlink_without_prior_ensure() {
    // Ship #5 test gap: the healable fallthrough in the resolve
    // fast path (bricked pre-fix cache -> locked ensure -> heal)
    // was unpinned — the heal test above calls ensure_runtime_scoped_ct
    // first, so deleting the fallthrough branch left it green
    // while real second-connect resolves parked Config forever.
    // Seed the bricked cache and resolve DIRECTLY.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "node").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("node"));
    let payload = install
        .join("lib")
        .join("node_modules")
        .join("npm")
        .join("bin")
        .join("npx-cli.js");
    write_file(&payload);
    std::fs::write(&payload, b"#!/bin/sh\necho payload\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&payload, std::fs::Permissions::from_mode(0o755));
    }
    std::os::unix::fs::symlink(
        "../lib/node_modules/npm/bin/npx-cli.js",
        install.join("bin").join("npx"),
    )
    .unwrap();
    write_ok_marker(
        &install.join(".ok"),
        rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256,
    );
    normalize_test_root(&root);
    let resolved = svc.resolve_command_in("npx", &[]).await.unwrap();
    match resolved {
        ResolvedCommand::Managed { program, .. } => {
            assert_eq!(program, install.join("bin").join("npx"));
        }
        other => panic!("fast-path heal must resolve Managed, got {other:?}"),
    }
    let launcher = install.join("bin").join("npx");
    assert!(
        !std::fs::symlink_metadata(&launcher)
            .unwrap()
            .file_type()
            .is_symlink(),
        "fallthrough heal must materialize a plain file"
    );
    assert_eq!(
        std::fs::read(&launcher).unwrap(),
        b"#!/bin/sh\necho payload\n"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn group_writable_launcher_is_refused_on_cache_hit() {
    // G3 (chain-trust completeness): a group-writable launcher
    // file inside an otherwise trusted 0700 chain. Launchers are
    // legitimately 0755, but 0664 means the file's group can
    // rewrite the binary FMCP execs — the file gate must refuse
    // exactly like the directory gate.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let install = seed_valid_node_cache(&svc);
    let launcher = install.join("bin").join("npx");
    chmod_mode(&launcher, 0o664);
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing,
        "probe must not bless a group-writable launcher"
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error", "{err:?}");
}

#[test]
fn runtime_config_default_pins_fetch_permits_to_one() {
    // Cross-runtime download concurrency is pinned to 1 by
    // default: node+uv+bun first-connecting in parallel would
    // each hold a ~512 MiB archive + ~1 GiB extracted and OOM
    // the supervisor. Raising this default is a memory decision,
    // not a throughput tweak.
    assert_eq!(
        RuntimeConfig::default().fetch_permits,
        1,
        "fetch_permits default must stay pinned at 1"
    );
    let sem = new_fetch_semaphore(RuntimeConfig::default().fetch_permits);
    assert_eq!(sem.available_permits(), 1);
}

#[test]
#[cfg(unix)]
fn empty_path_components_are_dropped() {
    // Empty PATH components (`::`, trailing `:`) mean cwd to
    // execvp; a cwd-planted binary must never win over the
    // verified managed cache. Pinned on the pure split seam —
    // the previous form read the ambient host PATH and passed
    // vacuously on any host without empty components.
    let dirs = split_path_dirs(&std::ffi::OsString::from("::/usr/bin:/bin:"));
    assert_eq!(
        dirs,
        vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")],
        "empty components must be dropped, order preserved"
    );
    assert!(
        dirs.iter().all(|d| !d.as_os_str().is_empty()),
        "empty PATH components must be filtered: {dirs:?}"
    );
}

/// Pure split seam behind `path_dirs`: a PATH value is split on
/// the platform separator and empty components dropped, so the
/// cwd-planted-binary case is pinned without mutating the
/// process environment (env-mutating tests race in parallel).
#[test]
fn split_path_dirs_drops_empty_components() {
    let dirs = split_path_dirs(&std::ffi::OsString::from("::/usr/bin:"));
    assert_eq!(
        dirs,
        vec![PathBuf::from("/usr/bin")],
        "leading/trailing/consecutive empty components dropped"
    );
    let clean = split_path_dirs(&std::ffi::OsString::from("/usr/bin:/bin"));
    assert_eq!(
        clean,
        vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")],
        "clean PATH unchanged"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn group_writable_ok_marker_is_refused_on_cache_hit() {
    // `.ok` write-bit counterpart of the launcher test: the
    // marker carries only a PUBLIC digest, so group/other-write
    // on it means the group can forge install state. Seeded
    // 0664 must refuse on probe AND resolve, exactly like 0664
    // launcher above.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let install = seed_valid_node_cache(&svc);
    chmod_mode(&install.join(".ok"), 0o664);
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing,
        "probe must not bless a group-writable .ok marker"
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error", "{err:?}");
}

#[tokio::test]
#[cfg(unix)]
async fn group_writable_flavor_dir_is_refused_before_hardening() {
    // Flavor trust precedes the 0700 hardening in `ensure`:
    // a pre-seeded 0775 flavor carrying a valid install must
    // refuse Permanent and NOT be forgiven into trusted by the
    // hardening that follows. (Probe/resolve refuse it too via
    // the chain gate; this pins the ENSURE entry ordering —
    // moving `flavor_trust` after `harden_runtime_root` would
    // pass every other test and fail this one.)
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let install = seed_valid_node_cache(&svc);
    let flavor = root.join(format!("{}-{}", Arch::X86_64, Libc::Musl));
    chmod_mode(&flavor, 0o775);
    let rt = catalog().iter().find(|r| r.id == "node").unwrap();
    let err = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, InstallError::Permanent(_)),
        "loose flavor must refuse at ensure entry: {err:?}"
    );
    assert!(install.join("bin").join("npx").is_file());
}

#[tokio::test]
async fn disabled_recovery_lock_wait_is_cancel_bounded() {
    // Blocker: the disabled-downloads recovery path acquired the
    // install lock unbounded. Hold the lock from a first task;
    // a second ensure (disabled, CT already fired) must return
    // Transient promptly instead of queueing behind the holder.
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let svc = std::sync::Arc::new(svc);
    let holder_svc = svc.clone();
    let holder = tokio::spawn(async move {
        let _guard = holder_svc.install_guard(rt, Arch::X86_64, Libc::Musl).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    // Let the holder take the lock.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let ct = tokio_util::sync::CancellationToken::new();
    ct.cancel();
    let started = std::time::Instant::now();
    let err = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, Some(ct))
        .await
        .unwrap_err();
    assert!(
        matches!(err, InstallError::Transient(_)),
        "cancelled lock wait must be Transient: {err:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "CT-bound lock wait must return promptly, took {:?}",
        started.elapsed()
    );
    holder.abort();
}

#[tokio::test]
async fn locked_cache_hit_backfills_python_shims() {
    // Shim backfill on cache hit runs only under the install
    // lock (fast path takes it via try-lock; here the plain
    // locked ensure must backfill a pre-upgrade cache missing
    // the pinned-form shims). Removing the backfill call or
    // moving it pre-lock fails the content assertion / the
    // concurrent-swap assertion in the sibling test below.
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    // Simulate a pre-upgrade cache: shims deleted after install.
    let python3 = install.join("bin").join("python3");
    let python = install.join("bin").join("python");
    std::fs::remove_file(&python3).unwrap();
    std::fs::remove_file(&python).unwrap();
    assert!(
        !python3.exists() && !python.exists(),
        "setup: shims removed"
    );
    let got = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    assert_eq!(got, install);
    let shim = std::fs::read_to_string(&python3).unwrap();
    assert!(
        shim.contains("UV_PYTHON_DOWNLOADS=never"),
        "cache-hit backfill must restore the pinned shim: {shim}"
    );
    assert!(python.is_file(), "python shim backfilled too");
}

#[tokio::test]
#[cfg(unix)]
async fn cache_hit_refuses_symlinked_bin_before_backfill() {
    // Ship #6 R1: the pre-backfill trust verdict includes `bin/`
    // (explicit `include_bin`), so a cache whose `bin` is a
    // planted symlink must refuse Permanent BEFORE any backfill
    // write traverses the link. Seed a valid uv cache, replace
    // `bin` with a symlink to an outside dir, delete the shims
    // (so backfill would be needed), and assert: Permanent
    // refusal and NOTHING written through the link.
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    // `bin` becomes a symlink to the REAL bin content moved
    // aside: `is_installed` still reads true through the link
    // (launcher resolves), so the flow reaches `cache_hit` —
    // whose pre-backfill verdict must refuse the symlinked
    // `bin` Permanent without writing through it. (Pointing
    // the link at an empty dir would instead read as
    // not-installed and legitimately re-download.)
    let real_bin = install.join("bin");
    let linked_home = dir.path().join("linked-bin-home");
    std::fs::create_dir_all(&linked_home).unwrap();
    let moved = linked_home.join("bin");
    std::fs::rename(&real_bin, &moved).unwrap();
    // Delete the shims INSIDE the linked home so backfill would
    // have writes to do if it (wrongly) ran through the link.
    std::fs::remove_file(moved.join("python3")).unwrap();
    std::fs::remove_file(moved.join("python")).unwrap();
    std::os::unix::fs::symlink(&moved, &real_bin).unwrap();
    let got = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await;
    match got {
        Err(InstallError::Permanent(_)) => {}
        other => panic!("symlinked bin must refuse Permanent pre-backfill, got {other:?}"),
    }
    assert!(
        !moved.join("python3").exists() && !moved.join("python").exists(),
        "backfill must never write through a symlinked bin"
    );
}

/// Pre-upgrade cache (shim body from before the downloads pin)
/// must never reach exec as-is: resolve is the production spawn
/// path (`stdio.rs` → `resolve_command_scoped_ct`), which used
/// to return Managed straight from the cache-hit branch without
/// ever running the ensure-path shim backfill. Seeded stale shims
/// must be current by the time resolve returns.
#[tokio::test]
async fn resolve_rewrites_stale_preupgrade_python_shims() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    // Simulate a pre-upgrade cache: shims carry the old
    // downloads-enabled body (cf. `git show 4154fda`).
    const STALE_SHIM: &str =
        "#!/bin/sh\nexec \"$(dirname \"$0\")/uv\" run --no-project python3 \"$@\"\n";
    for name in ["python3", "python"] {
        let shim = install.join("bin").join(name);
        std::fs::write(&shim, STALE_SHIM).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let resolved = svc.resolve_command_in("python3", &[]).await.unwrap();
    let program = match &resolved {
        ResolvedCommand::Managed { program, .. } => program.clone(),
        other => panic!("expected Managed, got {other:?}"),
    };
    let shim = std::fs::read_to_string(&program).unwrap();
    assert_eq!(
        shim, PYTHON_SHIM_BODY,
        "exec path must spawn the exact pinned shim body, never a stale one"
    );
    assert_eq!(
        fetcher.calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "backfill must not refetch a digest-verified cache"
    );
}

/// F1 regression (ship round 3): when the locked shim backfill
/// itself fails (cache on a read-only pre-seeded volume:
/// `bin/` is `0o555`, passes the trust gate but refuses the
/// rewrite), resolve must NEVER return `Managed` for a stale
/// downloads-enabled shim — it must fail closed as Config.
/// Also pins the single-shim predicate: only `python` is stale
/// (`python3` stays current) — an `||`/python3-only check in
/// `python_shims_current` would let this spawn the stale
/// `python`.
#[tokio::test]
async fn resolve_refuses_when_shim_backfill_fails() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    const STALE_SHIM: &str =
        "#!/bin/sh\nexec \"$(dirname \"$0\")/uv\" run --no-project python3 \"$@\"\n";
    let python = install.join("bin").join("python");
    std::fs::write(&python, STALE_SHIM).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Read-only volume: the trust gate accepts 0555 (no
    // group/other write bits) but the backfill rename fails.
    let bin = install.join("bin");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    let err = svc.resolve_command_in("python", &[]).await.unwrap_err();
    // Restore writability before asserting/teardown.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755));
    }
    assert_eq!(
        err.client_code(),
        "upstream_config_error",
        "failed backfill must fail closed, never spawn stale shim: {err:?}"
    );
    // The stale body must be untouched on disk (no silent spawn path).
    assert_eq!(std::fs::read_to_string(&python).unwrap(), STALE_SHIM);
}

/// Downloads-disabled twin of the stale-shim pins: a stale
/// pre-upgrade cache must still be backfilled (locked cache
/// hit, exact pinned body, no fetch) when fetching is off —
/// the disabled ensure path adopts the cache only through the
/// same `cache_hit(backfill=true)`.
#[tokio::test]
async fn resolve_backfills_stale_shims_with_downloads_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let svc_on = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(
        std::sync::Arc::new(CountingFetcher {
            calls: std::sync::atomic::AtomicUsize::new(0),
            body: body.clone(),
        }),
    );
    svc_on.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc_on
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    const STALE_SHIM: &str =
        "#!/bin/sh\nexec \"$(dirname \"$0\")/uv\" run --no-project python3 \"$@\"\n";
    for name in ["python3", "python"] {
        let shim = install.join("bin").join(name);
        std::fs::write(&shim, STALE_SHIM).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    // Same root, downloads disabled: no fetcher may be consulted.
    // The digest override must be re-seeded (per-service map)
    // or the cache does not read as installed at all.
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let resolved = svc.resolve_command_in("python3", &[]).await.unwrap();
    let program = match &resolved {
        ResolvedCommand::Managed { program, .. } => program.clone(),
        other => panic!("expected Managed, got {other:?}"),
    };
    assert_eq!(
        std::fs::read_to_string(&program).unwrap(),
        PYTHON_SHIM_BODY,
        "disabled-downloads backfill must write the exact pinned body"
    );
    assert_eq!(
        std::fs::read_to_string(install.join("bin").join("python")).unwrap(),
        PYTHON_SHIM_BODY
    );
}

/// Exec-path twin of `probe_managed_requires_digest_marker_…`:
/// a wrong-digest `.ok` marker must refuse resolve the same way
/// it refuses the probe — sharing `is_installed_for` today makes
/// divergence implausible, but only a resolve-side pin keeps it
/// that way.
#[tokio::test]
#[cfg(unix)]
async fn resolve_refuses_wrong_digest_marker() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "node").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("npx"));
    write_ok_marker(&install.join(".ok"), &"0".repeat(64));
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(
        err.client_code(),
        "upstream_config_error",
        "wrong-digest marker must refuse resolve, not spawn: {err:?}"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn symlinked_ok_marker_is_refused_on_cache_hit() {
    // The `.ok` marker carries only a PUBLIC digest, so its mere
    // presence proves nothing; a symlinked marker proves even
    // less (its target can be rewritten from outside the cache).
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, false, Arch::X86_64, Libc::Musl);
    let install = seed_valid_node_cache(&svc);
    let marker = install.join(".ok");
    let elsewhere = dir.path().join("elsewhere-ok");
    std::fs::rename(&marker, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &marker).unwrap();
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing,
        "probe must not bless a symlinked .ok marker"
    );
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error", "{err:?}");
}

#[tokio::test]
async fn stale_staging_dirs_are_swept_on_ensure() {
    // A crashed/dropped install leaves `.staging-<id>-<nonce>`
    // trees behind (up to ~1 GiB extracted). The next ensure for
    // the same runtime — under its install lock, where no staging
    // tree of this runtime can be active — must sweep them.
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    let flavor = install.parent().and_then(|p| p.parent()).unwrap();
    let stale = flavor.join(".staging-uv-deadbeefdeadbeef");
    std::fs::create_dir_all(stale.join("pkg")).unwrap();
    std::fs::write(stale.join("pkg").join("junk"), b"orphaned").unwrap();
    // Flavor must pass the new pre-harden trust gate (0775-umask
    // hosts seed it loose); trust refusal has its own test.
    chmod_mode(flavor, 0o700);
    let result = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await;
    assert!(result.is_ok(), "ensure succeeds after sweep: {result:?}");
    assert!(
        !stale.exists(),
        "stale staging tree must be swept by the next ensure"
    );
    assert!(
        staging_residue(&svc, rt).is_empty(),
        "no staging residue after ensure: {:?}",
        staging_residue(&svc, rt)
    );
}

#[tokio::test]
async fn uppercase_expected_digest_still_verifies() {
    // Digest comparison is case-folded: an uppercase override (or
    // a future mixed-case catalog pin) must not turn a good
    // download into a permanent checksum mismatch.
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body).to_uppercase());
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let result = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await;
    assert!(
        result.is_ok(),
        "uppercase expected digest must verify: {result:?}"
    );
}

#[tokio::test]
async fn ensure_with_prior_good_install_keeps_it_on_truncated_extract() {
    // The name promises "keeps prior install": seed one first
    // (broken-digest marker forces the fetch path), then fail the
    // extract and assert the prior tree is byte-identical after.
    let dir = tempfile::tempdir().unwrap();
    let mut body = tiny_uv_tar_gz();
    body.truncate(body.len() / 2);
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    std::fs::create_dir_all(install.join("bin")).unwrap();
    std::fs::write(install.join("bin").join("uv"), b"prior-good").unwrap();
    write_ok_marker(&install.join(".ok"), &"0".repeat(64));
    let err = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, InstallError::Permanent(_)), "{err:?}");
    assert_eq!(
        std::fs::read(install.join("bin").join("uv")).unwrap(),
        b"prior-good",
        "failed extract must not disturb the prior install"
    );
    assert_eq!(
        std::fs::read_to_string(install.join(".ok")).unwrap().trim(),
        "0".repeat(64),
        "prior marker untouched by a failed reinstall"
    );
}

#[tokio::test]
async fn installed_archive_without_launcher_resolves_config() {
    // A valid archive that does not provide the requested launcher:
    // ensure succeeds and writes .ok, resolve must park Config
    // ("not provided by managed"), never spawn a missing path.
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    {
        let mut tar = tar::Builder::new(&mut encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, "other-bin/notuv", &b"uv"[..])
            .unwrap();
        tar.finish().unwrap();
    }
    let body = encoder.finish().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let err = svc.resolve_command_in("uvx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error", "{err:?}");
    assert!(
        err.detail().contains("not provided by managed"),
        "{}",
        err.detail()
    );
}

#[tokio::test]
async fn fetch_semaphore_with_one_permit_serializes_distinct_runtimes() {
    // F3 regression: permits are held through extraction. With a
    // single permit, a second DISTINCT runtime's fetch must not
    // start until the first runtime's install fully completes.
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    // Distinct runtimes have distinct archive formats (uv=TarGz,
    // node=TarXz): serve per-URL bodies with per-runtime digests.
    let node_body = {
        let mut encoder = xz2::write::XzEncoder::new(Vec::new(), 6);
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(2);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, "pkg/bin/node", &b"uv"[..])
                .unwrap();
            tar.finish().unwrap();
        }
        encoder.finish().unwrap()
    };
    let fetcher = std::sync::Arc::new(GatedFetcher {
        release: std::sync::Arc::new(tokio::sync::Notify::new()),
        body: body.clone(),
        by_url: vec![
            ("nodejs.org".to_string(), node_body.clone()),
            ("/uv-".to_string(), body.clone()),
        ],
    });
    let gate = fetcher.release.clone();
    let mut svc =
        service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc.fetch_semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    svc.set_expected_sha256_for_runtime_for_test("uv", digest_hex(&body));
    svc.set_expected_sha256_for_runtime_for_test("node", digest_hex(&node_body));
    let svc = std::sync::Arc::new(svc);
    let uv = catalog().iter().find(|r| r.id == "uv").unwrap();
    let node = catalog().iter().find(|r| r.id == "node").unwrap();
    let a = {
        let s = svc.clone();
        tokio::spawn(async move {
            s.ensure_runtime_scoped_ct(uv, Arch::X86_64, Libc::Musl, None, None)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    let b_started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let b = {
        let s = svc.clone();
        let flag = b_started.clone();
        tokio::spawn(async move {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            s.ensure_runtime_scoped_ct(node, Arch::X86_64, Libc::Musl, None, None)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(b_started.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        !b.is_finished(),
        "second runtime must wait for the single fetch permit (held through extract)"
    );
    gate.notify_waiters();
    // notify_waiters only wakes current waiters; loop-release so a
    // waiter that registers late also passes.
    for _ in 0..20 {
        gate.notify_waiters();
        tokio::time::sleep(Duration::from_millis(25)).await;
        if a.is_finished() && b.is_finished() {
            break;
        }
    }
    assert!(
        a.await.expect("first install task").is_ok(),
        "first runtime installs once the gate opens"
    );
    let b_out = b.await.expect("second install task");
    assert!(
        b_out.is_ok(),
        "second runtime proceeds after the permit frees: {b_out:?}"
    );
}

#[test]
fn per_server_home_is_sibling_of_runtime_root() {
    let dir = tempfile::tempdir().unwrap();
    // root = <tmp>/runtimes -> homes = <tmp>/stdio-homes/<id>
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, true, Arch::X86_64, Libc::Musl);
    assert_eq!(
        svc.per_server_home("srv-1"),
        Some(dir.path().join("stdio-homes").join("srv-1"))
    );
    assert!(
        RuntimeService::host_only()
            .per_server_home("srv-1")
            .is_none()
    );
}

struct FailingFetcher;

#[async_trait::async_trait]
impl Fetcher for FailingFetcher {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, FetchError> {
        Err(FetchError::transient("simulated network failure"))
    }
}

#[tokio::test]
async fn fetch_error_propagates_transient_and_preserves_good_install() {
    let dir = tempfile::tempdir().unwrap();
    // Pre-seed a good install for a DIFFERENT flavor path check:
    // ensure must leave an existing (broken-digest) install untouched
    // on fetch error rather than deleting it.
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl)
        .with_fetcher(std::sync::Arc::new(FailingFetcher));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    std::fs::create_dir_all(install.join("bin")).unwrap();
    std::fs::write(install.join("bin").join("uv"), b"old").unwrap();
    // Flavor/version dirs must pass the pre-harden trust gate
    // (0775-umask hosts seed them loose via create_dir_all).
    if let Some(flavor) = install.parent().and_then(|p| p.parent()) {
        chmod_mode(flavor, 0o700);
    }
    chmod_mode(&install, 0o700);
    // A mismatched digest forces the fetch path (legacy markers no
    // longer count as installed either).
    write_ok_marker(&install.join(".ok"), &"0".repeat(64));
    let err = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("simulated network failure"),
        "{err}"
    );
    assert!(
        install.join("bin").join("uv").exists(),
        "good install untouched"
    );
    assert_eq!(
        std::fs::read_to_string(install.join(".ok")).unwrap().trim(),
        "0".repeat(64),
        "prior marker untouched on fetch error"
    );
}

#[tokio::test]
async fn resolve_transient_fetch_maps_to_unavailable_not_config() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl)
        .with_fetcher(std::sync::Arc::new(FailingFetcher));
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(
        err.client_code(),
        "upstream_unavailable",
        "transient must back off, got {err:?}"
    );
    assert!(err.detail().contains("npx"), "{}", err.detail());
}

#[tokio::test]
async fn resolve_arch_mismatch_is_config_with_gap_detail() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::Aarch64, Libc::Musl);
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error");
    assert!(err.detail().contains("aarch64"), "{}", err.detail());
    assert!(err.detail().contains("musl"), "{}", err.detail());
}

#[tokio::test]
async fn resolve_cache_hit_honors_disabled_without_fetching() {
    let dir = tempfile::tempdir().unwrap();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: Vec::new(),
    });
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    let rt = catalog().iter().find(|r| r.id == "node").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("npx"));
    let digest = rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256;
    write_ok_marker(&install.join(".ok"), digest);
    let resolved = svc.resolve_command_in("npx", &[]).await.unwrap();
    assert!(
        matches!(resolved, ResolvedCommand::Managed { .. }),
        "{resolved:?}"
    );
    assert_eq!(fetcher.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn python_shim_actually_executes_uv() {
    let dir = tempfile::tempdir().unwrap();
    // Replace uv payload with a fake script echoing its args: rebuild
    // archive with executable uv that prints argv.
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    {
        let mut tar = tar::Builder::new(&mut encoder);
        let script = b"#!/bin/sh\necho \"fake-uv:$@ downloads=$UV_PYTHON_DOWNLOADS\"\n";
        for (name, payload) in [("uv-x/uv", script.as_slice()), ("uv-x/uvx", &b"uv"[..])] {
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, name, payload).unwrap();
        }
        tar.finish().unwrap();
    }
    let body = encoder.finish().unwrap();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let resolved = svc.resolve_command_in("python3", &[]).await.unwrap();
    let program = match &resolved {
        ResolvedCommand::Managed { program, .. } => program.clone(),
        other => panic!("{other:?}"),
    };
    let out = std::process::Command::new(&program)
        .arg("--version")
        .output()
        .expect("shim executes");
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains("run --no-project --no-managed-python python3")
            && text.contains("downloads=never"),
        "shim must delegate to uv: {text} (status {:?})",
        out.status
    );
    let _ = body;
}

#[tokio::test]
async fn ensure_hardens_loose_root_to_0700_and_installs() {
    // F1 hardens an existing root to 0700 on entry, so a chmod-0500
    // root is legitimately repaired and installs succeed — the old
    // "0500 must fail" expectation no longer describes the contract.
    // The deterministic failure case is a root that cannot be a
    // directory at all (root-as-regular-file), covered by
    // `ensure_root_as_regular_file_fails_permanent_without_ok`.
    // Here we pin the hardening itself: after ensure, the root is
    // exactly 0700, including when it started group/other-readable.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("runtimes");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        let body = tiny_uv_tar_gz();
        let fetcher = std::sync::Arc::new(CountingFetcher {
            calls: std::sync::atomic::AtomicUsize::new(0),
            body: body.clone(),
        });
        let svc = service_in(&root, true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
        svc.set_expected_sha256_for_test(digest_hex(&body));
        let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
        let result = svc
            .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
            .await;
        let mode = std::fs::metadata(&root).unwrap().permissions().mode();
        assert_eq!(
            mode & 0o777,
            0o700,
            "ensure must tighten the cache root to 0700, got {mode:o}"
        );
        let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
        assert!(result.is_ok(), "hardened root installs: {result:?}");
        assert!(install.join(".ok").exists());
    }
}

#[tokio::test]
async fn ensure_reinstall_over_existing_install_replaces_tree() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let first = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    assert!(first.join("bin").join("uv").is_file());
    // Corrupt digest forces reinstall; second fetch (counting would go
    // to 2) replaces the tree atomically.
    write_ok_marker(&first.join(".ok"), &"f".repeat(64));
    let second = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    assert_eq!(first, second);
    assert!(second.join("bin").join("uv").is_file());
    assert!(second.join("bin").join("python3").is_file());
    assert_eq!(fetcher.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[cfg(unix)]
fn write_non_executable(path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, b"x").unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
#[cfg(unix)]
fn probe_rejects_host_and_path_commands_without_exec_bit() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
    let bin = dir.path().join("hostbin");
    write_non_executable(&bin.join("npx"));
    let st = svc.check_command_in("npx", std::slice::from_ref(&bin));
    assert_eq!(st.status, CommandAvailability::Missing, "{}", st.detail);
    let st = svc.check_command_in(bin.join("npx").to_str().unwrap(), &[]);
    assert_eq!(st.status, CommandAvailability::Missing, "{}", st.detail);
}

#[test]
#[cfg(unix)]
fn probe_managed_requires_digest_marker_and_exec_launcher() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "node").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    let expected = rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256;
    write_file(&install.join("bin").join("npx"));
    // Legacy `ok` marker: not installed (digest required).
    write_ok_marker(&install.join(".ok"), "ok");
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing
    );
    // Empty marker: not installed either.
    write_ok_marker(&install.join(".ok"), "");
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing
    );
    // Wrong digest: probe must agree with resolve (not installed).
    write_ok_marker(&install.join(".ok"), &"0".repeat(64));
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing
    );
    // Correct digest but non-executable launcher: still not usable.
    write_ok_marker(&install.join(".ok"), expected);
    write_non_executable(&install.join("bin").join("npx"));
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Missing
    );
    // Correct digest + executable launcher: managed.
    write_file(&install.join("bin").join("npx"));
    assert_eq!(
        svc.check_command_in("npx", &[]).status,
        CommandAvailability::Managed
    );
}

/// Probe-side twin of the stale-shim exec pin: a pre-upgrade uv
/// cache (correct digest, stale shim bodies) must NOT probe as
/// Managed — resolve would refuse it into the ensure backfill,
/// and probe/spawn must never disagree. Also pins the
/// shim-refresh detail so the gated-out arm stays distinct from
/// the plain will-download arm.
#[test]
#[cfg(unix)]
fn probe_refuses_stale_preupgrade_python_shims() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("uv"));
    write_file(&install.join("bin").join("uvx"));
    const STALE_SHIM: &str =
        "#!/bin/sh\nexec \"$(dirname \"$0\")/uv\" run --no-project python3 \"$@\"\n";
    for name in ["python3", "python"] {
        let shim = install.join("bin").join(name);
        std::fs::write(&shim, STALE_SHIM).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let expected = rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256;
    write_ok_marker(&install.join(".ok"), expected);
    let st = svc.check_command_in("python3", &[]);
    assert_eq!(
        st.status,
        CommandAvailability::Missing,
        "stale-shim cache must not probe Managed: {}",
        st.detail
    );
    assert!(
        st.detail.contains("shim refresh"),
        "gated-out detail must name the shim refresh: {}",
        st.detail
    );
    // Current shims: probe agrees with resolve again.
    for name in ["python3", "python"] {
        let shim = install.join("bin").join(name);
        std::fs::write(&shim, PYTHON_SHIM_BODY).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        svc.check_command_in("python3", &[]).status,
        CommandAvailability::Managed
    );
}

#[tokio::test]
#[cfg(unix)]
async fn resolve_host_path_beats_managed_cache() {
    let dir = tempfile::tempdir().unwrap();
    let host_bin = dir.path().join("hostbin");
    write_file(&host_bin.join("uvx"));
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("uvx"));
    // A healthy uv cache carries the pinned python shims; seed
    // them current so this test exercises host-vs-managed
    // precedence, not the stale-shim gate (pinned separately).
    for name in ["python3", "python"] {
        let shim = install.join("bin").join(name);
        std::fs::write(&shim, PYTHON_SHIM_BODY).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let expected = rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256;
    write_ok_marker(&install.join(".ok"), expected);
    let resolved = svc
        .resolve_command_scoped_in("uvx", std::slice::from_ref(&host_bin), None, None)
        .await
        .unwrap();
    match resolved {
        ResolvedCommand::HostPath(p) => assert_eq!(p, host_bin.join("uvx")),
        other => panic!("host PATH must win over managed cache, got {other:?}"),
    }
    // Without the host hit, the managed cache resolves.
    let resolved = svc
        .resolve_command_scoped_in("uvx", &[], None, None)
        .await
        .unwrap();
    assert!(
        matches!(resolved, ResolvedCommand::Managed { .. }),
        "{resolved:?}"
    );
}

#[tokio::test]
async fn bun_zip_install_synthesizes_bunx_and_resolves_managed() {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        zip.start_file("bun-linux-x64-musl/bun", opts).unwrap();
        std::io::Write::write_all(&mut zip, b"bun").unwrap();
        zip.finish().unwrap();
    }
    let body = buf.into_inner();
    let dir = tempfile::tempdir().unwrap();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    for cmd in ["bun", "bunx"] {
        let resolved = svc
            .resolve_command_scoped_in(cmd, &[], None, None)
            .await
            .unwrap();
        match &resolved {
            ResolvedCommand::Managed { program, .. } => {
                assert!(program.is_file(), "{cmd} program {program:?}");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    let mode = std::fs::metadata(program).unwrap().permissions().mode();
                    assert_ne!(mode & 0o111, 0, "{cmd} must be executable: {mode:o}");
                }
            }
            other => panic!("expected Managed for {cmd}, got {other:?}"),
        }
    }
    assert_eq!(
        svc.check_command_in("bunx", &[]).status,
        CommandAvailability::Managed
    );
}

/// Pre-upgrade Bun cache (valid digest, `bun` present, `bunx`
/// missing because the synthesis did not exist yet): the locked
/// cache-hit backfill must synthesize `bunx` without a refetch,
/// so `command=bunx` adopts instead of parking Config forever.
#[tokio::test]
async fn cache_hit_backfills_missing_bunx() {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        zip.start_file("bun-linux-x64-musl/bun", opts).unwrap();
        std::io::Write::write_all(&mut zip, b"bun").unwrap();
        zip.finish().unwrap();
    }
    let body = buf.into_inner();
    let dir = tempfile::tempdir().unwrap();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "bun").unwrap();
    let install = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    // Simulate the pre-upgrade cache: synthesized bunx deleted.
    let bunx = install.join("bin").join("bunx");
    std::fs::remove_file(&bunx).unwrap();
    assert!(!bunx.exists());
    let resolved = svc
        .resolve_command_scoped_in("bunx", &[], None, None)
        .await
        .unwrap();
    match &resolved {
        ResolvedCommand::Managed { program, .. } => {
            assert!(program.is_file(), "bunx backfilled: {program:?}");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = std::fs::metadata(program).unwrap().permissions().mode();
                assert_ne!(mode & 0o111, 0, "bunx must be executable: {mode:o}");
            }
        }
        other => panic!("expected Managed bunx after backfill, got {other:?}"),
    }
    assert_eq!(
        fetcher.calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "bunx backfill must not refetch a digest-verified cache"
    );
}

#[tokio::test]
async fn ensure_runtime_rejects_truncated_archive_and_keeps_prior_install() {
    let mut body = tiny_uv_tar_gz();
    body.truncate(body.len() / 2);
    let dir = tempfile::tempdir().unwrap();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let err = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, InstallError::Permanent(_)), "{err:?}");
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    assert!(
        !install.join(".ok").exists(),
        "truncated install must not look installed"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn finish_install_cloaks_ok_marker_to_0644() {
    // The F1 gate refuses group/other-writable `.ok` markers;
    // `finish_install` must cloak ours to 0644 even under a
    // permissive umask. Deleting the chmod leaves the marker
    // at umask mode (0775-created on this host class) and this
    // assertion fails — the previous suite had no mode check.
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    let mode = std::fs::metadata(install.join(".ok"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o644, ".ok marker must be cloaked to 0644");
}

#[cfg(unix)]
#[test]
fn finish_install_without_bin_dir_succeeds_and_tightens() {
    // Launcher-less archive: `bin/` legitimately absent.
    // `finish_install` must still succeed (resolve parks Config
    // later) and the post-swap restrict must tighten install
    // and ancestors to 0700 — the conditional-`bin/` branch
    // must not skip the other restrict calls. Mutant: removing
    // the `if exists` guard panics/errors here; swallowing a
    // restrict `Err` leaves modes loose and fails below.
    use std::os::unix::fs::PermissionsExt as _;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    {
        let mut tar = tar::Builder::new(&mut encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, "other-bin/notuv", &b"uv"[..])
            .unwrap();
        tar.finish().unwrap();
    }
    let body = encoder.finish().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    restrict_dir_0700(&root).unwrap();
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    // install = <root>/<arch>-<libc>/uv/<version>
    let install = root
        .join(format!("{}-{}", Arch::X86_64, Libc::Musl))
        .join("uv")
        .join(rt.version);
    let staging = root.join("staging-test");
    std::fs::create_dir_all(&staging).unwrap();
    let pending = PendingInstall {
        rt,
        staging,
        install: install.clone(),
        expected: "0".repeat(64),
        format: ArchiveFormat::TarGz,
        trash_nonce: "testnonce".into(),
        fail_post_swap_restrict: false,
        plant_before_sweep: None,
        plant_after_sweep: None,
    };
    finish_install(body, pending, None).expect("launcher-less install must succeed");
    assert!(!install.join("bin").exists(), "no bin/ synthesized");
    assert!(install.join(".ok").is_file());
    for d in [
        &install,
        install.parent().unwrap(),
        install.parent().unwrap().parent().unwrap(),
    ] {
        let mode = std::fs::metadata(d).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{} tightened to 0700", d.display());
    }
}

#[tokio::test]
async fn ensure_recovers_tree_stranded_by_crashed_swap() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    let digest = rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256;
    let stranded = trash_path_for(&install, "deadbeef");
    write_file(&stranded.join("bin").join("uv"));
    write_ok_marker(&stranded.join(".ok"), digest);
    assert!(!install.exists());
    let got = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    assert_eq!(got, install);
    assert!(install.join("bin").join("uv").is_file());
    assert!(!stranded.exists(), "trash adopted, not left behind");
}

/// Swap-race pin: while another caller holds the install lock
/// mid-swap (install renamed aside, trash sibling present), a
/// concurrent ensure must WAIT for the lock — never run swap
/// recovery pre-lock and steal the rollback. A pre-lock
/// `recover_orphaned_swap` regression would rename the trash
/// back immediately, so `ensure` would complete while the lock
/// is still held (and the stranded-path assertions below fail).
#[tokio::test]
async fn ensure_waits_for_lock_during_peer_swap() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    // Peer mid-swap state: good tree stranded in trash, install
    // missing. Recovery (exactly one trash, no install) would
    // adopt it instantly if it ran pre-lock.
    let stranded = trash_path_for(&install, "peer01");
    write_file(&stranded.join("bin").join("uv"));
    let digest = rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256;
    write_ok_marker(&stranded.join(".ok"), digest);
    assert!(!install.exists(), "setup: peer mid-swap (no install)");
    // Hold the per-runtime install lock as the peer would.
    let _peer_guard = svc
        .install_lock_arc(rt, Arch::X86_64, Libc::Musl)
        .lock_owned()
        .await;
    let svc = std::sync::Arc::new(svc);
    let waiter = {
        let svc = svc.clone();
        tokio::spawn(async move {
            svc.ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
                .await
        })
    };
    // While the peer holds the lock, the waiter must neither
    // complete nor steal the rollback (trash stays stranded).
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !waiter.is_finished(),
        "concurrent ensure must wait for the install lock, not recover pre-lock"
    );
    assert!(
        !install.exists(),
        "pre-lock recovery must not adopt the peer's trash mid-swap"
    );
    assert!(stranded.exists(), "peer's rollback tree must be untouched");
    // Release: the formerly-waiting ensure now recovers under
    // the lock and adopts the stranded tree (disabled path).
    drop(_peer_guard);
    let got = tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .expect("waiter must finish once the lock releases")
        .expect("waiter task must not panic")
        .expect("disabled ensure must adopt the stranded tree");
    assert_eq!(got, install);
    assert!(install.join("bin").join("uv").is_file());
    assert!(!stranded.exists(), "trash adopted under the lock");
}

#[test]
#[cfg(unix)]
fn restrict_dir_0700_failure_is_reported() {
    // The fallible install-path variant must surface a chmod
    // failure (missing dir) instead of swallowing it — this is
    // what keeps a failed post-swap tightening from parking our
    // own tree on the next cache hit.
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does-not-exist");
    let err = restrict_dir_0700(&missing).expect_err("missing dir must fail");
    assert!(err.contains("restrict"), "{err}");
    // Happy path still tightens.
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    restrict_dir_0700(&sub).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(
        std::fs::metadata(&sub).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

/// Empty PATH components at the public seam must never resolve
/// to the process cwd: a planted executable in cwd loses to the
/// verified managed cache. Pins the seam-level filter in
/// `check_command_in`/`resolve_command_scoped_in` (the pure
/// `split_path_dirs` pin covers `path_dirs()` only).
#[tokio::test]
#[cfg(unix)]
async fn empty_seam_path_component_never_reaches_cwd() {
    /// RAII cwd restore: even a panic between set/restore must
    /// not poison the process cwd for parallel tests.
    struct CwdGuard(std::path::PathBuf);
    impl Drop for CwdGuard {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("cwdplant");
    write_file(&cwd.join("npx"));
    let planted = cwd.join("npx");
    let prev_cwd = std::env::current_dir().unwrap();
    // SAFETY of the race: tests in this binary that read cwd run
    // in parallel; the guard restores on every exit path
    // (including panic) and keeps the window tiny. Empty
    // components resolve against cwd at call time.
    std::env::set_current_dir(&cwd).unwrap();
    let _guard = CwdGuard(prev_cwd);
    let svc = service_in(dir.path(), false, Arch::X86_64, Libc::Musl);
    let install = seed_valid_node_cache(&svc);
    // Mixed lists (empty first AND empty last, around a real
    // nonexistent dir) must still never reach cwd: ordering
    // must not resurrect the empty component.
    let nowhere = dir.path().join("nowhere");
    for seam_dirs in [
        vec![PathBuf::new()],
        vec![PathBuf::new(), nowhere.clone()],
        vec![nowhere.clone(), PathBuf::new()],
    ] {
        let probe = svc.check_command_in_dirs("npx", &seam_dirs);
        let resolved = svc
            .resolve_command_scoped_in("npx", &seam_dirs, None, None)
            .await;
        assert_eq!(
            probe.status,
            CommandAvailability::Managed,
            "empty seam component {:?} must not probe cwd binary {}: {}",
            seam_dirs,
            planted.display(),
            probe.detail
        );
        match resolved.unwrap() {
            ResolvedCommand::Managed { program, .. } => {
                assert_eq!(program, install.join("bin").join("npx"));
            }
            other => panic!("managed cache must win over cwd plant, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn ensure_sweeps_stale_trash_when_install_present() {
    let dir = tempfile::tempdir().unwrap();
    // Enabled so the locked path runs: the pre-lock fast path
    // (try-lock) skips recovery/sweep by design, so the sweep
    // is only observable on the locked path below.
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("uv"));
    // Wrong digest so `is_installed` is false and ensure takes
    // the locked path (where recovery/sweep runs); a valid
    // install now short-circuits on the pre-lock cache hit.
    write_ok_marker(&install.join(".ok"), &"0".repeat(64));
    let stale = trash_path_for(&install, "cafe");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("junk"), b"x").unwrap();
    // The locked path proceeds to fetch after sweeping; use a
    // fetcher that fails so ensure stops, but the sweep (which
    // runs before fetch) must already have happened.
    let svc = svc.with_fetcher(std::sync::Arc::new(FailingFetcher));
    let _ = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await;
    assert!(!stale.exists(), "stale trash swept on entry");
}

/// Fetcher that blocks until released, for cancellation tests.
struct GatedFetcher {
    release: std::sync::Arc<tokio::sync::Notify>,
    body: Vec<u8>,
    /// Optional per-URL bodies (multi-runtime fixtures whose
    /// assets have different archive formats).
    by_url: Vec<(String, Vec<u8>)>,
}

#[async_trait::async_trait]
impl Fetcher for GatedFetcher {
    async fn fetch(
        &self,
        url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, FetchError> {
        self.release.notified().await;
        for (u, b) in &self.by_url {
            if url.contains(u.as_str()) {
                return Ok(b.clone());
            }
        }
        Ok(self.body.clone())
    }
}

#[tokio::test]
async fn cancelled_resolve_stops_waiting_on_download() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(
        std::sync::Arc::new(GatedFetcher {
            release: gate.clone(),
            body,
            by_url: Vec::new(),
        }),
    );
    let ct = tokio_util::sync::CancellationToken::new();
    let svc = std::sync::Arc::new(svc);
    let task_svc = svc.clone();
    let task_ct = ct.clone();
    let handle = tokio::spawn(async move {
        task_svc
            .resolve_command_scoped_in("uvx", &[], None, Some(task_ct))
            .await
    });
    // Probe during the in-flight download: non-blocking, not Managed.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        svc.check_command_in("uvx", &[]).status,
        CommandAvailability::Missing
    );
    ct.cancel();
    let err = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("resolve returns promptly after cancel")
        .expect("task completes")
        .unwrap_err();
    assert_eq!(
        err.client_code(),
        "upstream_unavailable",
        "cancelled install must back off, not park: {err:?}"
    );
    gate.notify_waiters();
}

/// Fetcher that fails permanently (e.g. pinned asset unpublished).
struct PermanentFetcher;

#[async_trait::async_trait]
impl Fetcher for PermanentFetcher {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, FetchError> {
        Err(FetchError::permanent("410 gone: pinned asset unpublished"))
    }
}

#[tokio::test]
async fn permanent_fetch_error_maps_to_config_not_unavailable() {
    // Composition: InstallError::Permanent must park as Config at
    // the resolve surface (supervisor must not retry-loop on a
    // permanently missing asset), mirroring the transient test.
    let dir = tempfile::tempdir().unwrap();
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl)
        .with_fetcher(std::sync::Arc::new(PermanentFetcher));
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    assert_eq!(
        err.client_code(),
        "upstream_config_error",
        "permanent must park, got {err:?}"
    );
    assert!(err.detail().contains("npx"), "{}", err.detail());
    assert!(
        err.detail().contains("410 gone"),
        "detail carries the permanent cause: {}",
        err.detail()
    );
}

/// Fetcher that fails transiently `fail_times` times, then serves
/// the body: deterministic stand-in for a flapping network, so the
/// transient-backoff composition is asserted on exact call counts
/// instead of timing sleeps.
struct FlakyFetcher {
    calls: std::sync::atomic::AtomicUsize,
    fail_times: usize,
    body: Vec<u8>,
}

#[async_trait::async_trait]
impl Fetcher for FlakyFetcher {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, FetchError> {
        let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        if n <= self.fail_times {
            Err(FetchError::transient(format!("simulated flap #{n}")))
        } else {
            Ok(self.body.clone())
        }
    }
}

#[tokio::test]
async fn transient_fetches_back_off_then_succeed_without_extra_fetch() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(FlakyFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        fail_times: 2,
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc.set_expected_sha256_for_test(digest_hex(&body));
    // Two resolves fail transiently (Unavailable = supervisor backs
    // off and retries); the third succeeds with exactly one more
    // fetch, and the fourth is a pure cache hit.
    for attempt in 1..=2 {
        let err = svc.resolve_command_in("uvx", &[]).await.unwrap_err();
        assert_eq!(
            err.client_code(),
            "upstream_unavailable",
            "attempt {attempt} must back off, got {err:?}"
        );
    }
    let resolved = svc.resolve_command_in("uvx", &[]).await.unwrap();
    assert!(
        matches!(resolved, ResolvedCommand::Managed { .. }),
        "{resolved:?}"
    );
    assert_eq!(fetcher.calls.load(std::sync::atomic::Ordering::SeqCst), 3);
    let _ = svc.resolve_command_in("uvx", &[]).await.unwrap();
    assert_eq!(
        fetcher.calls.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "cache hit must not refetch"
    );
}

#[tokio::test]
async fn ensure_root_as_regular_file_fails_permanent_without_ok() {
    // Deterministic read-only-root stand-in (works for any UID,
    // unlike chmod 0500 which root bypasses): the cache root is a
    // regular file, so no flavor dir can ever be created under it.
    let dir = tempfile::tempdir().unwrap();
    let file_root = dir.path().join("runtimes-file");
    std::fs::write(&file_root, b"x").unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(&file_root, true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let err = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, InstallError::Permanent(_)),
        "root-as-file must be permanent, got {err:?}"
    );
    assert!(
        !svc.install_dir(rt, Arch::X86_64, Libc::Musl)
            .join(".ok")
            .exists(),
        "failed install must not look installed"
    );
}

/// Fetcher blocked until `open` flips true: fetch-in-flight control
/// for cancellation tests without Notify permit bookkeeping.
struct ToggleFetcher {
    calls: std::sync::atomic::AtomicUsize,
    open: std::sync::Arc<std::sync::atomic::AtomicBool>,
    body: Vec<u8>,
}

#[async_trait::async_trait]
impl Fetcher for ToggleFetcher {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, FetchError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        while !self.open.load(std::sync::atomic::Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        Ok(self.body.clone())
    }
}

async fn wait_for_fetch_calls(calls: &std::sync::atomic::AtomicUsize, expected: usize) {
    for _ in 0..200 {
        if calls.load(std::sync::atomic::Ordering::SeqCst) >= expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("fetch never started (expected >= {expected} calls)");
}

fn staging_residue(svc: &RuntimeService, rt: &'static ManagedRuntime) -> Vec<PathBuf> {
    let flavor = svc
        .install_dir(rt, Arch::X86_64, Libc::Musl)
        .parent()
        .map(Path::to_path_buf);
    let Some(flavor) = flavor else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&flavor) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".staging-"))
        })
        .collect()
}

#[tokio::test]
async fn cancelled_install_then_retry_leaves_no_residue_and_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fetcher = std::sync::Arc::new(ToggleFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        open: open.clone(),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let svc = std::sync::Arc::new(svc);
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();

    // First attempt: cancel while the fetch is in flight.
    let ct = tokio_util::sync::CancellationToken::new();
    let task_svc = svc.clone();
    let task_ct = ct.clone();
    let handle = tokio::spawn(async move {
        task_svc
            .resolve_command_scoped_in("uvx", &[], None, Some(task_ct))
            .await
    });
    wait_for_fetch_calls(&fetcher.calls, 1).await;
    ct.cancel();
    let err = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("cancelled resolve returns promptly")
        .expect("task completes")
        .unwrap_err();
    assert_eq!(err.client_code(), "upstream_unavailable", "{err:?}");
    assert!(
        staging_residue(&svc, rt).is_empty(),
        "cancelled install must clean its staging dir: {:?}",
        staging_residue(&svc, rt)
    );

    // Retry with the gate open: succeeds cleanly, exactly one more
    // fetch, no residue left behind.
    open.store(true, std::sync::atomic::Ordering::SeqCst);
    let resolved = svc
        .resolve_command_scoped_in("uvx", &[], None, None)
        .await
        .unwrap();
    assert!(
        matches!(resolved, ResolvedCommand::Managed { .. }),
        "{resolved:?}"
    );
    assert_eq!(fetcher.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(
        staging_residue(&svc, rt).is_empty(),
        "successful install must not leave staging residue"
    );
    assert!(
        svc.install_dir(rt, Arch::X86_64, Libc::Musl)
            .join(".ok")
            .exists()
    );
}

#[tokio::test]
async fn cancelled_waiter_does_not_disturb_in_flight_install() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fetcher = std::sync::Arc::new(ToggleFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        open: open.clone(),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let svc = std::sync::Arc::new(svc);

    // Holder: blocked inside the fetch, holding the install guard.
    let holder_svc = svc.clone();
    let holder = tokio::spawn(async move {
        holder_svc
            .resolve_command_scoped_in("uvx", &[], None, None)
            .await
    });
    wait_for_fetch_calls(&fetcher.calls, 1).await;

    // Waiter: queues on the per-runtime install guard; cancel it.
    let waiter_ct = tokio_util::sync::CancellationToken::new();
    let waiter_svc = svc.clone();
    let task_ct = waiter_ct.clone();
    let waiter = tokio::spawn(async move {
        waiter_svc
            .resolve_command_scoped_in("uvx", &[], None, Some(task_ct))
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    waiter_ct.cancel();
    let werr = tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("cancelled waiter returns promptly, not after holder")
        .expect("task completes")
        .unwrap_err();
    assert_eq!(
        werr.client_code(),
        "upstream_unavailable",
        "waiter cancel maps to Transient: {werr:?}"
    );

    // Holder undisturbed: completes once the gate opens, with the
    // single fetch it started (the waiter never fetched).
    open.store(true, std::sync::atomic::Ordering::SeqCst);
    let resolved = tokio::time::timeout(Duration::from_secs(5), holder)
        .await
        .expect("holder completes")
        .expect("task completes")
        .unwrap();
    assert!(
        matches!(resolved, ResolvedCommand::Managed { .. }),
        "{resolved:?}"
    );
    assert_eq!(
        fetcher.calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "only the holder fetched"
    );
}

/// Sink that always fails: runtime events must never fail installs.
struct FailingSink;

impl fmcp_core::events::EventSink for FailingSink {
    fn append(
        &self,
        _event: fmcp_core::events::NewEvent,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), fmcp_core::error::FmcpError>> + Send + '_>>
    {
        Box::pin(async {
            Err(fmcp_core::error::FmcpError::Storage(
                "simulated sink outage".into(),
            ))
        })
    }
}

/// Sink that hangs: a spawned completion event must not gate
/// the resolve that already installed successfully.
struct SlowSink;

impl fmcp_core::events::EventSink for SlowSink {
    fn append(
        &self,
        _event: fmcp_core::events::NewEvent,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), fmcp_core::error::FmcpError>> + Send + '_>>
    {
        Box::pin(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok(())
        })
    }
}

#[tokio::test]
async fn slow_event_sink_does_not_delay_install() {
    // Ship #5 Minor: the "download installed" event was awaited
    // after the install completed, so a slow sink added its
    // full timeout to resolve latency. The event is spawned
    // like "started"/"failed"; resolve must return promptly.
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl)
        .with_fetcher(fetcher)
        .with_event_sink(std::sync::Arc::new(SlowSink));
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let t0 = std::time::Instant::now();
    let resolved = tokio::time::timeout(
        Duration::from_secs(10),
        svc.resolve_command_in("python3", &[]),
    )
    .await
    .expect("slow sink must not gate resolve")
    .unwrap();
    assert!(
        matches!(resolved, ResolvedCommand::Managed { .. }),
        "slow sink must not fail the install: {resolved:?}"
    );
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "resolve waited on the event sink for {:?}",
        t0.elapsed()
    );
}

#[tokio::test]
async fn failing_event_sink_does_not_fail_install() {
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl)
        .with_fetcher(fetcher)
        .with_event_sink(std::sync::Arc::new(FailingSink));
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let resolved = svc.resolve_command_in("python3", &[]).await.unwrap();
    assert!(
        matches!(resolved, ResolvedCommand::Managed { .. }),
        "sink outage must not fail the install: {resolved:?}"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn contended_resolve_refuses_uvx_when_python_shims_stay_stale() {
    // F1 remainder: the fast-path shim gate covers every uv
    // launcher, but the post-ensure recheck only covered
    // `python`/`python3`. Under contention (a peer holds the
    // install lock mid-backfill) `ensure` returns a cache hit
    // with backfill skipped, so a `uvx` resolve spawned with
    // stale downloads-enabled python shims resident in the
    // managed `bin/` prepended to the child's PATH — the exact
    // F1 class narrowed to a race window. The recheck must
    // cover `uv`/`uvx` too and answer Unavailable (retry after
    // the peer's backfill lands), never Managed.
    let dir = tempfile::tempdir().unwrap();
    let body = tiny_uv_tar_gz();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = svc
        .ensure_runtime_scoped_ct(rt, Arch::X86_64, Libc::Musl, None, None)
        .await
        .unwrap();
    const STALE_SHIM: &str =
        "#!/bin/sh\nexec \"$(dirname \"$0\")/uv\" run --no-project python3 \"$@\"\n";
    for name in ["python3", "python"] {
        let shim = install.join("bin").join(name);
        std::fs::write(&shim, STALE_SHIM).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    // Peer holds the install lock (mid-backfill) for the whole
    // resolve: ensure must take the contended no-backfill hit.
    let svc = std::sync::Arc::new(svc);
    let _peer_guard = svc
        .install_lock_arc(rt, Arch::X86_64, Libc::Musl)
        .lock_owned()
        .await;
    let err = svc.resolve_command_in("uvx", &[]).await.unwrap_err();
    drop(_peer_guard);
    assert_eq!(
        err.client_code(),
        "upstream_unavailable",
        "contended stale-shim uvx must back off, never spawn: {err:?}"
    );
    assert_eq!(
        fetcher.calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "no refetch may paper over a stale cache"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn contended_resolve_refuses_unhealed_symlink_launcher() {
    // Ship #5 test gap: the post-ensure `program.is_symlink()`
    // recheck had no pin — its shim twin is covered above, but
    // under contention the locked backfill that materializes
    // in-tree symlinks never runs, so a contended resolve could
    // spawn through the unhealed link. Hold the lock, seed an
    // unhealed in-tree symlink, expect Unavailable.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("runtimes");
    let svc = service_in(&root, true, Arch::X86_64, Libc::Musl);
    let rt = catalog().iter().find(|r| r.id == "node").unwrap();
    let install = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    write_file(&install.join("bin").join("node"));
    let payload = install
        .join("lib")
        .join("node_modules")
        .join("npm")
        .join("bin")
        .join("npx-cli.js");
    write_file(&payload);
    std::fs::write(&payload, b"#!/bin/sh\necho payload\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&payload, std::fs::Permissions::from_mode(0o755));
    }
    std::os::unix::fs::symlink(
        "../lib/node_modules/npm/bin/npx-cli.js",
        install.join("bin").join("npx"),
    )
    .unwrap();
    write_ok_marker(
        &install.join(".ok"),
        rt.asset(Arch::X86_64, Libc::Musl).unwrap().sha256,
    );
    normalize_test_root(&root);
    let svc = std::sync::Arc::new(svc);
    let _peer_guard = svc
        .install_lock_arc(rt, Arch::X86_64, Libc::Musl)
        .lock_owned()
        .await;
    // The fast path sees a healable symlink and falls through to
    // ensure; ensure takes the contended hit (lock held) and
    // must refuse to spawn through the still-symlinked program.
    let err = svc.resolve_command_in("npx", &[]).await.unwrap_err();
    drop(_peer_guard);
    assert_eq!(
        err.client_code(),
        "upstream_unavailable",
        "contended unhealed symlink must back off, never spawn: {err:?}"
    );
    // Layer pin (ship #6 round 2): the refusal must come from
    // the cache_hit transient ("runtime launcher awaiting
    // refresh"), not the post-ensure `is_symlink` recheck
    // ("launcher is awaiting refresh") — each layer alone has
    // a single-layer mutant that only the detail distinguishes.
    assert!(
        err.detail().contains("runtime launcher awaiting refresh"),
        "refusal must surface from the cache_hit layer: {}",
        err.detail()
    );
    assert!(
        install.join("bin").join("npx").is_symlink(),
        "contended resolve must not heal without the lock"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn fresh_install_materializes_in_tree_symlink_launchers() {
    // Ship #5 test gap: normalize_layout's fresh-install
    // materialization (tarball bin/npm|npx|corepack symlinks ->
    // plain copies pre-swap) had no automated pin — only the
    // unwired docker-smoke script exercised it. Feed a real
    // xz tarball with symlinked launchers through
    // fetch -> extract -> normalize -> swap, then resolve.
    let mut encoder = xz2::write::XzEncoder::new(Vec::new(), 6);
    {
        let mut tar = tar::Builder::new(&mut encoder);
        let node = b"#!/bin/sh\necho node\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(node.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, "pkg/bin/node", node.as_slice())
            .unwrap();
        let payload = b"#!/bin/sh\necho npm-payload\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(
            &mut header,
            "pkg/lib/node_modules/npm/bin/npx-cli.js",
            payload.as_slice(),
        )
        .unwrap();
        for name in ["npm", "npx", "corepack"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o777);
            header.set_entry_type(tar::EntryType::Symlink);
            header
                .set_link_name(format!("../lib/node_modules/npm/bin/{name}-cli.js"))
                .unwrap();
            header.set_cksum();
            tar.append_data(&mut header, format!("pkg/bin/{name}"), &b""[..])
                .unwrap();
        }
        tar.finish().unwrap();
    }
    let body = encoder.finish().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let resolved = svc.resolve_command_in("npx", &[]).await.unwrap();
    let ResolvedCommand::Managed { program, .. } = resolved else {
        panic!("fresh node install must resolve npx Managed, got {resolved:?}");
    };
    let md = std::fs::symlink_metadata(&program).unwrap();
    assert!(
        !md.file_type().is_symlink(),
        "fresh install must materialize bin/npx as a plain file pre-swap"
    );
    assert_eq!(
        std::fs::read(&program).unwrap(),
        b"#!/bin/sh\necho npm-payload\n",
        "materialized npx must be the payload copy"
    );
    // Second resolve exercises the trust-gated cache-hit path
    // (the original brick): must still resolve Managed.
    let again = svc.resolve_command_in("npx", &[]).await.unwrap();
    assert!(
        matches!(again, ResolvedCommand::Managed { .. }),
        "warm-cache second connect must not brick: {again:?}"
    );
}

#[test]
#[cfg(unix)]
fn finish_install_restrict_failure_rolls_back_to_prior_tree() {
    // Post-swap restrict failure (the new tree is already
    // swapped in with a valid `.ok`) must NOT strand the new
    // tree: the prior good install is restored from trash and
    // the error surfaces as Permanent. Without the rollback,
    // every later connect refuses via chain trust with no
    // re-download path — our own install bricking its cache.
    let body = tiny_uv_tar_gz();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    restrict_dir_0700(&root).unwrap();
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = root
        .join(format!("{}-{}", Arch::X86_64, Libc::Musl))
        .join("uv")
        .join(rt.version);
    // Prior good tree with a sentinel; the swap must preserve it.
    let prior = install.join("bin").join("uv");
    write_file(&prior);
    std::fs::write(&prior, b"prior-good-uv").unwrap();
    let staging = root.join("staging-test");
    std::fs::create_dir_all(&staging).unwrap();
    let pending = PendingInstall {
        rt,
        staging,
        install: install.clone(),
        expected: "0".repeat(64),
        format: ArchiveFormat::TarGz,
        trash_nonce: "testnonce".into(),
        fail_post_swap_restrict: true,
        plant_before_sweep: None,
        plant_after_sweep: None,
    };
    let err =
        finish_install(body, pending, None).expect_err("restrict failure must fail the install");
    assert!(
        matches!(err, InstallError::Permanent(_)),
        "restrict failure is deterministic, got {err:?}"
    );
    assert_eq!(
        std::fs::read(&prior).unwrap(),
        b"prior-good-uv",
        "rollback must restore the prior tree byte-for-byte"
    );
    assert!(
        !root
            .join(format!("{}-{}", Arch::X86_64, Libc::Musl))
            .join("uv")
            .join(format!("{}.old-testnonce", rt.version))
            .exists(),
        "trash must be consumed by the rollback"
    );
    let _ = std::fs::metadata(&install);
}

#[test]
#[cfg(unix)]
fn finish_install_rollback_survives_a_failed_park() {
    // Ship #8 Important: the rollback parked the unverifiable new
    // tree with `let _ = rename(install, new_trash)`. If that park
    // FAILS, the restore below collides with the still-present new
    // tree, so the prior — possibly only — good tree stays in
    // trash, where `recover_orphaned_swap` never adopts it (that
    // needs a MISSING install) and the next sweep deletes it.
    //
    // The park is forced to fail with real filesystem semantics:
    // rename onto a NON-EMPTY directory is ENOTEMPTY, and the park
    // name is derived from the nonce this test controls. Mutant:
    // dropping the `remove_dir_all` fallback leaves the prior tree
    // stranded and the sentinel assertion fails.
    let body = tiny_uv_tar_gz();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    restrict_dir_0700(&root).unwrap();
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let id_dir = root
        .join(format!("{}-{}", Arch::X86_64, Libc::Musl))
        .join("uv");
    let install = id_dir.join(rt.version);
    let prior = install.join("bin").join("uv");
    write_file(&prior);
    std::fs::write(&prior, b"prior-good-uv").unwrap();
    // Occupy the park destination so the rollback's rename collides.
    let blocker = id_dir.join(format!("{}.old-testnonce-rb", rt.version));
    std::fs::create_dir_all(blocker.join("occupied")).unwrap();
    let staging = root.join("staging-failed-park");
    std::fs::create_dir_all(&staging).unwrap();
    let pending = PendingInstall {
        rt,
        staging,
        install: install.clone(),
        expected: "0".repeat(64),
        format: ArchiveFormat::TarGz,
        trash_nonce: "testnonce".into(),
        fail_post_swap_restrict: true,
        plant_before_sweep: None,
        plant_after_sweep: None,
    };
    let err =
        finish_install(body, pending, None).expect_err("restrict failure must fail the install");
    assert!(
        matches!(err, InstallError::Permanent(_)),
        "restrict failure is deterministic, got {err:?}"
    );
    assert_eq!(
        std::fs::read(&prior).unwrap(),
        b"prior-good-uv",
        "a failed park must not cost the prior tree: it has to be restored"
    );
}

#[test]
#[cfg(unix)]
fn finish_install_restrict_failure_without_prior_tree_leaves_no_install() {
    // Ship #5: the `had_old=false` rollback arm was untested —
    // a first install whose post-swap restrict fails must
    // error Permanent and strand neither an install dir nor
    // a trash sibling behind.
    let body = tiny_uv_tar_gz();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    restrict_dir_0700(&root).unwrap();
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = root
        .join(format!("{}-{}", Arch::X86_64, Libc::Musl))
        .join("uv")
        .join(rt.version);
    let staging = root.join("staging-no-prior");
    std::fs::create_dir_all(&staging).unwrap();
    let pending = PendingInstall {
        rt,
        staging,
        install: install.clone(),
        expected: "0".repeat(64),
        format: ArchiveFormat::TarGz,
        trash_nonce: "testnonce".into(),
        fail_post_swap_restrict: true,
        plant_before_sweep: None,
        plant_after_sweep: None,
    };
    let err = finish_install(body, pending, None)
        .expect_err("restrict failure must fail the first install");
    assert!(
        matches!(err, InstallError::Permanent(_)),
        "restrict failure is deterministic, got {err:?}"
    );
    assert!(
        !install.exists(),
        "rolled-back first install must not strand an install dir"
    );
    let id_dir = root
        .join(format!("{}-{}", Arch::X86_64, Libc::Musl))
        .join("uv");
    let stranded: Vec<String> = std::fs::read_dir(&id_dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        stranded.iter().all(|n| !n.contains(".old-")),
        "no trash sibling may survive the rollback: {stranded:?}"
    );
}

#[cfg(unix)]
#[test]
fn finish_install_never_writes_ok_through_a_planted_symlink() {
    // Ship #7 High: the `.ok` marker was the last writer in
    // `finish_install` still following symlinks. A same-uid planter
    // that wins the race between extraction and the marker write
    // plants `staging/.ok -> outside/victim`; a following write
    // would truncate the victim. With `write_create_new` the open
    // collides (O_EXCL sees the link) and the install fails
    // Permanent instead.
    let body = tiny_uv_tar_gz();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    restrict_dir_0700(&root).unwrap();
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = root
        .join(format!("{}-{}", Arch::X86_64, Libc::Musl))
        .join("uv")
        .join(rt.version);
    let staging = root.join("staging-oklink");
    std::fs::create_dir_all(&staging).unwrap();
    // Relative, in-tree, dangling at plant time: the containment
    // sweep legitimately accepts it (its resolved target never
    // leaves dest), so ONLY the create-new writer can stop the
    // marker write from truncating `bin/uv` — the launcher.
    std::os::unix::fs::symlink(Path::new("bin").join("uv"), staging.join(".ok")).unwrap();
    let staging_check = staging.clone();
    let pending = PendingInstall {
        rt,
        staging,
        install: install.clone(),
        expected: "0".repeat(64),
        format: ArchiveFormat::TarGz,
        trash_nonce: "oklink".into(),
        fail_post_swap_restrict: false,
        plant_before_sweep: None,
        plant_after_sweep: None,
    };
    let err = finish_install(body, pending, None)
        .expect_err("a planted .ok symlink must fail the install, never be followed");
    assert!(
        matches!(err, InstallError::Permanent(_)),
        "deterministic write refusal, got {err:?}"
    );
    // Containment cannot be the refusing layer here (the link is
    // in-tree): the create-new open must collide instead.
    assert!(
        err.to_string().contains(".ok"),
        "refusal must name the marker write: {err}"
    );
    // The write that would truncate lands in STAGING (`bin/uv`,
    // the link's target), and the failed install means no
    // installed tree exists to inspect — so this must read the
    // staging tree, not the install path.
    assert!(
        staging_launcher_is_intact(&staging_check),
        "a followed marker write would truncate bin/uv with the digest"
    );
}

#[cfg(unix)]
#[test]
fn finish_install_pre_swap_sweep_refuses_planted_link() {
    // Ship #7 Medium: a same-uid planter can re-plant a link in
    // the window AFTER the extraction sweep ran. The pre-swap
    // sweep inside `finish_install` must refuse it; without that
    // second sweep the escaping link survives into the installed
    // tree (the `.ok` write and later writes through it then
    // follow). The `plant_before_sweep` seam plants deterministically
    // at the latest possible point before the swap.
    let body = tiny_uv_tar_gz();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    restrict_dir_0700(&root).unwrap();
    let victim = dir.path().join("victim");
    std::fs::write(&victim, b"SAFE").unwrap();
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = root
        .join(format!("{}-{}", Arch::X86_64, Libc::Musl))
        .join("uv")
        .join(rt.version);
    let staging = root.join("staging-planted");
    std::fs::create_dir_all(&staging).unwrap();
    let pending = PendingInstall {
        rt,
        staging,
        install,
        expected: "0".repeat(64),
        format: ArchiveFormat::TarGz,
        trash_nonce: "planted".into(),
        fail_post_swap_restrict: false,
        plant_before_sweep: Some(("bin/esc".into(), "../../../victim".into())),
        plant_after_sweep: None,
    };
    let err = finish_install(body, pending, None)
        .expect_err("a link planted after extraction must be refused before the swap");
    assert!(
        matches!(err, InstallError::Permanent(_)),
        "containment refusal is permanent, got {err:?}"
    );
    assert!(
        err.to_string().contains("escaping the install dir"),
        "refusal must come from the containment sweep: {err}"
    );
    assert_eq!(
        std::fs::read(&victim).unwrap(),
        b"SAFE",
        "outside victim must never be touched"
    );
}

#[cfg(unix)]
#[test]
fn finish_install_reverifies_the_swapped_in_tree() {
    // Ship #8 Important: the staging sweep runs BEFORE the rename,
    // so a link planted in that window used to survive into the
    // installed tree. The final re-verify runs on the SWAPPED-IN
    // tree; this seam plants exactly in that window. Mutant:
    // deleting the `sweep_symlink_containment(&pending.install)`
    // call lets the install succeed with an escaping link inside.
    let body = tiny_uv_tar_gz();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    restrict_dir_0700(&root).unwrap();
    let victim = dir.path().join("victim");
    std::fs::write(&victim, b"SAFE").unwrap();
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let install = root
        .join(format!("{}-{}", Arch::X86_64, Libc::Musl))
        .join("uv")
        .join(rt.version);
    let staging = root.join("staging-post-sweep");
    std::fs::create_dir_all(&staging).unwrap();
    let pending = PendingInstall {
        rt,
        staging,
        install: install.clone(),
        expected: "0".repeat(64),
        format: ArchiveFormat::TarGz,
        trash_nonce: "postsweep".into(),
        fail_post_swap_restrict: false,
        plant_before_sweep: None,
        plant_after_sweep: Some(("bin/esc".into(), "../../../victim".into())),
    };
    let err = finish_install(body, pending, None)
        .expect_err("a link planted in the sweep→rename window must be refused");
    assert!(
        matches!(err, InstallError::Permanent(_)),
        "containment refusal is permanent, got {err:?}"
    );
    assert!(
        err.to_string().contains("escaping the install dir"),
        "refusal must come from the final re-verify: {err}"
    );
    assert!(
        !install.exists(),
        "the poisoned tree must be rolled back, never left installed"
    );
    assert_eq!(
        std::fs::read(&victim).unwrap(),
        b"SAFE",
        "outside victim must never be touched"
    );
}

/// True when the launcher in `install` still holds the archive
/// payload rather than the 64-hex digest the `.ok` write carries,
/// i.e. the marker write did not follow a planted link. A missing
/// launcher proves nothing either way, so it is NOT treated as
/// intact: that made the assertion tautological on a path where
/// the install never happened.
#[cfg(unix)]
fn staging_launcher_is_intact(install: &Path) -> bool {
    match std::fs::read(install.join("bin").join("uv")) {
        Ok(body) => body != b"0".repeat(64),
        Err(_) => false,
    }
}

#[cfg(unix)]
#[test]
fn write_create_new_refuses_a_planted_link() {
    // The writer every install-tree file goes through: `create_new`
    // must fail on a pre-planted symlink instead of truncating its
    // target. Mutant: swapping `create_new(true)` for a truncating
    // open rewrites the victim and fails here.
    let dir = tempfile::tempdir().unwrap();
    let victim = dir.path().join("victim");
    std::fs::write(&victim, b"SAFE").unwrap();
    let planted = dir.path().join("planted");
    std::os::unix::fs::symlink(&victim, &planted).unwrap();
    let err = write_create_new(&planted, b"OVERWRITTEN").expect_err("must refuse the link");
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists, "{err}");
    assert_eq!(
        std::fs::read(&victim).unwrap(),
        b"SAFE",
        "victim must never be truncated through a planted link"
    );
}

#[tokio::test]
async fn managed_npx_finds_managed_node_via_sibling_path() {
    // Node-shaped archive: bin/node answers by echoing argv, bin/npx
    // delegates to bare `node` — resolvable ONLY through the managed
    // bin dir prepended to PATH (the managed_env contract). This is
    // the npx -> node sibling path end to end, minus a real spawn.
    // Every pinned Node asset is TarXz, so the fixture is a real
    // .tar.xz, not gz.
    let mut encoder = xz2::write::XzEncoder::new(Vec::new(), 6);
    {
        let mut tar = tar::Builder::new(&mut encoder);
        let node = b"#!/bin/sh\necho \"managed-node:$@\"\n";
        let npx = b"#!/bin/sh\nexec node \"$@\"\n";
        for (name, payload) in [("pkg/bin/node", node.as_slice()), ("pkg/bin/npx", npx)] {
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, name, payload).unwrap();
        }
        tar.finish().unwrap();
    }
    let body = encoder.finish().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let fetcher = std::sync::Arc::new(CountingFetcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        body: body.clone(),
    });
    let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher);
    svc.set_expected_sha256_for_test(digest_hex(&body));
    let resolved = svc.resolve_command_in("npx", &[]).await.unwrap();
    let (program, bin_dir) = match &resolved {
        ResolvedCommand::Managed { program, bin_dir } => (program.clone(), bin_dir.clone()),
        other => panic!("expected Managed npx, got {other:?}"),
    };
    assert_eq!(program, bin_dir.join("npx"));
    let out = std::process::Command::new(&program)
        .arg("--version")
        .env_clear()
        .env("PATH", &bin_dir)
        .output()
        .expect("npx shim executes");
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains("managed-node:--version"),
        "npx must find its managed node sibling via PATH: {text} (status {:?})",
        out.status
    );
}
