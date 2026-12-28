//! Cache trust: the F1 gate every path runs before trusting cached bytes.
//!
//! `Trusted` only for a non-symlink directory owned by the process euid with
//! no group/other write bits. `Refused` fails closed and carries the curated
//! reason: tightening a loose root would still bless binaries planted before
//! startup, because the `.ok` marker is a public-digest integrity check, not
//! an authenticity check.

use std::path::Path;

use super::catalog::{Arch, Libc, ManagedRuntime};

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
pub(super) enum RootTrust {
    Trusted,
    NotInstalled,
    Refused(String),
}

/// Verdict for one launcher about to be resolved from the managed cache
/// (DR11): one place decides whether the cached tree is a hit, a
/// healable in-tree symlink, or refused, so probe and resolve cannot
/// disagree.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CacheVerdict {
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
pub(super) fn process_euid() -> Option<u32> {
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
pub(super) fn dir_trust(path: &Path, label: &str, euid: Option<u32>) -> RootTrust {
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
pub(super) fn file_trust(path: &Path, label: &str, euid: Option<u32>) -> RootTrust {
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

pub(super) fn cache_root_trust(root: &Path) -> RootTrust {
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
pub(super) fn cache_root_trust_with_euid(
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
pub(super) fn cache_root_trust(_root: &Path) -> RootTrust {
    RootTrust::Trusted
}

#[cfg(not(unix))]
pub(super) fn cache_root_trust_with_euid(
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
pub(super) fn flavor_trust(root: &Path, arch: Arch, libc: Libc) -> RootTrust {
    dir_trust(
        &root.join(format!("{arch}-{libc}")),
        "runtime cache flavor dir",
        process_euid(),
    )
}

#[cfg(not(unix))]
pub(super) fn flavor_trust(_root: &Path, _arch: Arch, _libc: Libc) -> RootTrust {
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
pub(super) fn install_chain_trust(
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
pub(super) fn install_chain_trust(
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
pub(super) fn restrict_dir_0700(dir: &Path) -> Result<(), String> {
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
pub(super) fn normalize_test_root(root: &Path) {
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
pub(super) fn harden_runtime_root(root: &Path, arch: Arch, libc: Libc) {
    restrict_dir_0700_best_effort(root);
    restrict_dir_0700_best_effort(&root.join(format!("{arch}-{libc}")));
}
