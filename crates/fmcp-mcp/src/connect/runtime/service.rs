//! The resolution service: probe a command, resolve it for spawn.
//!
//! `RuntimeService` owns the cache root, the fetch policy and the per-runtime
//! install locks; this file holds its constructors, the probe
//! (`check_command*`), and the resolve path (`resolve_command*`) that walks
//! operator path -> host `PATH` -> managed cache -> install.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::catalog::{host_arch, host_libc, runtime_for_command};
use super::fetch::{DisabledFetcher, Fetcher, HttpFetcher};
use super::layout::python_shims_current;
use super::trust::{CacheVerdict, normalize_test_root};
use super::{CommandAvailability, CommandStatus, ResolvedCommand, RuntimeConfig, RuntimeService};

/// Split a PATH value, dropping empty components. An empty component
/// (`::`, trailing `:`) means "current directory" to execvp; joining
/// it would resolve a bare command against the server cwd and let a
/// cwd-planted binary win ahead of the verified managed cache.
pub(super) fn split_path_dirs(p: &std::ffi::OsStr) -> Vec<PathBuf> {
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

/// True when `path` is a regular file the process could exec: on unix
/// an execute bit must be set, so a `0644` file probing as `Host`/
/// `Managed` cannot later fail spawn and park. Non-unix falls back to
/// regular-file existence (no mode bits to consult).
/// Public(crate) spelling for `stdio::resolve_host_only`, which used
/// to construct a throwaway host-only service per call just to
/// borrow this predicate.
pub fn is_executable_file_pub(path: &Path) -> bool {
    is_executable_file(path)
}

pub(super) fn is_executable_file(path: &Path) -> bool {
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
pub(super) fn fetcher_or_disabled(
    result: Result<HttpFetcher, String>,
) -> std::sync::Arc<dyn Fetcher> {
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

pub(super) fn new_fetch_semaphore(permits: usize) -> std::sync::Arc<tokio::sync::Semaphore> {
    std::sync::Arc::new(tokio::sync::Semaphore::new(permits.max(1)))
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
    pub fn for_test(
        root: &Path,
        enabled: bool,
        arch: super::catalog::Arch,
        libc: super::catalog::Libc,
    ) -> Self {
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

    pub(super) async fn emit_runtime_event(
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
    pub(super) fn expected_sha256(&self, runtime_id: &str) -> Option<String> {
        let map = self.expected_sha256_override.lock().unwrap();
        map.get(runtime_id)
            .cloned()
            .or_else(|| map.get("*").cloned())
    }

    #[cfg(test)]
    pub(crate) fn check_command_in_for_test(&self, command: &str) -> CommandAvailability {
        self.check_command_in(command, &[]).status
    }

    pub fn fetch_timeout(&self) -> Duration {
        self.fetch_timeout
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
    pub(super) fn check_command_in(&self, command: &str, path_dirs: &[PathBuf]) -> CommandStatus {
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
