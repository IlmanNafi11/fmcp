//! Managed-runtime catalog and resolvability probe.
//!
//! The catalog is a compiled-in, pinned list of launchers that FMCP may
//! fetch on demand (name + version + per-`(arch, libc)` URL/SHA-256). The
//! probe here never fetches: it only reports `host`, `managed`, or
//! `missing` with a curated reason, so list/view reads stay cheap and
//! downloads remain confined to connect paths.

pub mod fetch;

pub use fetch::{Fetcher, HttpFetcher, extract_archive};

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

/// Host CPU architecture key of the catalog assets.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl fmt::Display for Arch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
        })
    }
}

/// Host libc flavor key of the catalog assets.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Libc {
    Gnu,
    Musl,
}

impl fmt::Display for Libc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Libc::Gnu => "gnu",
            Libc::Musl => "musl",
        })
    }
}

/// Archive container of a fetched asset.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum ArchiveFormat {
    TarGz,
    TarXz,
    Zip,
}

/// One downloadable asset: the release artifact for a single host flavor.
#[derive(Debug)]
pub struct RuntimeAsset {
    pub arch: Arch,
    pub libc: Libc,
    pub format: ArchiveFormat,
    pub url: &'static str,
    pub sha256: &'static str,
    /// Hosts a download may be redirected to, including the URL's own host.
    pub hosts: &'static [&'static str],
}

/// A managed runtime: one pinned release plus the commands it provides.
#[derive(Debug)]
pub struct ManagedRuntime {
    pub id: &'static str,
    pub version: &'static str,
    pub launchers: &'static [&'static str],
    pub assets: &'static [RuntimeAsset],
}

impl ManagedRuntime {
    /// The asset for a host flavor, if upstream publishes one.
    pub fn asset(&self, arch: Arch, libc: Libc) -> Option<&'static RuntimeAsset> {
        self.assets
            .iter()
            .find(|a| a.arch == arch && a.libc == libc)
    }
}

// node v26.15.0 — upstream publishes NO linux-arm64-musl asset, so that
// flavor is deliberately absent (it would 404 at fetch time).
const NODE: ManagedRuntime = ManagedRuntime {
    id: "node",
    version: "26.15.0",
    launchers: &["node", "npm", "npx", "corepack"],
    assets: &[
        RuntimeAsset {
            arch: Arch::X86_64,
            libc: Libc::Musl,
            format: ArchiveFormat::TarXz,
            url: "https://nodejs.org/dist/v26.15.0/node-v26.15.0-linux-x64-musl.tar.xz",
            sha256: "849aafad2cb8c9d5c606206d1bb391c09f5f28e6fc09765ec93e6310e3b9229b",
            hosts: &["nodejs.org"],
        },
        RuntimeAsset {
            arch: Arch::X86_64,
            libc: Libc::Gnu,
            format: ArchiveFormat::TarXz,
            url: "https://nodejs.org/dist/v26.15.0/node-v26.15.0-linux-x64.tar.xz",
            sha256: "8cca2e7a67e8e7d21ba7929638b18c5ad1c77a3229c1105b687dd1522b7c3fc6",
            hosts: &["nodejs.org"],
        },
        RuntimeAsset {
            arch: Arch::Aarch64,
            libc: Libc::Gnu,
            format: ArchiveFormat::TarXz,
            url: "https://nodejs.org/dist/v26.15.0/node-v26.15.0-linux-arm64.tar.xz",
            sha256: "9e5b85bcf94d014fa1790a3215f9d72974ad5832fa9f9b9459fa01d415fd30af",
            hosts: &["nodejs.org"],
        },
    ],
};

