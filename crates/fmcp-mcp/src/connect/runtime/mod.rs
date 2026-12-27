//! Managed-runtime catalog and resolvability probe.
//!
//! The catalog is a compiled-in, pinned list of launchers that FMCP may
//! fetch on demand (name + version + per-`(arch, libc)` URL/SHA-256). The
//! probe here never fetches: it only reports `host`, `managed`, or
//! `missing` with a curated reason, so list/view reads stay cheap and
//! downloads remain confined to connect paths.

pub mod fetch;

pub use fetch::{DisabledFetcher, FetchError, Fetcher, HttpFetcher, extract_archive};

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
            arch: Arch::X86_64,
            libc: Libc::Gnu,
            format: ArchiveFormat::TarGz,
            url: "https://github.com/astral-sh/uv/releases/download/0.13.15/uv-x86_64-unknown-linux-gnu.tar.gz",
            sha256: "0bfe1e1319fcf977189b2cae1e39de6525f9412714a580b5c6d209d03e7dceab",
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
        RuntimeAsset {
            arch: Arch::Aarch64,
            libc: Libc::Gnu,
            format: ArchiveFormat::TarGz,
            url: "https://github.com/astral-sh/uv/releases/download/0.13.15/uv-aarch64-unknown-linux-gnu.tar.gz",
            sha256: "9c7ffc5ef480251577f6388ef1c09b5d717a61df5b23bdbd03ebf63ee9102767",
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
            arch: Arch::X86_64,
            libc: Libc::Gnu,
            format: ArchiveFormat::Zip,
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-x64.zip",
            sha256: "94559b3b528995a49452f9f2404cec74f2efd7d06e0a000a8cd214b02c3666eb",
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
        RuntimeAsset {
            arch: Arch::Aarch64,
            libc: Libc::Gnu,
            format: ArchiveFormat::Zip,
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-aarch64.zip",
            sha256: "18656a3bf0ea5641f5796ae4213b75255579a70a0fded2f337933785568cdf84",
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

/// Split a PATH value, dropping empty components. An empty component
/// (`::`, trailing `:`) means "current directory" to execvp; joining
/// it would resolve a bare command against the server cwd and let a
/// cwd-planted binary win ahead of the verified managed cache.
fn split_path_dirs(p: &std::ffi::OsStr) -> Vec<PathBuf> {
    std::env::split_paths(p)
        .filter(|d| !d.as_os_str().is_empty())
        .collect()
}

/// Cow view of `path_dirs` with empty components removed: an empty
/// component means cwd to execvp, so a planted binary there must
/// never shadow the verified managed cache at any seam. When no
/// component is empty the input slice is borrowed unchanged (no
/// allocation on the hot path); the owned buffer lives as long as
/// the returned cow. The single shared implementation keeps probe
/// and resolve from drifting (the drift class behind the F1 bug).
fn without_empty_path_components<'a>(path_dirs: &'a [PathBuf]) -> std::borrow::Cow<'a, [PathBuf]> {
    if path_dirs.iter().any(|d| d.as_os_str().is_empty()) {
        std::borrow::Cow::Owned(
            path_dirs
                .iter()
                .filter(|d| !d.as_os_str().is_empty())
                .cloned()
                .collect(),
        )
    } else {
        std::borrow::Cow::Borrowed(path_dirs)
    }
}

fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|p| split_path_dirs(&p))
        .unwrap_or_default()
}

/// Service settings: where managed runtimes live, whether fetching is
/// allowed, and the per-download time cap.
#[derive(Debug)]
pub struct RuntimeConfig {
    pub root: PathBuf,
    pub enabled: bool,
    pub fetch_timeout: Duration,
    /// Cross-runtime download concurrency cap: distinct runtimes install
    /// in parallel, but each archive is held in memory (up to the
    /// fetcher's 512 MiB cap, ~1 GiB decompressed), so the *sum* across
    /// runtimes must be bounded or first-connecting node+uv+bun can OOM
    /// the supervisor. Acquired after the per-runtime install lock and
    /// held through checksum + extraction inside the blocking install
    /// task, so same-runtime dedupe and the memory bound both hold even
    /// when the caller future is dropped.
    pub fetch_permits: usize,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            root: PathBuf::from("runtimes"),
            enabled: true,
            fetch_timeout: Duration::from_secs(300),
            fetch_permits: 1,
        }
    }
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

/// Install failure kind. `Transient` (network/timeout/5xx fetch) maps to
/// `Unavailable` at the resolve site so the supervisor backs off and
/// retries; every other failure is deterministic and parks as `Config`.
/// The `String` payload is raw detail — tracing only, never events/UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    Transient(String),
    Permanent(String),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InstallError::Transient(m) | InstallError::Permanent(m) => f.write_str(m),
        }
    }
}

impl InstallError {
    fn permanent(msg: impl Into<String>) -> Self {
        InstallError::Permanent(msg.into())
    }
    fn transient(msg: impl Into<String>) -> Self {
        InstallError::Transient(msg.into())
    }
    fn is_transient(&self) -> bool {
        matches!(self, InstallError::Transient(_))
    }
}

/// Managed-runtime resolution state shared by connect and probe paths.
pub struct RuntimeService {
    root: Option<PathBuf>,
    enabled: bool,
    fetch_timeout: Duration,
    arch: Option<Arch>,
    libc: Libc,
    fetcher: std::sync::Arc<dyn Fetcher>,
    fetch_semaphore: std::sync::Arc<tokio::sync::Semaphore>,
    install_locks: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
    >,
    event_sink: std::sync::Arc<dyn fmcp_core::events::EventSink>,
    /// Explicit PATH search dirs overriding the process `PATH`
    /// snapshot. Production always holds `None` (resolve/probe read
    /// the live env); tests inject `Some(vec![])` so a probe never
    /// depends on — or mutates — the process environment.
    path_dirs_override: Option<Vec<PathBuf>>,
    #[cfg(test)]
    expected_sha256_override:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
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

/// fsync a directory so a rename inside it is durable across power loss.
/// Failures are logged (warn), never propagated: durability is
/// best-effort here, but a silent failure would hide exactly the
/// torn-write case the fsync exists to prevent.
fn sync_dir(dir: &Path) {
    match std::fs::File::open(dir) {
        Ok(f) => {
            if let Err(e) = f.sync_all() {
                tracing::warn!(path = %dir.display(), error = %e, "fsync of install dir failed");
            }
        }
        Err(e) => {
            tracing::warn!(path = %dir.display(), error = %e, "open install dir for fsync failed");
        }
    }
}

/// Trash sibling for a swap: `<install>.old-<nonce>` as a sibling NAME
/// suffix (never `with_extension`, which would mangle dotted versions
/// like `0.13.15` into `0.13.old-…`).
fn trash_path_for(install: &Path, nonce: &str) -> PathBuf {
    let mut name = install
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.push_str(".old-");
    name.push_str(nonce);
    install.with_file_name(name)
}

/// Adopt or sweep a crash-orphaned install swap: a previous process may
/// have died between `install -> <version>.old-<nonce>` and
/// `staging -> install`, leaving no install and the good tree stranded
/// in trash. When the install dir is missing and exactly one trash
/// sibling exists, rename it back; otherwise remove stale trash dirs so
/// they cannot accumulate. Best-effort: never fails the caller.
fn recover_orphaned_swap(install: &Path) {
    let Some(parent) = install.parent() else {
        return;
    };
    let stem = install
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    // Symlink entries are never adopted or swept: a planted symlink
    // named like a trash sibling must not redirect the rename target
    // or turn `remove_dir_all` into a delete outside the cache (F1).
    let mut trash: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_symlink()))
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&format!("{stem}.old-")))
        })
        .collect();
    if trash.is_empty() {
        return;
    }
    if !install.exists()
        && trash.len() == 1
        && let Some(candidate) = trash.pop()
        && std::fs::rename(&candidate, install).is_ok()
    {
        sync_dir(parent);
        return;
    }
    if !install.exists() && trash.len() > 1 {
        // Ambiguous stranded trees: none can be told apart from a
        // torn swap, so all are swept — but say so loudly; a good
        // tree may be among them and the next ensure re-downloads.
        tracing::warn!(
            install = %install.display(),
            trash_count = trash.len(),
            "multiple orphaned swap trash siblings with no install; sweeping all"
        );
    }
    for p in trash {
        let _ = std::fs::remove_dir_all(&p);
    }
}

/// Cache-root trust verdict shared by every path that is about to
/// trust cached bytes (ensure, resolve cache-hit, probe):
/// `Trusted` only when the root exists as a NON-SYMLINK directory
/// owned by the process euid with no group/other write bits
/// (`mode & 0o022`). `NotInstalled` when the root simply does not
/// exist yet (nothing to trust, nothing planted). `Refused` carries
/// the curated reason and fails closed — tightening a loose root
/// to 0700 would still bless binaries planted before startup,
/// because the `.ok` marker is only a public-digest integrity
/// check, never authenticity.
#[derive(Debug, PartialEq, Eq)]
enum RootTrust {
    Trusted,
    NotInstalled,
    Refused(String),
}

/// Verdict for one launcher about to be resolved from the managed cache
/// (DR11): one place decides whether the cached tree is a hit, a
/// healable in-tree symlink, or refused, so probe and resolve cannot
/// disagree.
#[derive(Debug, PartialEq, Eq)]
enum CacheVerdict {
    Hit,
    Healable,
    Refused(String),
}

/// Effective uid from `/proc/self/status` (Linux), avoiding an
/// `unsafe` libc call. PLATFORM LIMITATION: `None` where `/proc` is
/// unavailable (non-Linux hosts) — the owner check is then skipped
/// silently and only symlink+mode gates remain. The production
/// target is Linux/Docker where `/proc` always exists; do not rely
/// on owner checks off-Linux. Cached per process: the euid cannot
/// change without exec, and the probe path consults it once per
/// STDIO row in a list response.
#[cfg(unix)]
fn process_euid() -> Option<u32> {
    static EUID: std::sync::LazyLock<Option<u32>> = std::sync::LazyLock::new(|| {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        status.lines().find_map(|line| {
            let rest = line.strip_prefix("Uid:")?;
            // Effective uid is the second field of `Uid: real eff saved fs`.
            rest.split_whitespace().nth(1)?.parse().ok()
        })
    });
    *EUID
}

