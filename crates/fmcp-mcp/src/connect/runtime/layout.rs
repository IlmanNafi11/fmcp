//! Launcher layout inside one installed runtime tree.
//!
//! Upstream archives disagree on shape (Node ships `bin/`, uv ships launchers
//! at the root, the Bun zip ships only `bun`), and a cache written by an older
//! release may be missing a synthesized piece. These helpers normalize a fresh
//! extraction and backfill a pre-upgrade cache without a refetch, never
//! writing through a planted symlink.

use std::path::{Path, PathBuf};

use super::catalog::ManagedRuntime;
use super::install::sync_dir;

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
pub(super) fn in_tree_symlink_target(install: &Path, link: &Path) -> Option<PathBuf> {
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
pub(super) fn nonce_temp_path(dir: &Path, tag: &str) -> PathBuf {
    dir.join(format!(".{tag}.tmp-{}", uuid::Uuid::new_v4().simple()))
}

/// Create-new write of `body` (never follows a planted symlink at
/// the temp path; a name collision errors instead of truncating a
/// foreign target). `mode`, when given, is applied to the OPEN FILE
/// HANDLE (`fchmod`) before the body is written: a path-based
/// `set_permissions` afterwards would follow a link re-planted at
/// that path in the gap between the two calls, which is the whole
/// thing `create_new` exists to prevent.
pub(super) fn write_create_new_mode(
    path: &Path,
    body: &[u8],
    mode: Option<u32>,
) -> std::io::Result<()> {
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

pub(super) fn write_create_new(path: &Path, body: &[u8]) -> std::io::Result<()> {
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

pub(super) fn normalize_layout(rt: &ManagedRuntime, install: &Path) -> Result<(), String> {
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
pub(super) fn sync_tree(dir: &Path) {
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
pub(super) fn backfill_cache(rt: &ManagedRuntime, install: &Path) -> Result<(), String> {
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
pub(super) fn write_python_shims(rt: &ManagedRuntime, install: &Path) -> Result<(), String> {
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
pub(super) const PYTHON_SHIM_BODY: &str = "#!/bin/sh\nexec env UV_PYTHON_DOWNLOADS=never UV_NO_MANAGED_PYTHON=1 \"$(dirname \"$0\")/uv\" run --no-project --no-managed-python python3 \"$@\"\n";

/// True when both uv python shims in `install` already carry the
/// current pinned body. The exec path (resolve/probe cache hits)
/// gates on this: a pre-upgrade cache must be refreshed through the
/// locked ensure backfill before any shim reaches spawn — returning
/// Managed for a stale shim would let uv fetch an unpinned CPython.
/// The gate deliberately applies to every uv launcher (`uv`/`uvx`
/// included), not only `python*`: scoping it per-command would let
/// probe and resolve disagree across launchers sharing one cache,
/// and a stale cache parks as a refresh instead of a partial spawn.
pub(super) fn python_shims_current(install: &Path) -> bool {
    let bin = install.join("bin");
    std::fs::read_to_string(bin.join("python3")).is_ok_and(|c| c == PYTHON_SHIM_BODY)
        && std::fs::read_to_string(bin.join("python")).is_ok_and(|c| c == PYTHON_SHIM_BODY)
}