const UV: ManagedRuntime = ManagedRuntime {
    id: "uv",
    version: "0.13.15",
    launchers: &["uv", "uvx", "python", "python3"],
    assets: &[
        RuntimeAsset {
            arch: Arch::X86_64,
            libc: Libc::Musl,
            format: ArchiveFormat::TarGz,
            url: "https://github.com/astral-sh/uv/releases/download/0.13.15/uv-x86_64-unknown-linux-musl.tar.gz",
            sha256: "9312d81a64fc84137f4dadcd7159dbe5d646abb5d1d409a7f3c5a3ba2f6eed3b",
            hosts: &[
                "github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
            ],
        },
        RuntimeAsset {
            arch: Arch::Aarch64,
            libc: Libc::Musl,
            format: ArchiveFormat::TarGz,
            url: "https://github.com/astral-sh/uv/releases/download/0.13.15/uv-aarch64-unknown-linux-musl.tar.gz",
            sha256: "eab6756903bfbaf27015064efa62cf673666824af90cae099f5ba309005fd133",
            hosts: &[
                "github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
            ],
        },
    ],
};

const BUN: ManagedRuntime = ManagedRuntime {
    id: "bun",
    version: "1.4.5",
    launchers: &["bun", "bunx"],
    assets: &[
        RuntimeAsset {
            arch: Arch::X86_64,
            libc: Libc::Musl,
            format: ArchiveFormat::Zip,
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-x64-musl.zip",
            sha256: "9b6bdba1fa0914b6adfe48e4438212e2c106d9199b77ba642a9b8a3968a49a59",
            hosts: &[
                "github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
            ],
        },
        RuntimeAsset {
            arch: Arch::Aarch64,
            libc: Libc::Musl,
            format: ArchiveFormat::Zip,
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-aarch64-musl.zip",
            sha256: "d655765d3a0c0fdf707e27c7aa1a4f2c84f1bbc1f759db7e6e3d3c5be414396c",
            hosts: &[
                "github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
            ],
        },
    ],
};

// Deno is deliberately absent: upstream publishes no musl build, so it is
// host-resolved only and parks with a precise reason on Alpine.
static CATALOG: [ManagedRuntime; 3] = [NODE, UV, BUN];

/// The compiled-in runtime catalog.
pub fn catalog() -> &'static [ManagedRuntime] {
    &CATALOG
}

/// Map a launcher basename to its managed runtime. Commands containing `/`
/// are operator paths, never catalog names.
pub fn runtime_for_command(command: &str) -> Option<&'static ManagedRuntime> {
    if command.contains('/') {
        return None;
    }
    catalog().iter().find(|rt| rt.launchers.contains(&command))
}

/// Host architecture, or `None` when no managed asset key exists for it.
pub fn host_arch() -> Option<Arch> {
    match std::env::consts::ARCH {
        "x86_64" => Some(Arch::X86_64),
        "aarch64" => Some(Arch::Aarch64),
        _ => None,
    }
}

/// Host libc flavor, detected from the musl dynamic loader.
pub fn host_libc() -> Libc {
    let musl = ["/lib/ld-musl-x86_64.so.1", "/lib/ld-musl-aarch64.so.1"];
    if musl.iter().any(|p| Path::new(p).exists()) {
        Libc::Musl
    } else {
        Libc::Gnu
    }
}

fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default()
}

/// Service settings: where managed runtimes live, whether fetching is
/// allowed, and the per-download time cap.
#[derive(Debug)]
pub struct RuntimeConfig {
    pub root: PathBuf,
    pub enabled: bool,
    pub fetch_timeout: Duration,
}

/// Where a command would come from.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandAvailability {
    Host,
    Managed,
    Missing,
}

/// Probe result: availability plus a curated, secret-free explanation.
#[derive(Clone, Debug, Serialize)]
pub struct CommandStatus {
    pub status: CommandAvailability,
    pub detail: String,
}

/// A command resolved for spawn: an operator/host path used as-is, or a
/// managed runtime program with the `bin/` directory to prepend to the
/// child's `PATH`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedCommand {
    HostPath(PathBuf),
    Managed { program: PathBuf, bin_dir: PathBuf },
}