/// One plain-directory trust check: not a symlink, owner == euid
/// (where discoverable), no group/other write bits. `label` names
/// the component in refusal messages. `NotFound` (any component, at
/// any depth) is `NotInstalled` — a half-seeded chain is simply not
/// installed, never trusted.
#[cfg(unix)]
fn dir_trust(path: &Path, label: &str, euid: Option<u32>) -> RootTrust {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => RootTrust::NotInstalled,
        Err(e) => RootTrust::Refused(format!("stat {label} {}: {e}", path.display())),
        Ok(md) => {
            if md.file_type().is_symlink() || !md.is_dir() {
                return RootTrust::Refused(format!(
                    "{label} {} is not a plain directory; refusing to trust it",
                    path.display()
                ));
            }
            if let Some(euid) = euid
                && md.uid() != euid
            {
                return RootTrust::Refused(format!(
                    "{label} {} is owned by uid {} (process euid {euid}); refusing to trust it",
                    path.display(),
                    md.uid()
                ));
            }
            let mode = md.permissions().mode();
            if mode & 0o022 != 0 {
                return RootTrust::Refused(format!(
                    "{label} {} is group/other-writable (mode {mode:o}); refusing to trust it - tighten it to 0700 or remove write access for others",
                    path.display()
                ));
            }
            RootTrust::Trusted
        }
    }
}

/// Trust check for a FILE component (launcher, `.ok` marker):
/// owner == euid where discoverable, never a symlink, and no
/// group/other write bits. Launchers are legitimately 0755, but a
/// `0664` launcher inside a `0755` chain would be writable by the
/// file's group, so the write bits are refused exactly like dirs.
#[cfg(unix)]
fn file_trust(path: &Path, label: &str, euid: Option<u32>) -> RootTrust {
    use std::os::unix::fs::MetadataExt as _;
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => RootTrust::NotInstalled,
        Err(e) => RootTrust::Refused(format!("stat {label} {}: {e}", path.display())),
        Ok(md) => {
            if md.file_type().is_symlink() || !md.is_file() {
                return RootTrust::Refused(format!(
                    "{label} {} is not a plain file; refusing to trust it",
                    path.display()
                ));
            }
            if let Some(euid) = euid
                && md.uid() != euid
            {
                return RootTrust::Refused(format!(
                    "{label} {} is owned by uid {} (process euid {euid}); refusing to trust it",
                    path.display(),
                    md.uid()
                ));
            }
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = md.permissions().mode();
                if mode & 0o022 != 0 {
                    return RootTrust::Refused(format!(
                        "{label} {} is group/other-writable (mode {mode:o}); refusing to trust it",
                        path.display()
                    ));
                }
            }
            RootTrust::Trusted
        }
    }
}

fn cache_root_trust(root: &Path) -> RootTrust {
    cache_root_trust_with_euid(root, None, process_euid())
}

/// Seam for tests: inject the expected euid instead of reading
/// `/proc` (`None` keeps the production "undiscoverable" skip).
/// `component` is `None` for the root-only check, or the relative
/// chain (`<arch>-<libc>/<id>/<version>`, plus `bin` for launcher
/// checks) verified component by component: a planted symlink or
/// loose mode at ANY depth refuses, closing the pre-seed hole
/// where only the root was gated.
#[cfg(unix)]
fn cache_root_trust_with_euid(
    root: &Path,
    component: Option<&Path>,
    euid: Option<u32>,
) -> RootTrust {
    match dir_trust(root, "runtime cache root", euid) {
        RootTrust::Trusted => {}
        other => return other,
    }
    let Some(component) = component else {
        return RootTrust::Trusted;
    };
    let mut cur = root.to_path_buf();
    for comp in component.components() {
        let std::path::Component::Normal(name) = comp else {
            continue;
        };
        cur.push(name);
        match dir_trust(&cur, "runtime cache path component", euid) {
            RootTrust::Trusted => {}
            other => return other,
        }
    }
    RootTrust::Trusted
}

#[cfg(not(unix))]
fn cache_root_trust(_root: &Path) -> RootTrust {
    RootTrust::Trusted
}

#[cfg(not(unix))]
fn cache_root_trust_with_euid(
    _root: &Path,
    _component: Option<&Path>,
    _euid: Option<u32>,
) -> RootTrust {
    RootTrust::Trusted
}

/// Flavor-only trust (`<arch>-<libc>`), checked BEFORE
/// `harden_runtime_root` tightens it to 0700: a pre-seeded
/// group/other-writable or symlinked flavor dir must refuse, never
/// be silently forgiven by the tightening that follows.
#[cfg(unix)]
fn flavor_trust(root: &Path, arch: Arch, libc: Libc) -> RootTrust {
    dir_trust(
        &root.join(format!("{arch}-{libc}")),
        "runtime cache flavor dir",
        process_euid(),
    )
}

#[cfg(not(unix))]
fn flavor_trust(_root: &Path, _arch: Arch, _libc: Libc) -> RootTrust {
    RootTrust::Trusted
}

/// Full chain trust for one cached install about to be executed:
/// root + flavor + id + version + `bin` as plain directories, then
/// the `.ok` marker and (when named) the launcher as plain
/// euid-owned files. Any deviation refuses — the `.ok` digest is
/// public, so component trust is the only barrier against binaries
/// planted under a trusted root.
///
/// `bin` is always checked, even when no launcher is named: the
/// pre-backfill verdict in `cache_hit` must refuse a planted
/// symlinked `bin` before any backfill write touches it, and a
/// name-based decision is what a string sentinel made forgeable
/// (ship #6 round 2).
#[cfg(unix)]
fn install_chain_trust(
    root: &Path,
    rt: &ManagedRuntime,
    arch: Arch,
    libc: Libc,
    launcher: Option<&str>,
) -> RootTrust {
    let euid = process_euid();
    let rel = Path::new(&format!("{arch}-{libc}"))
        .join(rt.id)
        .join(rt.version)
        .join("bin");
    match cache_root_trust_with_euid(root, Some(&rel), euid) {
        RootTrust::Trusted => {}
        other => return other,
    }
    let install = root
        .join(format!("{arch}-{libc}"))
        .join(rt.id)
        .join(rt.version);
    // `.ok` marker must be a plain file, never a symlink out of the
    // cache (its digest content is public by design).
    match file_trust(&install.join(".ok"), "runtime .ok marker", euid) {
        RootTrust::Trusted => {}
        other => return other,
    }
    if let Some(cmd) = launcher {
        match file_trust(&install.join("bin").join(cmd), "runtime launcher", euid) {
            RootTrust::Trusted => {}
            other => return other,
        }
    }
    RootTrust::Trusted
}

#[cfg(not(unix))]
fn install_chain_trust(
    _root: &Path,
    _rt: &ManagedRuntime,
    _arch: Arch,
    _libc: Libc,
    _launcher: Option<&str>,
) -> RootTrust {
    RootTrust::Trusted
}

/// Tighten a directory to `0700` where the platform supports modes.
/// Fallible: install paths propagate — a silently failed chmod
/// would leave our own tree group/other-writable, and the trust
/// gate would then permanently refuse it on the next cache hit
/// with no re-download path.
fn restrict_dir_0700(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("restrict {} to 0700: {e}", dir.display()))
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Best-effort variant for entry-time hardening of a possibly
/// pre-seeded, read-only cache root: the refusal gate is what
/// protects trust there (a read-only tree that cannot be tightened
/// still resolves; a writable-but-loose one is refused upstream).
fn restrict_dir_0700_best_effort(dir: &Path) {
    if let Err(e) = restrict_dir_0700(dir) {
        tracing::warn!(path = %dir.display(), error = %e, "entry-time 0700 tightening failed (gate still enforced)");
    }
}

/// Test-only entry points: `tempfile` roots inherit the host umask
/// (0775 under a permissive `0002` umask), which the F1 gate rightly
/// refuses. Normalize an existing plain directory root to `0700` so
/// fixtures model a trusted operator cache; tests that exercise
/// refusal set their loose mode explicitly after seeding. Symlinks
/// and non-directories are left untouched so refusal tests stay
/// honest. Compiled unconditionally because `for_test_enabled` is a
/// cross-crate test entry point (integration tests compile this lib
/// without `cfg(test)`); it is only ever called from those entry
/// points, never from production wiring.
fn normalize_test_root(root: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Ok(md) = std::fs::symlink_metadata(root)
            && md.is_dir()
            && !md.file_type().is_symlink()
        {
            let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = root;
    }
}

/// Tighten the runtime root and flavor dir to `0700` on every
/// `ensure_runtime_scoped_ct` entry — including cache hits and pre-seeded
/// caches — after the world-writable refusal above. Best-effort:
/// `restrict_dir_0700` ignores failures (read-only pre-seeded caches
/// still resolve; the refusal gate is what protects trust).
fn harden_runtime_root(root: &Path, arch: Arch, libc: Libc) {
    restrict_dir_0700_best_effort(root);
    restrict_dir_0700_best_effort(&root.join(format!("{arch}-{libc}")));
}

#[derive(Clone)]
struct PendingInstall {
    rt: &'static ManagedRuntime,
    staging: PathBuf,
    install: PathBuf,
    expected: String,
    format: ArchiveFormat,
    trash_nonce: String,
    /// Test seam: force the post-swap restrict step to fail so the
    /// rollback contract (prior tree restored, error surfaced) is
    /// pinned without a fault-injecting filesystem. Production
    /// construction always leaves this `false`.
    #[cfg(test)]
    fail_post_swap_restrict: bool,
    /// Test seam: `(link name, link target)` planted into the staging
    /// tree after extraction and before the pre-swap containment
    /// sweep, standing in for a same-uid planter that wins that
    /// window. Production construction always leaves this `None`.
    #[cfg(test)]
    plant_before_sweep: Option<(String, String)>,
    /// Test seam: `(link name, link target)` planted after the staging
    /// sweep and before the rename, standing in for a planter that
    /// wins the sweep→rename window. Pins the post-swap re-verify of
    /// the FINAL artifact. Production construction always `None`.
    #[cfg(test)]
    plant_after_sweep: Option<(String, String)>,
}

/// Transient error for a cancelled install phase: the supervisor backs
/// off and retries. One spelling, so cancel points cannot drift.
fn install_cancelled() -> InstallError {
    InstallError::Transient("runtime install cancelled".into())
}

/// Race `f` against `ct`: a fired token yields the cancellable `Transient`
/// error and drops `f` instead of waiting it out (DR10). Every cancel point
/// in the install path goes through this one select.
async fn cancel_or<F: Future>(
    ct: &Option<tokio_util::sync::CancellationToken>,
    f: F,
) -> Result<F::Output, InstallError> {
    match &ct {
        Some(token) => {
            tokio::select! {
                biased;
                _ = token.cancelled() => Err(install_cancelled()),
                out = f => Ok(out),
            }
        }
        None => Ok(f.await),
    }
}

/// Remove a staging tree on the blocking pool: a multi-thousand-file
/// runtime tree on the async executor would stall a worker. Failure to
/// remove is intentionally ignored (best-effort residue cleanup).
async fn cleanup_staging(dir: PathBuf) {
    let _ = tokio::task::spawn_blocking(move || {
        let _ = std::fs::remove_dir_all(dir);
    })
    .await;
}

