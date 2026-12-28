//! The managed-runtime install engine: fetch, verify, extract, swap in.
//!
//! One install per runtime at a time (`install_locks`), a staging tree that
//! is cleaned on every error path, and an atomic swap that parks the prior
//! tree in a trash sibling so a failed post-swap restrict can restore it.
//! Cancellation maps to `Transient` at every phase boundary so the supervisor
//! backs off and retries instead of parking a timeout as a config error.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::catalog::{Arch, ArchiveFormat, Libc, ManagedRuntime};
use super::fetch::FetchError;
use super::layout::{
    backfill_cache, in_tree_symlink_target, normalize_layout, python_shims_current, sync_tree,
    write_create_new_mode, write_python_shims,
};
use super::service::is_executable_file;
use super::trust::{
    CacheVerdict, RootTrust, cache_root_trust, flavor_trust, harden_runtime_root,
    install_chain_trust, restrict_dir_0700,
};
use super::{InstallError, RuntimeService};
use crate::connect::runtime::fetch;

fn sha256_hex_of(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// fsync a directory so a rename inside it is durable across power loss.
/// Failures are logged (warn), never propagated: durability is
/// best-effort here, but a silent failure would hide exactly the
/// torn-write case the fsync exists to prevent.
pub(super) fn sync_dir(dir: &Path) {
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
pub(super) fn trash_path_for(install: &Path, nonce: &str) -> PathBuf {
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

#[derive(Clone)]
pub(super) struct PendingInstall {
    pub(super) rt: &'static ManagedRuntime,
    pub(super) staging: PathBuf,
    pub(super) install: PathBuf,
    pub(super) expected: String,
    pub(super) format: ArchiveFormat,
    pub(super) trash_nonce: String,
    /// Test seam: force the post-swap restrict step to fail so the
    /// rollback contract (prior tree restored, error surfaced) is
    /// pinned without a fault-injecting filesystem. Production
    /// construction always leaves this `false`.
    #[cfg(test)]
    pub(super) fail_post_swap_restrict: bool,
    /// Test seam: `(link name, link target)` planted into the staging
    /// tree after extraction and before the pre-swap containment
    /// sweep, standing in for a same-uid planter that wins that
    /// window. Production construction always leaves this `None`.
    #[cfg(test)]
    pub(super) plant_before_sweep: Option<(String, String)>,
    /// Test seam: `(link name, link target)` planted after the staging
    /// sweep and before the rename, standing in for a planter that
    /// wins the sweep→rename window. Pins the post-swap re-verify of
    /// the FINAL artifact. Production construction always `None`.
    #[cfg(test)]
    pub(super) plant_after_sweep: Option<(String, String)>,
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

pub(super) fn finish_install(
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

impl RuntimeService {
    /// Final install path for a runtime flavor:
    /// `<root>/<arch>-<libc>/<id>/<version>`.
    pub fn install_dir(&self, rt: &'static ManagedRuntime, arch: Arch, libc: Libc) -> PathBuf {
        let root = self.root.clone().unwrap_or_default();
        root.join(format!("{arch}-{libc}"))
            .join(rt.id)
            .join(rt.version)
    }

    pub(super) fn is_installed(&self, rt: &'static ManagedRuntime, arch: Arch, libc: Libc) -> bool {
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
    pub(super) fn cached_launcher_verdict(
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
    pub(super) fn install_lock_arc(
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
    pub(super) fn is_installed_for(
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
    pub(super) async fn install_guard(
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

    pub(super) fn cache_dir(&self, rt: &'static ManagedRuntime) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        let arch = self.arch?;

        Some(
            root.join(format!("{arch}-{}", self.libc))
                .join(rt.id)
                .join(rt.version),
        )
    }
}