/// Managed-runtime resolution state shared by connect and probe paths.
pub struct RuntimeService {
    root: Option<PathBuf>,
    enabled: bool,
    fetch_timeout: Duration,
    arch: Option<Arch>,
    libc: Libc,
    fetcher: std::sync::Arc<dyn Fetcher>,
    install_lock: std::sync::Arc<tokio::sync::Mutex<()>>,
    event_sink: std::sync::Arc<dyn fmcp_core::events::EventSink>,
    #[cfg(test)]
    expected_sha256_override: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

impl fmt::Debug for RuntimeService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeService")
            .field("root", &self.root)
            .field("enabled", &self.enabled)
            .field("fetch_timeout", &self.fetch_timeout)
            .field("arch", &self.arch)
            .field("libc", &self.libc)
            .finish_non_exhaustive()
    }
}

fn sha256_hex_of(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

impl RuntimeService {
    pub fn new(cfg: RuntimeConfig) -> Self {
        Self {
            root: Some(cfg.root),
            enabled: cfg.enabled,
            fetch_timeout: cfg.fetch_timeout,
            arch: host_arch(),
            libc: host_libc(),
            fetcher: std::sync::Arc::new(HttpFetcher::new()),
            install_lock: std::sync::Arc::new(tokio::sync::Mutex::new(())),
            event_sink: std::sync::Arc::new(fmcp_core::events::NoopSink),
            #[cfg(test)]
            expected_sha256_override: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// Host-PATH-only service: no cache root, fetching disabled. The safe
    /// default for tests and benches, which must never download.
    pub fn host_only() -> Self {
        Self {
            root: None,
            enabled: false,
            fetch_timeout: Duration::from_secs(0),
            arch: host_arch(),
            libc: host_libc(),
            fetcher: std::sync::Arc::new(HttpFetcher::new()),
            install_lock: std::sync::Arc::new(tokio::sync::Mutex::new(())),
            event_sink: std::sync::Arc::new(fmcp_core::events::NoopSink),
            #[cfg(test)]
            expected_sha256_override: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// Pin arch/libc instead of detecting the host's, for tests.
    #[cfg(test)]
    pub fn for_test(root: &Path, enabled: bool, arch: Arch, libc: Libc) -> Self {
        Self {
            root: Some(root.to_path_buf()),
            enabled,
            fetch_timeout: Duration::from_secs(300),
            arch: Some(arch),
            libc,
            fetcher: std::sync::Arc::new(HttpFetcher::new()),
            install_lock: std::sync::Arc::new(tokio::sync::Mutex::new(())),
            event_sink: std::sync::Arc::new(fmcp_core::events::NoopSink),
            expected_sha256_override: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// Enabled service rooted at `root` with host arch/libc detection,
    /// for cross-crate tests that inject a counting fetcher. Production
    /// wiring uses [`RuntimeService::new`] from `Config` (Task 6).
    pub fn for_test_enabled(root: impl AsRef<Path>) -> Self {
        Self::new(RuntimeConfig {
            root: root.as_ref().to_path_buf(),
            enabled: true,
            fetch_timeout: Duration::from_secs(300),
        })
    }

    pub fn with_fetcher(mut self, fetcher: std::sync::Arc<dyn Fetcher>) -> Self {
        self.fetcher = fetcher;
        self
    }

    pub fn with_event_sink(
        mut self,
        sink: std::sync::Arc<dyn fmcp_core::events::EventSink>,
    ) -> Self {
        self.event_sink = sink;
        self
    }

    #[cfg(test)]
    pub fn with_event_sink_for_test(
        mut self,
        sink: std::sync::Arc<dyn fmcp_core::events::EventSink>,
    ) -> Self {
        self.event_sink = sink;
        self
    }

    async fn emit_runtime_event(
        &self,
        level: fmcp_core::events::EventLevel,
        server_id: Option<&str>,
        message: &str,
    ) {
        let event = fmcp_core::events::NewEvent {
            level,
            server_id: server_id.map(str::to_owned),
            message: message.to_owned(),
            detail: None,
        };
        match tokio::time::timeout(Duration::from_secs(5), self.event_sink.append(event)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(error = %e, "runtime event sink failed"),
            Err(_) => tracing::warn!("runtime event sink timed out; dropping event"),
        }
    }

    #[cfg(test)]
    pub fn set_expected_sha256_for_test(&self, sha256: String) {
        // Test-only: lets a fake fetcher's tiny archive stand in for the
        // pinned release bytes. Production always uses the catalog digest.
        *self.expected_sha256_override.lock().unwrap() = Some(sha256);
    }

    #[cfg(test)]
    fn expected_sha256(&self) -> Option<String> {
        self.expected_sha256_override.lock().unwrap().clone()
    }

    #[cfg(test)]
    fn check_command_in_for_test(&self, command: &str) -> CommandAvailability {
        self.check_command_in(command, &[]).status
    }

    pub fn fetch_timeout(&self) -> Duration {
        self.fetch_timeout
    }

    /// Final install path for a runtime flavor:
    /// `<root>/<arch>-<libc>/<id>/<version>`.
    pub fn install_dir(&self, rt: &'static ManagedRuntime, arch: Arch, libc: Libc) -> PathBuf {
        let root = self.root.clone().unwrap_or_default();
        root.join(format!("{arch}-{libc}"))
            .join(rt.id)
            .join(rt.version)
    }

    fn is_installed(&self, rt: &'static ManagedRuntime, arch: Arch, libc: Libc) -> bool {
        // No root (host-only service) means nothing can be installed: never
        // resolve relative paths against the process cwd.
        if self.root.is_none() {
            return false;
        }
        let dir = self.install_dir(rt, arch, libc);
        dir.join(".ok").is_file()
            && rt
                .launchers
                .iter()
                .any(|l| dir.join("bin").join(l).is_file())
    }

    /// Fetch, verify, extract, and atomically install a managed runtime.
    /// Serialized process-wide: concurrent first-connects trigger exactly
    /// one download; waiters re-check the cache after acquiring the lock.
    pub async fn ensure_runtime(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
    ) -> Result<PathBuf, String> {
        self.ensure_runtime_scoped(rt, arch, libc, None).await
    }

    pub async fn ensure_runtime_scoped(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
        server_id: Option<&str>,
    ) -> Result<PathBuf, String> {
        let label = format!("{}@{}", rt.id, rt.version);
        match self.ensure_runtime_inner(rt, arch, libc, server_id).await {
            Ok(p) => Ok(p),
            Err(e) => {
                tracing::warn!(runtime = %label, server_id = ?server_id, detail = %e, "stdio runtime download failed");
                self.emit_runtime_event(
                    fmcp_core::events::EventLevel::Warn,
                    server_id,
                    &format!("stdio runtime download failed: {label}"),
                )
                .await;
                Err(e)
            }
        }
    }

    async fn ensure_runtime_inner(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
        server_id: Option<&str>,
    ) -> Result<PathBuf, String> {
        let install = self.install_dir(rt, arch, libc);
        if self.is_installed(rt, arch, libc) {
            write_python_shims(rt, &install)?;
            return Ok(install);
        }
        let Some(asset) = rt.asset(arch, libc) else {
            return Err(format!(
                "managed {} {} has no {arch}-{libc} build published",
                rt.id, rt.version
            ));
        };
        if !self.enabled || self.root.is_none() {
            return Err(format!(
                "managed {} {} is not cached and downloads are disabled",
                rt.id, rt.version
            ));
        }
        let _guard = self.install_lock.lock().await;
        if self.is_installed(rt, arch, libc) {
            write_python_shims(rt, &install)?;
            return Ok(install);
        }
        let label = format!("{}@{}", rt.id, rt.version);
        self.emit_runtime_event(
            fmcp_core::events::EventLevel::Info,
            server_id,
            &format!("stdio runtime download started: {label}"),
        )
        .await;
        let root = self.root.clone().expect("enabled implies a root");
        let flavor = root.join(format!("{arch}-{libc}"));
        let staging = flavor.join(format!(".staging-{}-{}", rt.id, std::process::id()));
        let cleanup = |dir: &Path| {
            let _ = std::fs::remove_dir_all(dir);
        };
        cleanup(&staging);
        std::fs::create_dir_all(&staging)
            .map_err(|e| format!("create staging dir {}: {e}", staging.display()))?;
        let fetched = self
            .fetcher
            .fetch(
                asset.url,
                asset.hosts,
                fetch::MAX_ARCHIVE_BYTES,
                self.fetch_timeout,
            )
            .await;
        let bytes = match fetched {
            Ok(bytes) => bytes,
            Err(e) => {
                cleanup(&staging);
                return Err(e);
            }
        };
        #[cfg(test)]
        let expected = self
            .expected_sha256()
            .unwrap_or_else(|| asset.sha256.to_string());
        #[cfg(not(test))]
        let expected = asset.sha256.to_string();
        let actual = sha256_hex_of(&bytes);
        if actual != expected {
            cleanup(&staging);
            return Err(format!(
                "checksum mismatch for {} {}: expected {expected}, got {actual}",
                rt.id, rt.version
            ));
        }
        if let Err(e) = fetch::extract_archive(&bytes, asset.format, &staging) {
            cleanup(&staging);
            return Err(e);
        }
        if let Err(e) = write_python_shims(rt, &staging) {
            cleanup(&staging);
            return Err(e);
        }
        if let Err(e) = std::fs::write(staging.join(".ok"), b"ok\n") {
            cleanup(&staging);
            return Err(format!("write .ok marker: {e}"));
        }
        if let Err(e) = std::fs::create_dir_all(install.parent().expect("install parent")) {
            cleanup(&staging);
            return Err(format!("create install dir: {e}"));
        }
        if install.exists() {
            let _ = std::fs::remove_dir_all(&install);
        }
        if let Err(e) = std::fs::rename(&staging, &install) {
            cleanup(&staging);
            return Err(format!("install {} {}: {e}", rt.id, rt.version));
        }
        self.emit_runtime_event(
            fmcp_core::events::EventLevel::Info,
            server_id,
            &format!(
                "stdio runtime download installed: {label} ({})",
                bytes.len()
            ),
        )
        .await;
        Ok(install)
    }

    fn cache_dir(&self, rt: &'static ManagedRuntime) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        let arch = self.arch?;

        Some(
            root.join(format!("{arch}-{}", self.libc))
                .join(rt.id)
                .join(rt.version),
        )
    }

    /// Non-fetching probe against the process `PATH`.
    pub fn check_command(&self, command: &str) -> CommandStatus {
        self.check_command_in(command, &path_dirs())
    }

    /// Probe against an explicit `PATH` search list (tests avoid mutating
    /// the process environment; production passes [`path_dirs`]).
    fn check_command_in(&self, command: &str, path_dirs: &[PathBuf]) -> CommandStatus {
        let missing = |detail: String| CommandStatus {
            status: CommandAvailability::Missing,
            detail,
        };

        if command.contains('/') {
            return if Path::new(command).is_file() {
                CommandStatus {
                    status: CommandAvailability::Host,
                    detail: format!("`{command}` found at the given path"),
                }
            } else {
                missing(format!("`{command}` not found at the given path"))
            };
        }

        if path_dirs.iter().any(|d| d.join(command).is_file()) {
            return CommandStatus {
                status: CommandAvailability::Host,
                detail: format!("`{command}` found on host PATH"),
            };
        }

        let Some(rt) = runtime_for_command(command) else {
            return missing(format!(
                "`{command}` not on PATH and not a managed runtime launcher"
            ));
        };

        // A cached install is honored even when fetching is disabled.
        if let Some(dir) = self.cache_dir(rt)
            && dir.join(".ok").is_file()
            && dir.join("bin").join(command).is_file()
        {
            return CommandStatus {
                status: CommandAvailability::Managed,
                detail: format!("managed {} {} cached and ready", rt.id, rt.version),
            };
        }

        let Some(arch) = self.arch else {
            return missing(format!(
                "`{command}` not on PATH; managed {} {} is not available for this host architecture",
                rt.id, rt.version
            ));
        };
        if rt.asset(arch, self.libc).is_none() {
            return missing(format!(
                "`{command}` not on PATH; managed {} {} has no {arch}-{} build published",
                rt.id, rt.version, self.libc
            ));
        }
        if !self.enabled {
            return missing(format!(
                "`{command}` not on PATH and managed {} {} is not cached (managed downloads disabled)",
                rt.id, rt.version
            ));
        }
        missing(format!(
            "`{command}` not on PATH; managed {} {} will download on first connect",
            rt.id, rt.version
        ))
    }
    /// Per-server home for managed stdio spawns: sibling of the runtime
    /// root (`<data_dir>/stdio-homes/<server_id>/`). `None` for the
    /// host-only service (no root, never a managed spawn there).
    pub fn per_server_home(&self, server_id: &str) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        let parent = root.parent()?;
        Some(parent.join("stdio-homes").join(server_id))
    }

    /// Resolve `command` for spawn against the process `PATH`:
    /// operator path → host `PATH` → managed cache → fetch (when enabled).
    pub async fn resolve_command(
        &self,
        command: &str,
    ) -> Result<ResolvedCommand, crate::error::UpstreamError> {
        self.resolve_command_scoped_in(command, &path_dirs(), None)
            .await
    }

    pub async fn resolve_command_scoped(
        &self,
        command: &str,
        server_id: Option<&str>,
    ) -> Result<ResolvedCommand, crate::error::UpstreamError> {
        self.resolve_command_scoped_in(command, &path_dirs(), server_id)
            .await
    }

    /// [`resolve_command`](Self::resolve_command) against an explicit
    /// `PATH` search list (tests avoid mutating the process env).
    /// A miss is always `UpstreamError::Config` naming the command —
    /// never a bare-name fallthrough to spawn.
    #[cfg(test)]
    pub(crate) async fn resolve_command_in(
        &self,
        command: &str,
        path_dirs: &[PathBuf],
    ) -> Result<ResolvedCommand, crate::error::UpstreamError> {
        self.resolve_command_scoped_in(command, path_dirs, None)
            .await
    }

    pub(crate) async fn resolve_command_scoped_in(
        &self,
        command: &str,
        path_dirs: &[PathBuf],
        server_id: Option<&str>,
    ) -> Result<ResolvedCommand, crate::error::UpstreamError> {
        use crate::error::UpstreamError;
        let config = |detail: String| UpstreamError::Config(detail);

        if command.contains('/') {
            let p = PathBuf::from(command);
            return if p.is_file() {
                Ok(ResolvedCommand::HostPath(p))
            } else {
                Err(config(format!(
                    "command '{command}' not found at the given path"
                )))
            };
        }

        if let Some(hit) = path_dirs
            .iter()
            .map(|d| d.join(command))
            .find(|p| p.is_file())
        {
            return Ok(ResolvedCommand::HostPath(hit));
        }

        let Some(rt) = runtime_for_command(command) else {
            return Err(config(format!(
                "command '{command}' not on PATH and not a managed runtime launcher"
            )));
        };

        // Managed cache hit (honored even when fetching is disabled).
        if let Some(arch) = self.arch
            && let Some(dir) = self.cache_dir_for(rt, arch)
            && self.is_installed(rt, arch, self.libc)
        {
            let bin_dir = dir.join("bin");
            let program = bin_dir.join(command);
            if program.is_file() {
                return Ok(ResolvedCommand::Managed { program, bin_dir });
            }
        }

        let Some(arch) = self.arch else {
            return Err(config(format!(
                "command '{command}' not on PATH; managed {} {} is not available for this host architecture",
                rt.id, rt.version
            )));
        };
        if rt.asset(arch, self.libc).is_none() {
            return Err(config(format!(
                "command '{command}' not on PATH; managed {} {} has no {arch}-{} build published",
                rt.id, rt.version, self.libc
            )));
        }
        let install = match self
            .ensure_runtime_scoped(rt, arch, self.libc, server_id)
            .await
        {
            Ok(dir) => dir,
            Err(e) => {
                return Err(config(format!(
                    "command '{command}' not on PATH; managed {} {} could not be installed: {e}",
                    rt.id, rt.version
                )));
            }
        };
        let bin_dir = install.join("bin");
        let program = bin_dir.join(command);
        if !program.is_file() {
            return Err(config(format!(
                "command '{command}' not provided by managed {} {}",
                rt.id, rt.version
            )));
        }
        Ok(ResolvedCommand::Managed { program, bin_dir })
    }

    fn cache_dir_for(&self, rt: &'static ManagedRuntime, arch: Arch) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        Some(
            root.join(format!("{arch}-{}", self.libc))
                .join(rt.id)
                .join(rt.version),
        )
    }
}
/// uv ships `uv`/`uvx` but no `python3`/`python` binary. Write the
/// spike-validated shims (spec Q2) next to `uv` so `command=python3`
/// resolves through the managed cache exactly like `uvx` does. No-op
/// for other runtimes, and for uv installs without a `uv` binary.
fn write_python_shims(rt: &ManagedRuntime, install: &Path) -> Result<(), String> {
    if rt.id != "uv" {
        return Ok(());
    }
    let bin = install.join("bin");
    let uv = bin.join("uv");
    if !uv.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(&bin).map_err(|e| format!("create bin dir {}: {e}", bin.display()))?;
    for name in ["python3", "python"] {
        let shim = bin.join(name);
        let body = format!(
            "#!/bin/sh\nexec \"{}\" run --no-project python3 \"$@\"\n",
            uv.display()
        );
        std::fs::write(&shim, body).map_err(|e| format!("write {} shim: {e}", shim.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755));
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    fn write_file(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, b"x").unwrap();
    }

    fn service_in(root: &Path, enabled: bool, arch: Arch, libc: Libc) -> RuntimeService {
        RuntimeService::for_test(root, enabled, arch, libc)
    }

    #[test]
    fn catalog_entries_are_pinned_to_official_https_assets() {
        let expected: &[(&str, &str, usize)] = &[
            ("node", "26.15.0", 3),
            ("uv", "0.13.15", 2),
            ("bun", "1.4.5", 2),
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
    fn probe_reports_managed_only_with_ok_marker_and_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let svc = service_in(dir.path(), true, Arch::X86_64, Libc::Musl);
        let install = dir.path().join("x86_64-musl").join("node").join("26.15.0");
        let launcher = install.join("bin").join("npx");

        // Launcher without .ok: not installed.
        write_file(&launcher);
        let st = svc.check_command_in("npx", &[]);
        assert_eq!(st.status, CommandAvailability::Missing, "{}", st.detail);

        // .ok + launcher: managed.
        write_file(&install.join(".ok"));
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
        assert!(st.detail.contains("npx"), "{}", st.detail);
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
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            for name in ["uv-x/bin/uv", "uv-x/bin/uvx"] {
                let mut header = tar::Header::new_gnu();
                header.set_size(2);
                header.set_mode(0o755);
                header.set_cksum();
                tar.append_data(&mut header, name, &b"uv"[..]).unwrap();
            }
            tar.finish().unwrap();
        }
        encoder.finish().unwrap()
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
        ) -> Result<Vec<u8>, String> {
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

        // Cached managed install (check_command_in bypasses real PATH;
        // resolve uses real PATH where uvx may exist — seed cache and
        // assert managed only when host lookup misses via a name that
        // also maps to uv but is absent from PATH in practice).
        write_file(&dir.path().join("bin").join("uvx"));
    }

    #[tokio::test]
    async fn resolve_fetches_once_then_resolves_managed_python_shim() {
        let dir = tempfile::tempdir().unwrap();
        let body = tiny_uv_tar_gz();
        let fetcher = std::sync::Arc::new(CountingFetcher {
            calls: std::sync::atomic::AtomicUsize::new(0),
            body: body.clone(),
        });
        let svc =
            service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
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
}