/// Run `r`; on `Err`, clean the staging tree before returning the error
/// (DR10). Success keeps the staging path for the swap-in.
async fn with_staging_cleanup<T, F>(staging: PathBuf, r: F) -> Result<T, InstallError>
where
    F: Future<Output = Result<T, InstallError>>,
{
    match r.await {
        Ok(v) => Ok(v),
        Err(e) => {
            cleanup_staging(staging).await;
            Err(e)
        }
    }
}

/// Test seam: which window a planted link stands in for.
#[cfg(test)]
#[derive(Clone, Copy)]
enum PlantPhase {
    /// After extraction and before the pre-swap containment sweep.
    BeforeSweep,
    /// After the staging sweep and before the rename.
    AfterSweep,
}

/// Test seam: plant `(name, target)` into the staging tree for `phase`.
/// Production builds compile no plant at all (DR9).
#[cfg(test)]
fn inject_test_link(pending: &PendingInstall, phase: PlantPhase) -> Result<(), InstallError> {
    let planted = match phase {
        PlantPhase::BeforeSweep => pending.plant_before_sweep.as_ref(),
        PlantPhase::AfterSweep => pending.plant_after_sweep.as_ref(),
    };
    let Some((name, target)) = planted else {
        return Ok(());
    };
    let link = pending.staging.join(name);
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| InstallError::permanent(format!("plant parent: {e}")))?;
    }
    std::os::unix::fs::symlink(target, &link)
        .map_err(|e| InstallError::permanent(format!("plant link: {e}")))?;
    Ok(())
}

/// Swap the staged tree into place: park any prior tree under `trash`,
/// rename staging in, and sync the parent. Returns `(trash, had_old)`
/// so a later restrict failure can roll back (DR9).
fn publish_swap(pending: &PendingInstall, parent: &Path) -> Result<(PathBuf, bool), InstallError> {
    let trash = trash_path_for(&pending.install, &pending.trash_nonce);
    let had_old = pending.install.exists();
    if had_old {
        let _ = std::fs::remove_dir_all(&trash);
        std::fs::rename(&pending.install, &trash)
            .map_err(|e| InstallError::permanent(format!("install swap aside: {e}")))?;
    }
    if let Err(e) = std::fs::rename(&pending.staging, &pending.install) {
        if had_old {
            let _ = std::fs::rename(&trash, &pending.install);
        }
        return Err(InstallError::permanent(format!("install swap in: {e}")));
    }
    // The swap-in must be durable before the old tree is dropped.
    sync_dir(parent);
    Ok((trash, had_old))
}

/// This parent chain was just created with umask modes (0775 on many
/// hosts) — and the trust gate refuses group/other-writable components on
/// the NEXT cache hit. Tighten every directory we just made (flavor, id,
/// version, bin) to 0700 so our own install always passes the gate it must
/// survive. A failed chmod FAILS the install (Permanent): swallowing it
/// would park our own tree permanently on the next cache hit (DR9).
fn restrict_installed_tree(pending: &PendingInstall) -> Result<(), InstallError> {
    let restrict = |dir: &Path| {
        restrict_dir_0700(dir).map_err(|e| InstallError::permanent(format!("{e} (post-swap)")))
    };
    #[cfg(test)]
    if pending.fail_post_swap_restrict {
        return Err(InstallError::permanent(
            "forced post-swap restrict failure (test seam)",
        ));
    }
    // The staging sweep ran BEFORE the rename, so a link planted in the
    // sweep→rename window would survive into the installed tree unchecked.
    // Re-verify the FINAL artifact — the tree this process will later
    // trust — so that window is detected and rolled back instead of merely
    // narrowed (ship #8 Important). Use-time gates remain the backstop for
    // anything raced in after this point, which no in-process check can
    // cover.
    fetch::sweep_symlink_containment(&pending.install).map_err(InstallError::permanent)?;
    restrict(&pending.install)?;
    // `bin/` may legitimately be absent (an archive without launchers
    // installs fine and parks Config at resolve); only tighten directories
    // that exist. A present-but-unrestrictable dir still fails the install
    // above.
    if pending.install.join("bin").exists() {
        restrict(&pending.install.join("bin"))?;
    }
    if let Some(id_dir) = pending.install.parent() {
        restrict(id_dir)?;
        if let Some(flavor_dir) = id_dir.parent() {
            restrict(flavor_dir)?;
        }
    }
    Ok(())
}

/// Roll back a failed post-swap restrict: park the unverifiable new tree
/// under a fresh trash name, restore the prior tree (if any), and drop the
/// new tree (DR9).
///
/// The install path must be CLEAR before the restore, or the restore
/// collides and the prior — possibly only — good tree stays in trash,
/// where `recover_orphaned_swap` will not adopt it (that needs a MISSING
/// install) and will sweep it with everything else. So a failed park falls
/// back to deleting the unverifiable new tree in place; only then does the
/// restore run. Both failures are logged: either leaves a state the next
/// ensure can recover from, but silently is exactly how a good tree got
/// swept before (ship #8 Important).
fn rollback_swap(pending: &PendingInstall, trash: &Path, had_old: bool, parent: &Path) {
    let new_trash = trash_path_for(&pending.install, &format!("{}-rb", pending.trash_nonce));
    if std::fs::rename(&pending.install, &new_trash).is_err()
        && let Err(drop_err) = std::fs::remove_dir_all(&pending.install)
    {
        tracing::warn!(
            install = %pending.install.display(),
            error = %drop_err,
            "rollback could not park or drop the unverifiable new tree"
        );
    }
    if had_old && let Err(restore_err) = std::fs::rename(trash, &pending.install) {
        tracing::warn!(
            prior = %trash.display(),
            install = %pending.install.display(),
            error = %restore_err,
            "rollback could not restore the prior install; it stays in trash for recover_orphaned_swap"
        );
    }
    sync_dir(parent);
    let _ = std::fs::remove_dir_all(&new_trash);
    sync_dir(parent);
}

fn finish_install(
    bytes: Vec<u8>,
    pending: PendingInstall,
    ct: Option<tokio_util::sync::CancellationToken>,
) -> Result<usize, InstallError> {
    // Cancellation between phases: the blocking task itself cannot
    // be aborted mid-phase, but a cancelled install stops before the
    // next phase (and crucially before the rename swap) so a caller
    // that timed out never leaves a half-swapped tree that a retry
    // then races. The staging dir is cleaned by the caller on error.
    let byte_len = bytes.len();
    if ct.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(install_cancelled());
    }
    if let Err(e) = fetch::extract_archive(&bytes, pending.format, &pending.staging) {
        return Err(InstallError::permanent(e));
    }
    drop(bytes);
    if ct.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(install_cancelled());
    }
    if let Err(e) = normalize_layout(pending.rt, &pending.staging) {
        return Err(InstallError::permanent(e));
    }
    if let Err(e) = write_python_shims(pending.rt, &pending.staging) {
        return Err(InstallError::permanent(e));
    }
    if ct.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(install_cancelled());
    }
    #[cfg(test)]
    inject_test_link(&pending, PlantPhase::BeforeSweep)?;
    let ok_path = pending.staging.join(".ok");
    // `create_new`, never `fs::write`: the staging tree is ours, but a
    // same-uid planter racing this window could have planted `.ok` as a
    // symlink, and a following write would truncate its target outside
    // the tree. Every other writer in this path already uses the
    // create-new/nonce discipline; the marker is the last one that did
    // not (ship #7 High).
    //
    // The mode rides the open handle (fchmod) for the same reason: the
    // F1 file gate refuses group/other-writable files, so the marker is
    // created 0644, but a path-based chmod afterwards would follow a
    // link re-planted in the gap. A failed mode/write must FAIL the
    // install: swallowing it would park our own tree permanently on the
    // next cache hit (gate refuses the marker, `is_installed` still
    // true, no re-download path).
    if let Err(e) = write_create_new_mode(
        &ok_path,
        format!("{}\n", pending.expected).as_bytes(),
        Some(0o644),
    ) {
        return Err(InstallError::permanent(format!("write .ok marker: {e}")));
    }
    // Final containment verdict immediately before the swap: the sweep
    // inside `extract_archive` ran before normalize/shims, leaving a
    // window in which a planted link could be re-created. Re-running it
    // here shrinks that window to the rename itself (ship #7 Medium);
    // the use-time trust gates remain the backstop.
    if let Err(e) = fetch::sweep_symlink_containment(&pending.staging) {
        return Err(InstallError::permanent(e));
    }
    #[cfg(test)]
    inject_test_link(&pending, PlantPhase::AfterSweep)?;
    sync_tree(&pending.staging);
    let parent = pending
        .install
        .parent()
        .ok_or_else(|| {
            InstallError::permanent(format!(
                "install path {} has no parent",
                pending.install.display()
            ))
        })?
        .to_path_buf();
    std::fs::create_dir_all(&parent)
        .map_err(|e| InstallError::permanent(format!("create install dir: {e}")))?;
    let (trash, had_old) = publish_swap(&pending, &parent)?;
    // The prior tree is NOT dropped until restrict succeeds: on failure
    // the new tree is renamed aside and the prior tree restored, so a
    // post-swap IO error can never strand a good prior install.
    if let Err(e) = restrict_installed_tree(&pending) {
        rollback_swap(&pending, &trash, had_old, &parent);
        return Err(e);
    }
    if had_old {
        let _ = std::fs::remove_dir_all(&trash);
        sync_dir(&parent);
    }
    Ok(byte_len)
}

