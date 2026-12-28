//! Managed-runtime catalog, trust gate, install engine and resolution service.
//!
//! The module is split by responsibility, each file owning its tests:
//! [`catalog`] the pinned launcher list and host detection, [`trust`] the F1
//! cache gate, [`layout`] the `bin/<launcher>` normalization and cache
//! backfill, [`install`] the fetch/verify/extract/swap engine, and
//! [`service`] the probe and resolve paths that compose them. The types they
//! all share live here so no submodule owns another's vocabulary.

pub mod archive;
pub mod catalog;
pub mod fetch;
pub mod install;
pub mod layout;
pub mod service;
pub mod trust;

pub use catalog::{
    Arch, ArchiveFormat, Libc, ManagedRuntime, RuntimeAsset, catalog, host_arch, host_libc,
    runtime_for_command,
};
pub use fetch::{DisabledFetcher, FetchError, Fetcher, HttpFetcher, extract_archive};
pub use service::is_executable_file_pub;

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;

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

#[cfg(test)]
mod tests;