/// True when `path` is a regular file the process could exec: on unix
/// an execute bit must be set, so a `0644` file probing as `Host`/
/// `Managed` cannot later fail spawn and park. Non-unix falls back to
/// regular-file existence (no mode bits to consult).
/// Public(crate) spelling for `stdio::resolve_host_only`, which used
/// to construct a throwaway host-only service per call just to
/// borrow this predicate.
pub(crate) fn is_executable_file_pub(path: &Path) -> bool {
    is_executable_file(path)
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        match std::fs::metadata(path) {
            Ok(md) => md.is_file() && md.permissions().mode() & 0o111 != 0,
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Production fetcher for a service: the real HTTP fetcher, or — when
/// TLS client construction fails on a broken platform store — a loudly
/// logged [`DisabledFetcher`] so the process degrades to host-only
/// resolution (cached installs still honored) instead of panicking at
/// startup. The failure is logged once here, the only construction site.
fn production_fetcher() -> std::sync::Arc<dyn Fetcher> {
    fetcher_or_disabled(HttpFetcher::try_new())
}

/// Degradation seam: TLS client construction failure lands here.
/// Testable without a broken platform store — the `Err` arm is
/// proven by `tls_failure_degrades_to_disabled_fetcher` below.
fn fetcher_or_disabled(result: Result<HttpFetcher, String>) -> std::sync::Arc<dyn Fetcher> {
    match result {
        Ok(f) => std::sync::Arc::new(f),
        Err(e) => {
            tracing::error!(
                error = %e,
                "managed runtime download client unavailable; degrading to host-only resolution"
            );
            std::sync::Arc::new(DisabledFetcher)
        }
    }
}

fn new_fetch_semaphore(permits: usize) -> std::sync::Arc<tokio::sync::Semaphore> {
    std::sync::Arc::new(tokio::sync::Semaphore::new(permits.max(1)))
}

/// Free-function body of the staging sweep so it can run inside
/// `spawn_blocking` without a service handle. Symlink entries are
/// never followed or removed through (F1 discipline; a planted
/// symlink named like staging must not redirect deletion outside
/// the cache), and the match is id-scoped so sibling runtimes'
/// active staging trees survive.
fn sweep_staging_orphans_at(root: &Path, rt: &ManagedRuntime, arch: Arch, libc: Libc) {
    let flavor = root.join(format!("{arch}-{libc}"));
    let Ok(entries) = std::fs::read_dir(&flavor) else {
        return;
    };
    let prefix = format!(".staging-{}-", rt.id);
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_symlink()) {
            continue;
        }
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Recursively remove one managed stdio home. Every descendant is
/// classified with `symlink_metadata` first: a symlink (or any other
/// non-directory) is unlinked, never entered, so a planted link cannot
/// redirect the reclaim outside the home. Directories are emptied first
/// and then removed, which keeps the same guarantee at every level.
fn remove_home_tree(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            remove_home_tree(&entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    std::fs::remove_dir(dir)
}

impl RuntimeService {
    pub fn new(cfg: RuntimeConfig) -> Self {
        let permits = cfg.fetch_permits;
        Self {
            root: Some(cfg.root),
            enabled: cfg.enabled,
            fetch_timeout: cfg.fetch_timeout,
            arch: host_arch(),
            libc: host_libc(),
            fetcher: production_fetcher(),
            fetch_semaphore: new_fetch_semaphore(permits),
            install_locks: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            event_sink: std::sync::Arc::new(fmcp_core::events::NoopSink),
            path_dirs_override: None,
            #[cfg(test)]
            expected_sha256_override: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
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
            fetcher: std::sync::Arc::new(DisabledFetcher),
            fetch_semaphore: new_fetch_semaphore(1),
            install_locks: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            event_sink: std::sync::Arc::new(fmcp_core::events::NoopSink),
            path_dirs_override: None,
            #[cfg(test)]
            expected_sha256_override: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
        }
    }

    /// Pin arch/libc instead of detecting the host's, for tests.
    #[cfg(test)]
    pub fn for_test(root: &Path, enabled: bool, arch: Arch, libc: Libc) -> Self {
        normalize_test_root(root);
        Self {
            root: Some(root.to_path_buf()),
            enabled,
            fetch_timeout: Duration::from_secs(300),
            arch: Some(arch),
            libc,
            fetcher: production_fetcher(),
            fetch_semaphore: new_fetch_semaphore(1),
            install_locks: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            event_sink: std::sync::Arc::new(fmcp_core::events::NoopSink),
            path_dirs_override: None,
            expected_sha256_override: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
        }
    }

    /// Enabled service rooted at `root` with host arch/libc detection,
    /// for cross-crate tests that inject a counting fetcher. Production
    /// wiring uses [`RuntimeService::new`] from `Config` (Task 6).
    pub fn for_test_enabled(root: impl AsRef<Path>) -> Self {
        normalize_test_root(root.as_ref());
        Self::new(RuntimeConfig {
            root: root.as_ref().to_path_buf(),
            enabled: true,
            fetch_timeout: Duration::from_secs(300),
            fetch_permits: 1,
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

    /// Pin the PATH search dirs for resolve/probe instead of reading
    /// the process env. Tests use `vec![]` so a managed-runtime probe
    /// is deterministic without mutating the process-global `PATH`
    /// (which races every other test in the binary).
    pub fn with_path_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.path_dirs_override = Some(dirs);
        self
    }

    fn effective_path_dirs(&self) -> Vec<PathBuf> {
        self.path_dirs_override.clone().unwrap_or_else(path_dirs)
    }

    async fn emit_runtime_event(
        &self,
        level: fmcp_core::events::EventLevel,
        server_id: Option<&str>,
        message: &str,
    ) {
        let event = fmcp_core::events::NewEvent::lifecycle(
            level,
            server_id.map(str::to_owned),
            message.to_owned(),
            None,
        );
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
        // Wildcard key: applies to every runtime (legacy single-body
        // fixtures). Multi-runtime fixtures use the per-runtime setter.
        self.expected_sha256_override
            .lock()
            .unwrap()
            .insert("*".to_string(), sha256);
    }

    #[cfg(test)]
    pub fn set_expected_sha256_for_runtime_for_test(&self, runtime_id: &str, sha256: String) {
        self.expected_sha256_override
            .lock()
            .unwrap()
            .insert(runtime_id.to_string(), sha256);
    }

    #[cfg(test)]
    fn expected_sha256(&self, runtime_id: &str) -> Option<String> {
        let map = self.expected_sha256_override.lock().unwrap();
        map.get(runtime_id)
            .cloned()
            .or_else(|| map.get("*").cloned())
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
        self.is_installed_for(rt, arch, libc, None)
    }

    /// One cache-hit trust gate for a launcher, shared by the probe and
    /// resolve fast paths (DR11). `Hit`: the digest-verified marker,
    /// current shims and the F1 trust chain all pass. `Healable`: an
    /// upstream Node-shaped in-tree symlink that the locked ensure
    /// materializes on first connect. `Refused(reason)`: anything else
    /// that must not be spawned (planted link, loose modes, foreign
    /// owner).
    /// `None` means no digest-verified cache entry is a candidate (or the
    /// `uv` shims are stale), so the caller falls through to its
    /// download / ensure path.
    fn cached_launcher_verdict(
        &self,
        rt: &'static ManagedRuntime,
        command: &str,
    ) -> Option<CacheVerdict> {
        let arch = self.arch?;
        let install_dir = self.install_dir(rt, arch, self.libc);
        if !self.is_installed_for(rt, arch, self.libc, Some(command))
            || (rt.id == "uv" && !python_shims_current(&install_dir))
        {
            return None;
        }
        match self.chain_trust_verdict(rt, arch, self.libc, Some(command)) {
            RootTrust::Refused(reason) => {
                if in_tree_symlink_target(&install_dir, &install_dir.join("bin").join(command))
                    .is_some()
                {
                    Some(CacheVerdict::Healable)
                } else {
                    Some(CacheVerdict::Refused(reason))
                }
            }
            RootTrust::Trusted | RootTrust::NotInstalled => Some(CacheVerdict::Hit),
        }
    }

    /// Trust verdict for a cached install about to be trusted:
    /// `Refused(reason)` when any component of the chain (root,
    /// flavor, id, version, `bin`, launcher, `.ok`) fails the F1
    /// gate; `Trusted` otherwise (including no-root / not-installed,
    /// where the installed predicate already returned false).
    fn chain_trust_verdict(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
        launcher: Option<&str>,
    ) -> RootTrust {
        let Some(root) = self.root.as_deref() else {
            return RootTrust::Trusted;
        };
        install_chain_trust(root, rt, arch, libc, launcher)
    }

    /// One cache-hit stanza shared by the pre-lock, locked, and
    /// disabled-recovery paths (previously copy-pasted three times —
    /// drift here is how a fix lands on resolve but not probe):
    /// chain-trust verdict for EVERY launcher of the runtime (a
    /// group-writable launcher must refuse here even when the caller
    /// asked about the runtime, not that binary — resolve/probe check
    /// `Some(command)`, this stanza is the strictest of the three),
    /// then optional shim backfill on the blocking pool.
    ///
    /// `backfill` must be true only while the caller holds the
    /// per-runtime install lock: backfill writes shims into the tree,
    /// and writing during another task's swap (rename-aside) races
    /// the lifecycle. Callers without the lock pass false and rely on
    /// the lock holder's `finish_install` (fresh shims) or a later
    /// locked ensure (pre-upgrade backfill). Caller must have
    /// established `is_installed`.
    async fn cache_hit(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
        install: PathBuf,
        backfill: bool,
    ) -> Result<PathBuf, InstallError> {
        // Directory chain + `bin` + `.ok` gate FIRST: an untrusted
        // tree is refused before any backfill write touches it. `bin`
        // is checked with no launcher named: backfill only writes
        // through `bin` when the directory itself passed `dir_trust`
        // (a plain owned dir), and a planted `bin/<launcher>` symlink
        // is still refused by the per-launcher gates after backfill.
        // The per-launcher file gate runs AFTER
        // backfill so a healable in-tree symlink launcher
        // (upstream Node shape, installed before materialization
        // existed) is copied plain under the lock and then
        // validated — never spawned as a link.
        //
        // Contended hits (`backfill=false`) skip the heal: a tree
        // whose launchers are still symlinked must surface as
        // Transient here, not Permanent — the lock holder's
        // backfill/rematerialization lands momentarily and the
        // caller retries, instead of parking Config on a healthy
        // but mid-refresh cache. (A no-backfill caller that is
        // NOT contended against a peer — disabled-recovery — always
        // passes `backfill=true` under the lock, so Permanent
        // there stays correct.)
        if let RootTrust::Refused(reason) = self.chain_trust_verdict(rt, arch, libc, None) {
            return Err(InstallError::permanent(reason));
        }
        if !backfill {
            for launcher in rt.launchers {
                if *launcher == "python" || *launcher == "python3" {
                    continue;
                }
                let link = install.join("bin").join(launcher);
                if link.is_symlink() && in_tree_symlink_target(&install, &link).is_some() {
                    return Err(InstallError::transient("runtime launcher awaiting refresh"));
                }
            }
        }
        if backfill {
            let install_c = install.clone();
            let outcome = tokio::task::spawn_blocking(move || backfill_cache(rt, &install_c)).await;
            // A failed backfill must FAIL the cache hit (Permanent),
            // never fall through returning a tree whose pre-upgrade
            // python shims still reach spawn (F1): the caller parks
            // Config instead of executing a downloads-enabled shim.
            match outcome {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    return Err(InstallError::permanent(format!(
                        "runtime cache backfill failed: {e}"
                    )));
                }
                Err(join_err) => {
                    return Err(InstallError::permanent(format!(
                        "runtime cache backfill task failed: {join_err}"
                    )));
                }
            }
        }
        // Per-launcher file gate AFTER backfill: a materialized
        // launcher is validated as a plain file; an unhealable
        // (out-of-tree) symlink still refuses here.
        for launcher in rt.launchers {
            if let RootTrust::Refused(reason) =
                self.chain_trust_verdict(rt, arch, libc, Some(launcher))
            {
                return Err(InstallError::permanent(reason));
            }
        }
        Ok(install)
    }

    /// The shared per-runtime install mutex (created on first use).
    fn install_lock_arc(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
    ) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        let key = format!("{}-{}-{}-{}", rt.id, rt.version, arch, libc);
        let mut map = crate::connect::lock_recover(&self.install_locks);
        map.entry(key)
            .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// Non-blocking install-lock acquisition for the cache-hit fast
    /// path: `Some(guard)` only when no install/swap is in flight.
    fn try_install_guard(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        self.install_lock_arc(rt, arch, libc).try_lock_owned().ok()
    }

    /// True when a `<version>.old-<nonce>` trash sibling exists, i.e.
    /// a swap may be mid-flight (install renamed aside, staging not
    /// yet renamed in). Symlinked entries don't count (never adopted).
    fn trash_sibling_exists(&self, rt: &'static ManagedRuntime, arch: Arch, libc: Libc) -> bool {
        let install = self.install_dir(rt, arch, libc);
        let Some(parent) = install.parent() else {
            return false;
        };
        let stem = install
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let prefix = format!("{stem}.old-");
        std::fs::read_dir(parent)
            .map(|entries| {
                entries.flatten().any(|e| {
                    !e.file_type().is_ok_and(|t| t.is_symlink())
                        && e.file_name()
                            .to_str()
                            .is_some_and(|n| n.starts_with(&prefix))
                })
            })
            .unwrap_or(false)
    }

    /// Swap recovery + staging sweep on the blocking pool. Both walk
    /// and recursively delete trees up to ~1 GiB; running them inline
    /// stalls an async worker for the full deletion. Only ever called
    /// under the per-runtime install lock (see NOTE in
    /// `ensure_runtime_inner` on why pre-lock recovery is unsafe).
    async fn recover_and_sweep_blocking(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
        install: &Path,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let install = install.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || {
            recover_orphaned_swap(&install);
            sweep_staging_orphans_at(&root, rt, arch, libc);
        })
        .await;
    }

    /// Installed check, optionally pinned to one launcher the caller is
    /// about to spawn. The `.ok` marker must carry the catalog digest
    /// for this flavor: legacy `ok`/empty markers and digest mismatches
    /// are NOT installed (no executable is trusted without verification),
    /// so a tampered cache re-downloads instead of executing.
    /// `for_test` overrides apply only when the catalog digest differs,
    /// so test fixtures must write the digest of their fake archive
    /// (see `expected_digest_for`).
    fn is_installed_for(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
        launcher: Option<&str>,
    ) -> bool {
        // No root (host-only service) means nothing can be installed: never
        // resolve relative paths against the process cwd.
        if self.root.is_none() {
            return false;
        }
        let dir = self.install_dir(rt, arch, libc);
        let has_launcher = match launcher {
            Some(cmd) => is_executable_file(&dir.join("bin").join(cmd)),
            None => rt
                .launchers
                .iter()
                .any(|l| is_executable_file(&dir.join("bin").join(l))),
        };
        if !has_launcher {
            return false;
        }
        let marker = dir.join(".ok");
        let Ok(content) = std::fs::read_to_string(&marker) else {
            return false;
        };
        let trimmed = content.trim();
        if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        let expected = self.expected_digest_for(rt, arch, libc);
        match expected {
            Some(exp) => !exp.is_empty() && trimmed.eq_ignore_ascii_case(&exp),
            None => false,
        }
    }

    fn expected_digest_for(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
    ) -> Option<String> {
        #[cfg(test)]
        if let Some(ov) = self.expected_sha256(rt.id) {
            return Some(ov);
        }
        rt.asset(arch, libc).map(|a| a.sha256.to_string())
    }

    /// Acquire the per-runtime install lock, bounded by `ct` when given
    /// (cancellation maps to `Transient`, like every other cancel point
    /// in install). The disabled-recovery path waited unbounded here:
    /// a fired probe/teardown token still queued until the holder's
    /// fetch finished — up to `fetch_timeout` (default 300 s).
    async fn install_guard_ct(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
        ct: &Option<tokio_util::sync::CancellationToken>,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, InstallError> {
        cancel_or(ct, self.install_guard(rt, arch, libc)).await
    }

    /// Per-runtime install lock: distinct runtimes download in parallel,
    /// same-runtime first-connects still collapse to one download.
    async fn install_guard(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        self.install_lock_arc(rt, arch, libc).lock_owned().await
    }

    /// Fetch, verify, extract, and atomically install a managed runtime.
    /// Serialized per runtime: concurrent first-connects for the same
    /// runtime trigger exactly one download; waiters re-check the cache
    /// after acquiring the lock. Distinct runtimes proceed in parallel.
    ///
    /// When `ct` fires, the caller stops waiting immediately (the
    /// in-flight fetch task is dropped; the per-runtime lock is
    /// released) instead of blocking out the whole download timeout.
    /// A cancelled install maps to `Transient` so the supervisor backs
    /// off and retries.
    pub async fn ensure_runtime_scoped_ct(
        &self,
        rt: &'static ManagedRuntime,
        arch: Arch,
        libc: Libc,
        server_id: Option<&str>,
        ct: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<PathBuf, InstallError> {
        let label = format!("{}@{}", rt.id, rt.version);
        match self
            .ensure_runtime_inner(rt, arch, libc, server_id, ct)
            .await
        {
            Ok(p) => Ok(p),
            Err(e) => {
                tracing::warn!(runtime = %label, server_id = ?server_id, detail = %e, "stdio runtime download failed");
                // Awaited: the install has already failed, so the
                // sink's up-to-5 s wait cannot delay a success path —
                // and awaiting keeps the event observable (and the
                // failure-path tests deterministic) instead of racing
                // a spawned task against the caller's return.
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
        ct: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<PathBuf, InstallError> {
        let install = self.install_dir(rt, arch, libc);
        // F1 cache-trust gate on every entry (including cache hits and
        // pre-seeded caches): refuse an untrusted root AND flavor
        // before any tightening. Hardening before the flavor check
        // would silently forgive a pre-seeded group/other-writable
        // flavor dir (binaries could have been planted before
        // startup) — the exact hole the refusal exists to close.
        if let Some(root) = self.root.as_deref() {
            match cache_root_trust(root) {
                RootTrust::Refused(reason) => return Err(InstallError::permanent(reason)),
                RootTrust::Trusted | RootTrust::NotInstalled => {}
            }
            match flavor_trust(root, arch, libc) {
                RootTrust::Refused(reason) => return Err(InstallError::permanent(reason)),
                RootTrust::Trusted | RootTrust::NotInstalled => {}
            }
            harden_runtime_root(root, arch, libc);
        }
        // NOTE: no pre-lock swap recovery here. `recover_orphaned_swap`
        // renames a lone trash sibling back when install is missing;
        // running it before the install lock would let a concurrent
        // caller observe another task's mid-swap window (install
        // renamed aside, staging not yet in) and steal the rollback,
        // parking a good download as Permanent. Recovery runs only
        // under the lock (below) and on the locked cache-hit path.
        //
        // Pre-lock cache hit, made race-free: try to take the install
        // lock without waiting. Held → nothing is installing/swapping,
        // so shim backfill under the lock is safe. Contended with a
        // trash sibling present → a swap is mid-flight; fall through
        // to the locked paths below instead of observing/returning a
        // tree being renamed. Contended without trash → the holder is
        // between phases (fetch/extract on a staged tree); returning
        // the hit without backfill is safe because the installed tree
        // is not being mutated.
        if self.is_installed(rt, arch, libc) {
            if let Some(_guard) = self.try_install_guard(rt, arch, libc) {
                return self.cache_hit(rt, arch, libc, install, true).await;
            }
            if !self.trash_sibling_exists(rt, arch, libc) {
                return self.cache_hit(rt, arch, libc, install, false).await;
            }
        }
        let Some(asset) = rt.asset(arch, libc) else {
            return Err(InstallError::permanent(format!(
                "managed {} {} has no {arch}-{libc} build published",
                rt.id, rt.version
            )));
        };
        if !self.enabled || self.root.is_none() {
            // Downloads disabled: still adopt a crash-stranded swap
            // under the install lock so a good tree is never lost
            // just because fetching is off. The lock wait is CT-bound
            // like the enabled path (a fired probe token must not
            // queue for the holder's whole fetch).
            if self.root.is_some() {
                let _guard = self.install_guard_ct(rt, arch, libc, &ct).await?;
                self.recover_and_sweep_blocking(rt, arch, libc, &install)
                    .await;
                if self.is_installed(rt, arch, libc) {
                    return self.cache_hit(rt, arch, libc, install, true).await;
                }
            }
            return Err(InstallError::permanent(format!(
                "managed {} {} is not cached and downloads are disabled",
                rt.id, rt.version
            )));
        }
        if ct.as_ref().is_some_and(|t| t.is_cancelled()) {
            return Err(install_cancelled());
        }
        let guard = self.install_guard_ct(rt, arch, libc, &ct).await?;
        // Adopt a tree stranded by a crashed earlier swap and sweep
        // staging residue (both up to ~1 GiB trees) on the blocking
        // pool, under this runtime's install lock. Sibling runtimes'
        // staging trees are preserved: the sweep filter is id-scoped.
        self.recover_and_sweep_blocking(rt, arch, libc, &install)
            .await;
        if self.is_installed(rt, arch, libc) {
            return self.cache_hit(rt, arch, libc, install, true).await;
        }
        let label = format!("{}@{}", rt.id, rt.version);
        // Fire the "download started" event WITHOUT awaiting it
        // under the install lock: the sink may wait up to 5 s, and
        // same-runtime waiters queued on this lock do not need a
        // cosmetic event. Spawned so ordering vs. the completion
        // event is best-effort (the sink itself is the only store).
        {
            let sink = self.event_sink.clone();
            let event = fmcp_core::events::NewEvent::lifecycle(
                fmcp_core::events::EventLevel::Info,
                server_id.map(str::to_owned),
                format!("stdio runtime download started: {label}"),
                None,
            );
            tokio::spawn(async move {
                match tokio::time::timeout(Duration::from_secs(5), sink.append(event)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => tracing::warn!(error = %e, "runtime event sink failed"),
                    Err(_) => tracing::warn!("runtime event sink timed out; dropping event"),
                }
            });
        }
        let Some(root) = self.root.clone() else {
            return Err(InstallError::permanent(
                "managed runtime install requires a cache root",
            ));
        };
        let flavor = root.join(format!("{arch}-{libc}"));
        // Create root/flavor already 0700 (subject to umask only
        // narrowing it): on permissive-umask hosts `create_dir_all`
        // would otherwise publish a group-writable root and the F1
        // gate would refuse the cache we just created. Pre-existing
        // loose roots were already refused above and never reach here.
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder.create(&flavor).map_err(|e| {
                InstallError::permanent(format!("create flavor dir {}: {e}", flavor.display()))
            })?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(&flavor).map_err(|e| {
            InstallError::permanent(format!("create flavor dir {}: {e}", flavor.display()))
        })?;
        restrict_dir_0700(&root)
            .map_err(|e| InstallError::permanent(format!("{e} (install setup)")))?;
        restrict_dir_0700(&flavor)
            .map_err(|e| InstallError::permanent(format!("{e} (install setup)")))?;
        // 128-bit random suffix + create_new: a pre-planted symlink or
        // predictable name can never redirect staging writes.
        use rand::RngCore as _;
        let mut staging = PathBuf::new();
        let mut trash_nonce = String::new();
        let mut created = false;
        for _ in 0..8 {
            let mut raw = [0u8; 16];
            rand::rng().fill_bytes(&mut raw);
            let nonce: String = raw.iter().map(|b| format!("{b:02x}")).collect();
            let candidate = flavor.join(format!(".staging-{}-{nonce}", rt.id));
            match std::fs::create_dir(&candidate) {
                Ok(()) => {
                    restrict_dir_0700(&candidate)
                        .map_err(|e| InstallError::permanent(format!("{e} (staging setup)")))?;
                    staging = candidate;
                    trash_nonce = nonce;
                    created = true;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(InstallError::permanent(format!(
                        "create staging dir {}: {e}",
                        candidate.display()
                    )));
                }
            }
        }
        if !created {
            return Err(InstallError::permanent(
                "create staging dir: name collisions exhausted",
            ));
        }
        // F3: bound total in-memory download concurrency across
        // runtimes. The permit is held through fetch AND extraction
        // (already under the per-runtime install lock): extraction
        // materializes the full decompressed stream (~1 GiB cap) on
        // top of the compressed bytes, so releasing at fetch-enable
        // would let N runtimes extract concurrently and OOM the
        // host - the exact failure the semaphore exists to prevent.
        // Cancellation while waiting for a permit maps to Transient
        // like every other cancel point.
        let _permit = with_staging_cleanup(staging.clone(), async {
            cancel_or(&ct, self.fetch_semaphore.clone().acquire_owned())
                .await?
                .map_err(|_| InstallError::permanent("runtime fetch semaphore closed"))
        })
        .await?;
        // The permit stays held through checksum + extraction below;
        // it is dropped when `ensure_runtime_inner` returns.
        let bytes = with_staging_cleanup(staging.clone(), async {
            match cancel_or(
                &ct,
                self.fetcher.fetch(
                    asset.url,
                    asset.hosts,
                    fetch::MAX_ARCHIVE_BYTES,
                    self.fetch_timeout,
                ),
            )
            .await?
            {
                Ok(bytes) => Ok(bytes),
                Err(FetchError::Transient(m)) => Err(InstallError::Transient(m)),
                Err(FetchError::Permanent(m)) => Err(InstallError::permanent(m)),
            }
        })
        .await?;
        let expected = self
            .expected_digest_for(rt, arch, libc)
            .unwrap_or_else(|| asset.sha256.to_string());
        let actual = sha256_hex_of(&bytes);
        // Case-folded comparison: catalog pins are lowercase, but a
        // mixed-case override/pin must not turn a good download into
        // a permanent mismatch.
        if !actual.eq_ignore_ascii_case(&expected) {
            cleanup_staging(staging.clone()).await;
            return Err(InstallError::permanent(format!(
                "checksum mismatch for {} {}: expected {expected}, got {actual}",
                rt.id, rt.version
            )));
        }
        let pending = PendingInstall {
            rt,
            staging: staging.clone(),
            install: install.clone(),
            expected: expected.to_ascii_lowercase(),
            format: asset.format,
            trash_nonce,
            #[cfg(test)]
            fail_post_swap_restrict: false,
            #[cfg(test)]
            plant_before_sweep: None,
            #[cfg(test)]
            plant_after_sweep: None,
        };
        let ct_clone = ct.clone();
        // The semaphore permit and this runtime's install lock move
        // INTO the blocking task: if the caller drops this future
        // (probe timeout, teardown), the guards still live until
        // `finish_install` actually finishes, so the memory bound
        // and same-runtime serialization hold on the drop path too.
        // Both guard types are `Send` (no `.await` is held across
        // them), so moving them into the closure is sound; dropping
        // the outer future detaches the blocking task, it does not
        // cancel it.
        let byte_len = with_staging_cleanup(staging.clone(), async {
            match tokio::task::spawn_blocking(move || {
                let _permit = _permit;
                let _guard = guard;
                finish_install(bytes, pending, ct_clone)
            })
            .await
            {
                Ok(Ok(len)) => Ok(len),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(InstallError::permanent(format!("install task failed: {e}"))),
            }
        })
        .await?;
        // Completion event spawned, not awaited — same discipline as
        // the "started" and "failed" events: the sink may wait up
        // to 5 s and must not add that latency to the resolve once
        // the install itself has already succeeded.
        {
            let sink = self.event_sink.clone();
            let event = fmcp_core::events::NewEvent::lifecycle(
                fmcp_core::events::EventLevel::Info,
                server_id.map(str::to_owned),
                format!("stdio runtime download installed: {label} ({byte_len})"),
                None,
            );
            tokio::spawn(async move {
                match tokio::time::timeout(Duration::from_secs(5), sink.append(event)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => tracing::warn!(error = %e, "runtime event sink failed"),
                    Err(_) => tracing::warn!("runtime event sink timed out; dropping event"),
                }
            });
        }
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

    /// Non-fetching probe against the process `PATH` (or the pinned
    /// override from [`Self::with_path_dirs`]).
    pub fn check_command(&self, command: &str) -> CommandStatus {
        self.check_command_in(command, &self.effective_path_dirs())
    }

    pub fn check_command_in_dirs(&self, command: &str, path_dirs: &[PathBuf]) -> CommandStatus {
        self.check_command_in(command, path_dirs)
    }

    /// Snapshot of the process `PATH` search dirs for callers probing
    /// many records in one request (avoids re-splitting `PATH` per row).
    pub fn host_path_dirs() -> Vec<PathBuf> {
        path_dirs()
    }

    /// Probe against an explicit `PATH` search list (tests avoid mutating
    /// the process environment; production passes [`path_dirs`]).
    fn check_command_in(&self, command: &str, path_dirs: &[PathBuf]) -> CommandStatus {
        // Seam defense: `path_dirs()` already filters empty
        // components, but public seams accept arbitrary lists.
        let filtered_dirs = without_empty_path_components(path_dirs);
        let path_dirs: &[PathBuf] = &filtered_dirs;
        let missing = |detail: String| CommandStatus {
            status: CommandAvailability::Missing,
            detail,
        };

        if command.contains('/') {
            // Status-only detail: never echo an operator path back —
            // the probe is an admin-facing existence oracle and the
            // raw path adds nothing the caller did not already type.
            return if is_executable_file(Path::new(command)) {
                CommandStatus {
                    status: CommandAvailability::Host,
                    detail: "found at the given path".into(),
                }
            } else {
                missing("not found at the given path".into())
            };
        }

        if path_dirs
            .iter()
            .any(|d| is_executable_file(&d.join(command)))
        {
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
        // Same verdict as resolve: digest-verified marker plus an
        // executable launcher, so probe and spawn never disagree.
        // The F1 trust gate runs HERE too: the cache-hit branch is
        // the path that leads to exec, and it must never bless a
        // group/other-writable, symlinked, or foreign-owned chain
        // (root through launcher and `.ok` marker).
        match self.cached_launcher_verdict(rt, command) {
            Some(CacheVerdict::Hit) => {
                return CommandStatus {
                    status: CommandAvailability::Managed,
                    detail: format!("managed {} {} cached and ready", rt.id, rt.version),
                };
            }
            Some(CacheVerdict::Healable) => {
                // Healable in-tree symlink (upstream Node shape on a
                // pre-upgrade cache): resolve falls through to the
                // locked ensure and materializes it on first
                // connect — report the refresh like stale shims
                // below, not an untrusted cache the operator must
                // delete by hand.
                return missing(format!(
                    "`{command}` not on PATH; managed {} {} cache needs a launcher refresh on first connect",
                    rt.id, rt.version
                ));
            }
            Some(CacheVerdict::Refused(_)) => {
                return missing(format!(
                    "`{command}` not on PATH; managed {} {} cache is not trusted (cache root permissions/ownership)",
                    rt.id, rt.version
                ));
            }
            None => {}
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
        // Installed but gated out above on shim currency: the
        // locked ensure backfill refreshes the shims on first
        // connect rather than spawning the stale form.
        if self.is_installed(rt, arch, self.libc) {
            return missing(format!(
                "`{command}` not on PATH; managed {} {} cache needs a shim refresh on first connect",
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
        // F9 defense-in-depth: server ids are server-generated UUIDv4
        // today, but never join an arbitrary string into a path that
        // `create_dir_all` will follow — reject separators/traversal
        // and anything outside a conservative id charset.
        if server_id.is_empty()
            || server_id.len() > 128
            || server_id == "."
            || server_id == ".."
            || !server_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return None;
        }
        let root = self.root.as_ref()?;
        let parent = root.parent()?;
        Some(parent.join("stdio-homes").join(server_id))
    }

    /// Remove the managed per-server stdio home when its server is
    /// removed (M4): the home holds the child's HOME/TMPDIR caches and
    /// credentials, so it must not outlive the record.
    ///
    /// Symlink-refusing, like the runtime cache sweeps: the home must be
    /// a plain directory (not a symlink) before anything inside is
    /// deleted, and descendants that are symlinks are unlinked, never
    /// followed — a planted link can never turn the reclaim into a
    /// delete outside `stdio-homes/`. A missing home is a no-op; any
    /// other failure is logged and left for the next attempt.
    pub fn remove_server_home(&self, server_id: &str) {
        let Some(home) = self.per_server_home(server_id) else {
            return;
        };
        let Ok(md) = std::fs::symlink_metadata(&home) else {
            return;
        };
        if md.file_type().is_symlink() {
            tracing::warn!(
                home = %home.display(),
                "refusing to reclaim symlinked stdio home"
            );
            return;
        }
        if !md.is_dir() {
            return;
        }
        if let Err(e) = remove_home_tree(&home) {
            tracing::warn!(home = %home.display(), error = %e, "stdio home reclaim failed");
        }
    }

    /// Resolve `command` for spawn against the process `PATH`:
    /// operator path → host `PATH` → managed cache → fetch (when enabled).
    pub async fn resolve_command(
        &self,
        command: &str,
    ) -> Result<ResolvedCommand, crate::error::UpstreamError> {
        self.resolve_command_scoped_in(command, &self.effective_path_dirs(), None, None)
            .await
    }

    /// [`resolve_command`](Self::resolve_command) with cancellation
    /// threaded into the managed install: cancelling the connect stops
    /// waiting on the download instead of holding out the full fetch
    /// timeout.
    pub async fn resolve_command_scoped_ct(
        &self,
        command: &str,
        server_id: Option<&str>,
        ct: tokio_util::sync::CancellationToken,
    ) -> Result<ResolvedCommand, crate::error::UpstreamError> {
        self.resolve_command_scoped_in(command, &self.effective_path_dirs(), server_id, Some(ct))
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
        self.resolve_command_scoped_in(command, path_dirs, None, None)
            .await
    }

    pub(crate) async fn resolve_command_scoped_in(
        &self,
        command: &str,
        path_dirs: &[PathBuf],
        server_id: Option<&str>,
        ct: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<ResolvedCommand, crate::error::UpstreamError> {
        use crate::error::UpstreamError;
        let config = |detail: String| UpstreamError::Config(detail);
        // Same empty-component seam defense as the probe.
        let filtered_dirs = without_empty_path_components(path_dirs);
        let path_dirs: &[PathBuf] = &filtered_dirs;

        if command.contains('/') {
            let p = PathBuf::from(command);
            return if is_executable_file(&p) {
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
            .find(|p| is_executable_file(p))
        {
            return Ok(ResolvedCommand::HostPath(hit));
        }

        let Some(rt) = runtime_for_command(command) else {
            return Err(config(format!(
                "command '{command}' not on PATH and not a managed runtime launcher"
            )));
        };

        // Managed cache hit (honored even when fetching is disabled).
        // F1: the trust gate runs on this branch too — it is the
        // exact path that leads to exec, so a group/other-writable,
        // symlinked, or foreign-owned component anywhere in the
        // chain (root through launcher and `.ok` marker) refuses
        // here and parks as Config instead of spawning planted
        // binaries under a trusted root.
        match self.cached_launcher_verdict(rt, command) {
            Some(CacheVerdict::Hit) => {
                let Some(bin_dir) = self.cache_dir(rt) else {
                    return Err(config(format!(
                        "command '{command}' not on PATH; managed {} {} cache is unavailable (no cache root)",
                        rt.id, rt.version
                    )));
                };
                let program = bin_dir.join("bin").join(command);
                return Ok(ResolvedCommand::Managed {
                    program,
                    bin_dir: bin_dir.join("bin"),
                });
            }
            Some(CacheVerdict::Refused(reason)) => {
                return Err(config(format!(
                    "command '{command}' not on PATH; managed {} {} cache refused: {reason}",
                    rt.id, rt.version
                )));
            }
            // A healable in-tree symlink launcher (upstream Node
            // `npm`/`npx`/`corepack` shape) must not park: fall
            // through to the locked ensure below, whose backfill
            // materializes it as a plain copy and re-validates.
            Some(CacheVerdict::Healable) | None => {}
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
        let unavailable = |detail: String| UpstreamError::Unavailable(detail);
        let install = match self
            .ensure_runtime_scoped_ct(rt, arch, self.libc, server_id, ct)
            .await
        {
            Ok(dir) => dir,
            Err(e) if e.is_transient() => {
                return Err(unavailable(format!(
                    "command '{command}' not on PATH; managed {} {} install failed transiently (will retry): {e}",
                    rt.id, rt.version
                )));
            }
            Err(e) => {
                return Err(config(format!(
                    "command '{command}' not on PATH; managed {} {} could not be installed: {e}",
                    rt.id, rt.version
                )));
            }
        };
        let bin_dir = install.join("bin");
        let program = bin_dir.join(command);
        if !is_executable_file(&program) {
            return Err(config(format!(
                "command '{command}' not provided by managed {} {}",
                rt.id, rt.version
            )));
        }
        // F1 defense-in-depth: `ensure` may have returned a
        // contended cache hit that skipped backfill while a peer
        // held the install lock mid-rewrite. Never spawn a stale
        // shim on that path either — Unavailable (retry once the
        // peer's backfill lands) rather than Config, since the
        // refusal is transient contention, not a broken cache.
        // Attempted backfills that fail propagate as Permanent
        // from `cache_hit` and surface as Config above. The gate
        // covers EVERY uv launcher (`uv`/`uvx` included), exactly
        // like the fast-path gate above: a `uvx`-launched tool that
        // shells out to `python3` would hit the stale shim through
        // the managed `bin/` on the child's PATH.
        if rt.id == "uv" && !python_shims_current(&install) {
            return Err(unavailable(format!(
                "command '{command}' not on PATH; managed {} {} python shims are stale and awaiting refresh",
                rt.id, rt.version
            )));
        }
        // Same contention window for symlinked launchers: the
        // locked backfill materializes them, a contended hit
        // skips it. Never spawn through an unhealed symlink — the
        // spawn target must be the plain file the gate validated.
        if program.is_symlink() {
            return Err(unavailable(format!(
                "command '{command}' not on PATH; managed {} {} launcher is awaiting refresh",
                rt.id, rt.version
            )));
        }
        Ok(ResolvedCommand::Managed { program, bin_dir })
    }
}
/// Normalize an extracted runtime tree to the `bin/<launcher>` layout
/// every resolution path requires. Node tarballs already ship `bin/`;
/// uv tarballs ship `uv`/`uvx` at the root; Bun zips ship only `bun`
/// at the root. Move each root launcher into `bin/` when `bin/` lacks
/// it, and synthesize `bunx` (a copy of `bun`) for the Bun zip asset,
/// which contains no `bunx` entry. Idempotent: a Node-shaped tree is
/// left untouched.
///
/// Canonical target of `link` when it is a symlink whose resolved
/// target is a plain regular file inside `install` — the exact
/// shape upstream Node archives ship for `npm`/`npx`/`corepack`.
/// `None` for non-symlinks, dangling links, out-of-tree targets,
/// and non-file targets. Read-only: the resolve fast path uses it
/// to tell a healable upstream symlink (fall through to the locked
/// ensure, which materializes it) from a planted one (park).
fn in_tree_symlink_target(install: &Path, link: &Path) -> Option<PathBuf> {
    let md = std::fs::symlink_metadata(link).ok()?;
    if !md.file_type().is_symlink() {
        return None;
    }
    let raw_target = std::fs::read_link(link).ok()?;
    let joined = if raw_target.is_absolute() {
        raw_target
    } else {
        link.parent()?.join(&raw_target)
    };
    let install_canon = std::fs::canonicalize(install).ok()?;
    let target_canon = std::fs::canonicalize(&joined).ok()?;
    if !target_canon.starts_with(&install_canon) {
        return None;
    }
    let target_md = std::fs::symlink_metadata(&target_canon).ok()?;
    if target_md.file_type().is_symlink() || !target_md.is_file() {
        return None;
    }
    Some(target_canon)
}

/// Sibling temp path with an unpredictable 128-bit nonce suffix.
/// A pid+timestamp name is predictable to a same-uid planter who
/// can write `bin/`: pre-planting the temp as a symlink would make
/// the subsequent `fs::copy`/`fs::write` truncate the link target
/// (ship #6 round 2). Callers write with `create_new` semantics on
/// top of this name, so even a lucky guess collides instead of
/// following the link.
fn nonce_temp_path(dir: &Path, tag: &str) -> PathBuf {
    dir.join(format!(".{tag}.tmp-{}", uuid::Uuid::new_v4().simple()))
}

/// Create-new write of `body` (never follows a planted symlink at
/// the temp path; a name collision errors instead of truncating a
/// foreign target). `mode`, when given, is applied to the OPEN FILE
/// HANDLE (`fchmod`) before the body is written: a path-based
/// `set_permissions` afterwards would follow a link re-planted at
/// that path in the gap between the two calls, which is the whole
/// thing `create_new` exists to prevent.
fn write_create_new_mode(path: &Path, body: &[u8], mode: Option<u32>) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt as _;
        out.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    out.write_all(body)
}

fn write_create_new(path: &Path, body: &[u8]) -> std::io::Result<()> {
    write_create_new_mode(path, body, None)
}

/// Write to `path` via an unpredictable sibling temp + rename:
/// rename replaces a planted symlink itself instead of following
/// it, and the temp name cannot be pre-planted to redirect the
/// write. The rename is atomic, so readers never observe a
/// half-written file.
fn write_via_nonce_temp(
    path: &Path,
    tag: &str,
    write_body: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let dir = path.parent().unwrap_or(path);
    let tmp = nonce_temp_path(dir, tag);
    let cleanup = |e: String| {
        let _ = std::fs::remove_file(&tmp);
        e
    };
    write_body(&tmp).map_err(cleanup)?;
    #[cfg(unix)]
    if let Err(e) = set_exec_0755(&tmp) {
        return Err(cleanup(e));
    }
    std::fs::rename(&tmp, path).map_err(|e| cleanup(format!("install {}: {e}", path.display())))?;
    sync_dir(dir);
    Ok(())
}

/// Materialize a symlinked launcher whose target stays inside the
/// install tree as a plain copy. Upstream Node ships `bin/npm`,
/// `bin/npx`, and `bin/corepack` as symlinks into
/// `lib/node_modules/...`; extraction preserves them, and the trust
/// gate (`file_trust`) refuses every symlinked launcher — so a
/// fresh install worked on first connect (post-ensure path follows
/// links) and bricked forever on the second (cache-hit gate
/// refuses, `.ok` digest still matches so nothing re-downloads).
/// Copying the in-tree target over the link (atomic temp+rename,
/// never following the link to write through it) makes the tree
/// pass its own gate. A link escaping the tree is left untouched:
/// the gate keeps refusing it, which is the correct verdict for a
/// planted link. Returns `Ok(false)` when nothing was done.
fn materialize_in_tree_symlink(install: &Path, link: &Path) -> Result<bool, String> {
    let Some(target_canon) = in_tree_symlink_target(install, link) else {
        return Ok(false);
    };
    let body = std::fs::read(&target_canon)
        .map_err(|e| format!("read {}: {e}", target_canon.display()))?;
    let tag = link
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    write_via_nonce_temp(link, &tag, |tmp| {
        write_create_new(tmp, &body).map_err(|e| format!("write {}: {e}", tmp.display()))
    })?;
    Ok(true)
}

fn normalize_layout(rt: &ManagedRuntime, install: &Path) -> Result<(), String> {
    let bin = install.join("bin");
    for launcher in rt.launchers {
        // python/python3 are synthesized shims, never archive entries.
        if *launcher == "python" || *launcher == "python3" {
            continue;
        }
        let at_bin = bin.join(launcher);
        let at_root = install.join(launcher);
        if at_bin.is_file() || at_bin.exists() {
            // Already in bin (Node-shaped tree): still guarantee the
            // execute bit, since archive modes may have been masked.
            // A failed chmod must surface: swallowing it leaves a
            // 0644 launcher that spawn-fails into an endless
            // Unavailable retry loop instead of a diagnosable park.
            // A symlinked launcher (upstream Node `npm`/`npx`/
            // `corepack`) is materialized in-tree so the trust gate
            // accepts our own install on the next cache hit.
            if at_bin.is_symlink() {
                materialize_in_tree_symlink(install, &at_bin)?;
            }
            #[cfg(unix)]
            if at_bin.is_file() && !at_bin.is_symlink() {
                set_exec_0755(&at_bin)?;
            }
            continue;
        }
        if at_root.is_file() {
            std::fs::create_dir_all(&bin)
                .map_err(|e| format!("create bin dir {}: {e}", bin.display()))?;
            std::fs::rename(&at_root, &at_bin)
                .map_err(|e| format!("move {} into bin: {e}", launcher))?;
            #[cfg(unix)]
            set_exec_0755(&at_bin)?;
        }
    }
    // Bun's zip has no bunx: synthesize it as a copy of bun so
    // `command=bunx` resolves exactly like `command=bun`.
    if rt.id == "bun" {
        synthesize_bunx(install)?;
    }
    Ok(())
}

/// Set mode 0755 on a launcher, propagating failure: a swallowed
/// chmod error leaves a non-executable file that resolve then
/// reports as installed-but-unspawnable (infinite backoff) instead
/// of parking with a diagnosable Permanent install error.
#[cfg(unix)]
fn set_exec_0755(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod 0755 {}: {e}", path.display()))
}

/// fsync every regular file and directory under `dir` (best-effort):
/// a crash after the install rename must not expose torn bytes that
/// the `.ok` marker claims are complete.
fn sync_tree(dir: &Path) {
    fn sync_one(path: &Path) {
        match std::fs::File::open(path) {
            Ok(f) => {
                if let Err(e) = f.sync_all() {
                    tracing::warn!(path = %path.display(), error = %e, "fsync of runtime file failed");
                }
            }
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "open runtime file for fsync failed");
            }
        }
    }
    sync_one(dir);
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                sync_tree(&path);
            } else if path.is_file() {
                sync_one(&path);
            }
        }
    }
}

/// Cache-hit backfill: refresh incomplete layout pieces a
/// pre-upgrade cache is missing — uv python shims and bun's
/// synthesized `bunx` — without a refetch. `Err` is fatal to the
/// cache hit (`cache_hit` propagates): a tree whose backfill
/// failed must never reach spawn (F1).
fn backfill_cache(rt: &ManagedRuntime, install: &Path) -> Result<(), String> {
    // Heal caches installed before in-tree symlink materialization
    // (upstream Node `bin/npm|npx|corepack`): the trust gate would
    // otherwise refuse them forever with no re-download path. Only
    // under the install lock (callers guarantee), so no concurrent
    // swap can race the replace.
    let bin = install.join("bin");
    for launcher in rt.launchers {
        if *launcher == "python" || *launcher == "python3" {
            continue;
        }
        let at_bin = bin.join(launcher);
        if at_bin.is_symlink() {
            materialize_in_tree_symlink(install, &at_bin)?;
        }
    }
    write_python_shims(rt, install)?;
    backfill_bunx(rt, install)
}

/// Synthesize `bin/bunx` (a copy of `bin/bun`) when a pre-upgrade
/// Bun cache lacks it. Mirrors the fresh-install synthesis in
/// `normalize_layout`; no-op for other runtimes, a missing `bun`,
/// or an already-present `bunx`.
fn backfill_bunx(rt: &ManagedRuntime, install: &Path) -> Result<(), String> {
    if rt.id != "bun" {
        return Ok(());
    }
    synthesize_bunx(install)
}

/// Synthesize `<install>/bin/bunx` as a copy of `bin/bun`, shared by
/// the fresh-install (`normalize_layout`) and cache-backfill paths.
/// No-op when `bun` is missing or a *plain file* `bunx` already
/// exists. The copy goes through a sibling temp + rename (mirroring
/// the python shims): `std::fs::copy` follows a symlinked
/// destination, so a planted `bin/bunx` symlink would get its
/// TARGET truncated with the bun binary before any trust gate
/// runs, and a contended reader could observe a half-copied
/// non-executable. Rename replaces the link itself atomically.
fn synthesize_bunx(install: &Path) -> Result<(), String> {
    let bin = install.join("bin");
    let bun_bin = bin.join("bun");
    let bunx = bin.join("bunx");
    if !bun_bin.is_file() {
        return Ok(());
    }
    if let Ok(md) = std::fs::symlink_metadata(&bunx)
        && md.is_file()
        && !md.file_type().is_symlink()
    {
        return Ok(());
    }
    if bunx.is_dir() {
        return Err(format!("bunx path {} is a directory", bunx.display()));
    }
    std::fs::create_dir_all(&bin).map_err(|e| format!("create bin dir {}: {e}", bin.display()))?;
    // Unpredictable temp + create-copy semantics: a pid+timestamp
    // temp could be pre-planted as a symlink, redirecting the copy
    // into the link target (ship #6 round 2). Copy via create_new
    // on the nonce temp; failures fail the install closed.
    write_via_nonce_temp(&bunx, "bunx", |tmp| {
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp)
            .map_err(|e| format!("create {}: {e}", tmp.display()))?;
        let mut src = std::fs::File::open(&bun_bin)
            .map_err(|e| format!("open {}: {e}", bun_bin.display()))?;
        std::io::copy(&mut src, &mut out).map_err(|e| format!("synthesize bunx: {e}"))?;
        Ok(())
    })
}

/// uv ships `uv`/`uvx` but no `python3`/`python` binary. Write the
/// spike-validated shims (spec Q2) next to `uv` so `command=python3`
/// resolves through the managed cache exactly like `uvx` does. No-op
/// for other runtimes, for uv installs without a `uv` binary, and
/// when the shims already exist (cache-hit path: never rewrite, so a
/// read-only pre-seeded cache still resolves). The shim invokes uv
/// via a `$0`-relative path so no operator-controlled path is ever
/// interpolated into shell code (SEC-06).
fn write_python_shims(rt: &ManagedRuntime, install: &Path) -> Result<(), String> {
    if rt.id != "uv" {
        return Ok(());
    }
    let bin = install.join("bin");
    let uv = bin.join("uv");
    if !uv.is_file() {
        return Ok(());
    }
    let shim_current = |p: &Path| std::fs::read_to_string(p).is_ok_and(|c| c == PYTHON_SHIM_BODY);
    if shim_current(&bin.join("python3")) && shim_current(&bin.join("python")) {
        return Ok(());
    }
    std::fs::create_dir_all(&bin).map_err(|e| format!("create bin dir {}: {e}", bin.display()))?;
    for name in ["python3", "python"] {
        let shim = bin.join(name);
        if shim_current(&shim) {
            continue;
        }
        // `UV_PYTHON_DOWNLOADS=never`: the pinned chain ends at the
        // uv binary; letting uv fetch an unpinned CPython at spawn
        // time would silently extend trust to a second, undigested
        // release channel. The shim therefore uses only an already
        // provisioned interpreter (host or pre-seeded uv cache) and
        // fails closed otherwise. `UV_NO_MANAGED_PYTHON` is the
        // belt-and-braces twin for `--managed-python` defaults.
        if shim.is_dir() {
            return Err(format!(
                "python shim path {} is a directory",
                shim.display()
            ));
        }
        // Atomic replace via unpredictable temp + rename, so a
        // concurrent probe (`read_to_string`) or spawn never
        // observes a truncate-torn half-written body (F4), the
        // rename replaces a stale symlink itself instead of
        // following it, and a same-uid planter cannot pre-plant
        // the temp (create_new + 128-bit nonce, ship #6 round 2).
        write_via_nonce_temp(&shim, name, |tmp| {
            write_create_new(tmp, PYTHON_SHIM_BODY.as_bytes())
                .map_err(|e| format!("write {} shim: {e}", shim.display()))
        })?;
    }
    Ok(())
}

/// Exact current python shim body: a cache-hit backfill rewrites only
/// shims whose content differs (pre-upgrade caches still carry the
/// downloads-enabled form and must gain the pinned form).
const PYTHON_SHIM_BODY: &str = "#!/bin/sh\nexec env UV_PYTHON_DOWNLOADS=never UV_NO_MANAGED_PYTHON=1 \"$(dirname \"$0\")/uv\" run --no-project --no-managed-python python3 \"$@\"\n";

/// True when both uv python shims in `install` already carry the
/// current pinned body. The exec path (resolve/probe cache hits)
/// gates on this: a pre-upgrade cache must be refreshed through the
/// locked ensure backfill before any shim reaches spawn — returning
/// Managed for a stale shim would let uv fetch an unpinned CPython.
/// The gate deliberately applies to every uv launcher (`uv`/`uvx`
/// included), not only `python*`: scoping it per-command would let
/// probe and resolve disagree across launchers sharing one cache,
/// and a stale cache parks as a refresh instead of a partial spawn.
fn python_shims_current(install: &Path) -> bool {
    let bin = install.join("bin");
    std::fs::read_to_string(bin.join("python3")).is_ok_and(|c| c == PYTHON_SHIM_BODY)
        && std::fs::read_to_string(bin.join("python")).is_ok_and(|c| c == PYTHON_SHIM_BODY)
}
#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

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
        let svc =
            service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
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
        let svc =
            service_in(dir.path(), false, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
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
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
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
        let svc =
            service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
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
        let svc =
            service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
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
        let svc =
            service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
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
        let svc =
            service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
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
        let svc =
            service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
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
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<(), fmcp_core::error::FmcpError>> + Send + '_>,
        > {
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
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<(), fmcp_core::error::FmcpError>> + Send + '_>,
        > {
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
        let svc =
            service_in(dir.path(), true, Arch::X86_64, Libc::Musl).with_fetcher(fetcher.clone());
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
        let err = finish_install(body, pending, None)
            .expect_err("restrict failure must fail the install");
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
        let err = finish_install(body, pending, None)
            .expect_err("restrict failure must fail the install");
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
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(
            text.contains("managed-node:--version"),
            "npx must find its managed node sibling via PATH: {text} (status {:?})",
            out.status
        );
    }
}
