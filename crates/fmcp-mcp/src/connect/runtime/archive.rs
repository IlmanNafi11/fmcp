//! Archive extraction for managed runtimes.
//!
//! Every entry is validated before it is written: absolute paths, `..`
//! components and escaping symlinks are refused, per-entry writes are
//! re-checked against the canonical destination (an earlier entry in the same
//! archive can plant a symlink that redirects a later write), and the finished
//! tree is swept once more so a link whose intermediate was planted later is
//! still caught.

use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use super::ArchiveFormat;

// Extraction counters (per test thread, so parallel tests never see each
// other's counts): realpath walks, and zip symlink-body reads.
#[cfg(test)]
thread_local! {
    pub(crate) static CANONICALIZE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static ZIP_SYMLINK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub const MAX_EXTRACTED_BYTES: u64 = 1024 * 1024 * 1024;

/// Raw (decompressed) tar bytes are capped at the extracted cap plus
/// slack for per-entry headers/padding, so a decompression bomb cannot
/// expand unboundedly in memory before header validation runs.
pub(crate) const MAX_RAW_TAR_BYTES: u64 = MAX_EXTRACTED_BYTES + 64 * 1024 * 1024;

/// Symlink targets are short paths; bound the body read so a crafted
/// zip (post-checksum this needs a compromised pinned asset) cannot
/// force a large allocation before any size accounting runs (F4).
const MAX_SYMLINK_BODY_BYTES: u64 = 4096;

/// Entry-count cap: byte caps alone leave millions of ~0-byte entries
/// possible (inode exhaustion in staging from a compromised pinned
/// asset). Real runtime archives ship thousands of files; 100k is
/// far above any catalog asset and far below inode-exhaustion scale.
pub const MAX_ARCHIVE_ENTRIES: u64 = 100_000;

/// Read a zip symlink body with a hard byte cap: at most
/// `MAX_SYMLINK_BODY_BYTES` are read; anything longer (or non-UTF-8)
/// is refused instead of allocating the full entry.
fn read_zip_symlink_body(
    file: &mut (impl std::io::Read + ?Sized),
    entry: &Path,
) -> Result<String, String> {
    #[cfg(test)]
    ZIP_SYMLINK_READS.with(|n| n.set(n.get() + 1));
    let mut limited = std::io::Read::take(file, MAX_SYMLINK_BODY_BYTES + 1);
    let mut body = Vec::new();
    limited
        .read_to_end(&mut body)
        .map_err(|e| format!("read symlink {}: {e}", entry.display()))?;
    if body.len() as u64 > MAX_SYMLINK_BODY_BYTES {
        return Err(format!(
            "symlink {} exceeds the {MAX_SYMLINK_BODY_BYTES}-byte target cap",
            entry.display()
        ));
    }
    String::from_utf8(body).map_err(|_| format!("symlink {} is not valid UTF-8", entry.display()))
}

/// Extract `archive` into `dest`, stripping one leading path component
/// (upstream tarballs nest under e.g. `node-v26.15.0-linux-x64-musl/`).
/// Entries with absolute paths, `..` components, or escaping symlinks are
/// refused before anything is written; total bytes are capped. During
/// the write pass every entry's parent is re-checked against the
/// canonical dest, because a symlink created earlier in the same
/// archive can redirect later writes outside `dest` (chain escape)
/// even when each link target passes the lexical depth check.
pub fn extract_archive(archive: &[u8], format: ArchiveFormat, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    // Canonicalized once per archive: every per-entry write check
    // resolves paths against this one root, so a Node archive's
    // thousands of entries cost one realpath walk each instead of a
    // dozen.
    let canon_dest = canonicalize(dest)?;
    let result = match format {
        ArchiveFormat::TarGz => {
            let decoder = flate2::read::GzDecoder::new(archive);
            extract_tar(decoder, &canon_dest)
        }
        ArchiveFormat::TarXz => {
            let decoder = xz2::read::XzDecoder::new(archive);
            extract_tar(decoder, &canon_dest)
        }
        ArchiveFormat::Zip => extract_zip(archive, &canon_dest),
    };
    result?;
    // Final tree, final verdict (ship #6 round 2): creation-time
    // checks cannot see an intermediate symlink planted later in
    // the archive. The sweep re-validates every planted link
    // against the finished tree before the swap trusts it.
    sweep_symlink_containment(dest)
}

fn extract_tar<R: std::io::Read>(reader: R, dest: &Path) -> Result<(), String> {
    // Two passes over an in-memory copy: the first validates every entry
    // and the total size without writing, so a malicious entry late in
    // the archive cannot leave earlier files behind; the second unpacks.
    // The decoder is capped so a decompression bomb cannot expand
    // unboundedly before header validation runs (SEC-01).
    let mut limited = reader.take(MAX_RAW_TAR_BYTES + 1);
    let mut raw = Vec::new();
    limited
        .read_to_end(&mut raw)
        .map_err(|e| format!("read tar archive: {e}"))?;
    if raw.len() as u64 > MAX_RAW_TAR_BYTES {
        return Err(format!(
            "decompressed tar size exceeds the {MAX_RAW_TAR_BYTES}-byte cap"
        ));
    }
    validate_tar(&raw)?;
    unpack_tar(&raw, dest)
}

fn validate_tar(raw: &[u8]) -> Result<(), String> {
    let mut archive = tar::Archive::new(raw);
    let mut extracted: u64 = 0;
    let mut count: u64 = 0;
    for entry in archive
        .entries()
        .map_err(|e| format!("invalid tar archive: {e}"))?
    {
        count += 1;
        if count > MAX_ARCHIVE_ENTRIES {
            return Err(format!(
                "archive entries exceed the {MAX_ARCHIVE_ENTRIES}-entry cap"
            ));
        }
        let entry = entry.map_err(|e| format!("invalid tar entry: {e}"))?;
        match entry.header().entry_type() {
            tar::EntryType::Directory | tar::EntryType::XGlobalHeader => {}
            tar::EntryType::Regular => {
                extracted = extracted.saturating_add(entry.header().size().unwrap_or(0));
                if extracted > MAX_EXTRACTED_BYTES {
                    return Err(format!(
                        "extracted size exceeds the {MAX_EXTRACTED_BYTES}-byte cap"
                    ));
                }
            }
            tar::EntryType::Symlink | tar::EntryType::Link | tar::EntryType::XHeader => {}
            other => {
                return Err(format!("refusing unsupported tar entry type {other:?}"));
            }
        }
        let path = entry
            .path()
            .map_err(|e| format!("invalid tar entry path: {e}"))?
            .into_owned();
        if let Some(stripped) = strip_first_component(&path) {
            check_entry_path(&stripped)?;
            if matches!(
                entry.header().entry_type(),
                tar::EntryType::Symlink | tar::EntryType::Link
            ) {
                let link_target = entry
                    .header()
                    .link_name()
                    .map_err(|e| format!("invalid tar link target: {e}"))?
                    .map(|p| p.into_owned())
                    .ok_or_else(|| format!("link entry {} has no target", stripped.display()))?;
                check_link_target(&stripped, &link_target)?;
                if entry.header().entry_type() == tar::EntryType::Link {
                    let Some(rel) = strip_first_component(&link_target) else {
                        return Err(format!(
                            "refusing hard link {} with foreign target {}",
                            stripped.display(),
                            link_target.display()
                        ));
                    };
                    check_entry_path(&rel)?;
                }
            }
        }
    }
    Ok(())
}

fn unpack_tar(raw: &[u8], dest: &Path) -> Result<(), String> {
    let mut archive = tar::Archive::new(raw);
    for entry in archive
        .entries()
        .map_err(|e| format!("invalid tar archive: {e}"))?
    {
        let mut entry = entry.map_err(|e| format!("invalid tar entry: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("invalid tar entry path: {e}"))?
            .into_owned();
        let Some(stripped) = strip_first_component(&path) else {
            continue;
        };
        let target = dest.join(&stripped);
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                check_write_target_resolved(dest, dest, &target)?;
                std::fs::create_dir_all(&target)
                    .map_err(|e| format!("create {}: {e}", target.display()))?;
                // Re-check after creation (uniform discipline with the
                // Regular branch): `create_dir_all` on a path whose
                // ancestor was just materialized must land inside dest.
                check_write_target_resolved(dest, dest, &target)?;
            }
            tar::EntryType::Regular | tar::EntryType::XHeader | tar::EntryType::XGlobalHeader => {
                if entry.header().entry_type() == tar::EntryType::Regular {
                    check_write_target_resolved(dest, dest, &target)?;
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("create {}: {e}", parent.display()))?;
                    }
                    // Re-check after parent creation, mirroring the
                    // zip pass: a pre-existing symlinked parent is
                    // now materialized, so the final-component and
                    // canonical-parent checks must run against the
                    // path `unpack` will actually touch.
                    check_write_target_resolved(dest, dest, &target)?;
                    // Capture header mode before unpack consumes the
                    // entry, then mask setuid/setgid/sticky bits (SEC-05):
                    // archive metadata must never grant privilege.
                    let mode = entry.header().mode().unwrap_or(0o644) & 0o755;
                    // Write via create_new + masked mode at creation
                    // (zip-pass parity): never `entry.unpack`, which
                    // applies the raw header mode first — a crash
                    // between unpack and the masking chmod would
                    // leave setuid bits in staging — and never an
                    // open that follows a symlink raced in after the
                    // checks above.
                    let declared = entry.header().size().unwrap_or(0);
                    {
                        let mut out = std::fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&target)
                            .map_err(|e| format!("create {}: {e}", target.display()))?;
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt as _;
                            out.set_permissions(std::fs::Permissions::from_mode(mode))
                                .map_err(|e| {
                                    format!("mask mode {mode:o} on {}: {e}", target.display())
                                })?;
                        }
                        let mut limited = std::io::Read::take(&mut entry, declared + 1);
                        let written = match std::io::copy(&mut limited, &mut out) {
                            Ok(n) => n,
                            Err(e) => {
                                drop(out);
                                let _ = std::fs::remove_file(&target);
                                return Err(format!("unpack {}: {e}", target.display()));
                            }
                        };
                        drop(out);
                        if written > declared {
                            let _ = std::fs::remove_file(&target);
                            return Err(format!(
                                "extracted entry {} exceeds its declared size",
                                target.display()
                            ));
                        }
                    }
                    // Mode masking is load-bearing (setuid bits must
                    // never survive): a failed chmod fails the install
                    // instead of leaving privilege bits in the tree.
                    // Re-assert after the copy so the final mode is
                    // the masked header mode even where the creation
                    // chmod was a no-op (non-unix).
                    mask_mode(&target, mode)?;
                }
            }
            entry_type @ (tar::EntryType::Symlink | tar::EntryType::Link) => {
                let link_target = entry
                    .header()
                    .link_name()
                    .map_err(|e| format!("invalid tar link target: {e}"))?
                    .map(|p| p.into_owned())
                    .ok_or_else(|| format!("link entry {} has no target", stripped.display()))?;
                check_link_target(&stripped, &link_target)?;
                check_write_target_resolved(dest, dest, &target)?;
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("create {}: {e}", parent.display()))?;
                }
                // Re-check after parent creation, mirroring Regular:
                // the link itself must never be planted through a
                // symlinked parent materialized by `create_dir_all`.
                check_write_target_resolved(dest, dest, &target)?;
                if entry_type == tar::EntryType::Symlink {
                    // Canonical target containment (ship #5): the
                    // lexical depth check misses chain escapes whose
                    // parent traverses an earlier in-dest symlink, so
                    // the resolved target itself must stay in dest —
                    // otherwise the escaping link survives the swap.
                    check_link_target_resolved(dest, &stripped, &link_target)?;
                }
                if entry_type == tar::EntryType::Link {
                    let rel = strip_first_component(&link_target).ok_or_else(|| {
                        format!(
                            "refusing hard link {} with foreign target {}",
                            stripped.display(),
                            link_target.display()
                        )
                    })?;
                    // Canonical source containment: a lexically
                    // pristine source can still resolve outside dest
                    // through a symlinked directory component planted
                    // by an earlier entry (`bin -> ..`, source
                    // `bin/tool` outside). Refuse unless the fully
                    // resolved source stays inside dest.
                    check_write_target_resolved(dest, dest, &target)?;
                    let source = dest.join(&rel);
                    let canon_source = canonicalize(&source).map_err(|e| {
                        format!(
                            "hard link {} source {}: {e}",
                            stripped.display(),
                            source.display()
                        )
                    })?;
                    if !canon_source.starts_with(dest) {
                        return Err(format!(
                            "refusing hard link {} escaping the install dir",
                            stripped.display()
                        ));
                    }
                    std::fs::hard_link(&source, &target)
                        .map_err(|e| format!("hard link {}: {e}", target.display()))?;
                } else {
                    std::os::unix::fs::symlink(&link_target, &target)
                        .map_err(|e| format!("symlink {}: {e}", target.display()))?;
                }
            }
            other => {
                return Err(format!(
                    "refusing unsupported tar entry type {other:?} for {}",
                    stripped.display()
                ));
            }
        }
    }
    Ok(())
}

fn extract_zip(archive: &[u8], dest: &Path) -> Result<(), String> {
    // Same two-pass discipline as tar: validate, then write.
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive))
        .map_err(|e| format!("invalid zip archive: {e}"))?;
    if zip.len() as u64 > MAX_ARCHIVE_ENTRIES {
        return Err(format!(
            "archive entries exceed the {MAX_ARCHIVE_ENTRIES}-entry cap"
        ));
    }
    let mut extracted: u64 = 0;
    let mut entries: Vec<ZipEntry> = Vec::new();
    for i in 0..zip.len() {
        let mut file = zip
            .by_index(i)
            .map_err(|e| format!("invalid zip entry: {e}"))?;
        let name = file
            .name()
            .map_err(|e| format!("invalid zip entry name: {e}"))?
            .into_owned();
        let path = Path::new(&name);
        let Some(stripped) = strip_first_component(path) else {
            continue;
        };
        check_entry_path(&stripped)?;
        let is_dir = file.is_dir();
        let is_symlink = !is_dir && is_zip_symlink(&file);
        let mut body = None;
        if is_symlink {
            // Read and validate the link body once, here: a late
            // escaping link refuses the whole archive before anything
            // is written, and the write pass reuses this body instead
            // of reopening the entry to validate it a second time.
            let read = read_zip_symlink_body(&mut file, &stripped)?;
            check_link_target(&stripped, Path::new(&read))?;
            body = Some(read);
        }
        let size = file.size();
        if !is_dir {
            extracted = extracted.saturating_add(size);
            if extracted > MAX_EXTRACTED_BYTES {
                return Err(format!(
                    "extracted size exceeds the {MAX_EXTRACTED_BYTES}-byte cap"
                ));
            }
        }
        #[cfg(unix)]
        let mode = file.unix_mode().map(|m| m & 0o755);
        #[cfg(not(unix))]
        let mode = None;
        entries.push(ZipEntry {
            index: i,
            name: stripped,
            is_dir,
            is_symlink,
            body,
            size,
            mode,
        });
    }
    for entry in entries {
        let ZipEntry {
            index,
            name: stripped,
            is_dir,
            is_symlink,
            body,
            size: declared,
            mode,
        } = entry;
        let mut file = zip
            .by_index(index)
            .map_err(|e| format!("invalid zip entry: {e}"))?;
        let target = dest.join(&stripped);
        if is_dir {
            check_write_target_resolved(dest, dest, &target)?;
            std::fs::create_dir_all(&target)
                .map_err(|e| format!("create {}: {e}", target.display()))?;
            check_write_target_resolved(dest, dest, &target)?;
            continue;
        }
        check_write_target_resolved(dest, dest, &target)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        // Re-check after parent creation: parents just created cannot
        // be symlinks, but a pre-existing symlinked parent resolved
        // above is now materialized — the final-component check must
        // run against the path writes will actually touch.
        check_write_target_resolved(dest, dest, &target)?;
        if is_symlink {
            let link_target = body.expect("pass 1 read every symlink body");
            // Canonical target containment (ship #5, zip twin of the
            // tar check): refuse chain escapes that the lexical
            // depth check passes but canonical resolution escapes.
            check_link_target_resolved(dest, &stripped, Path::new(&link_target))?;
            std::os::unix::fs::symlink(&link_target, &target)
                .map_err(|e| format!("symlink {}: {e}", target.display()))?;
            continue;
        }
        // Never `File::create` (follows symlinks): remove a
        // pre-existing regular file first, then create_new so a
        // symlink raced in between the check and the open can never
        // redirect the write outside dest.
        if target.exists() && !target.is_dir() {
            std::fs::remove_file(&target)
                .map_err(|e| format!("remove {}: {e}", target.display()))?;
        }
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| format!("create {}: {e}", target.display()))?;
        // Running cap: declared sizes were summed in pass 1, but the
        // stream itself must not exceed them (SEC-01 zip twin).
        let mut limited = std::io::Read::take(&mut file, declared + 1);
        // Any copy failure (CRC mismatch from a lying header, I/O
        // error mid-stream) must remove the partial file too — a
        // half-written entry left behind reads as a complete one
        // to later layout checks.
        let written = match std::io::copy(&mut limited, &mut out) {
            Ok(n) => n,
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(&target);
                return Err(format!("write {}: {e}", target.display()));
            }
        };
        drop(out);
        if written > declared {
            let _ = std::fs::remove_file(&target);
            return Err(format!(
                "extracted entry {} exceeds its declared size",
                stripped.display()
            ));
        }
        if let Some(mode) = mode {
            mask_mode(&target, mode)?;
        }
    }
    Ok(())
}

/// `std::fs::canonicalize` with a test-visible call count: extraction
/// canonicalizes the dest once per archive and each entry's existing
/// parents once, so the counter is the proof that the realpath walks
/// did not grow back (N8).
pub fn canonicalize(path: &Path) -> Result<PathBuf, String> {
    #[cfg(test)]
    CANONICALIZE_CALLS.with(|n| n.set(n.get() + 1));
    std::fs::canonicalize(path).map_err(|e| format!("canonicalize {}: {e}", path.display()))
}

/// One zip entry, validated in pass 1 and written in pass 2. The body,
/// size and mode travel with it so the write pass never reopens an
/// entry to re-validate what pass 1 already checked (N9).
struct ZipEntry {
    index: usize,
    name: PathBuf,
    is_dir: bool,
    is_symlink: bool,
    body: Option<String>,
    size: u64,
    mode: Option<u32>,
}

/// Apply an already-masked mode to `path` (unix only; no-op elsewhere).
/// Callers mask to `0o755` so setuid/setgid/sticky bits never survive.
/// A failed chmod FAILS the extraction: warn-only masking could leave
/// setuid bits in the installed tree if the FS ignored the chmod, and
/// the archive was checksum-pinned — a chmod failure is an anomaly
/// the install must not paper over.
pub(crate) fn mask_mode(path: &Path, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| format!("mask mode {mode:o} on {}: {e}", path.display()))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

/// Full write-target gate for one archive entry: the parent-chain
/// check ([`check_write_parent_resolved`]) PLUS the final component
/// itself.
///
/// Two escape shapes the parent-only check cannot see:
/// 1. The final component already exists as a symlink (planted by an
///    earlier entry, or pre-existing in a non-empty dest) — writing
///    through it truncates its target, which may live outside dest.
/// 2. The parent path contains a symlinked DIRECTORY component whose
///    canonical resolution re-roots the entry (e.g. `a -> .`, then
///    `a/l -> ../evil`): lexical depth checks pass, but the resolved
///    link target escapes. Resolving the parent directory (not just
///    checking each component in isolation) catches this.
///
/// Regular files are then written with `create_new` semantics by
/// callers (unlink-then-create is NOT used: removing a symlink and
/// recreating the name is atomic enough under the install lock and
/// can never follow the link).
/// The write gate, for a caller that already holds the canonical dest:
/// one realpath walk over the entry's existing parents, none for the
/// root. Extraction canonicalizes the dest once per archive and passes
/// it in, so an entry costs a single walk instead of a dozen.
fn check_write_target_resolved(
    canon_dest: &Path,
    dest: &Path,
    target: &Path,
) -> Result<(), String> {
    check_write_parent_resolved(canon_dest, dest, target)?;
    // Final component must not be an existing symlink.
    if let Ok(md) = std::fs::symlink_metadata(target)
        && md.file_type().is_symlink()
    {
        return Err(format!(
            "refusing to write through symlink {}",
            target.display()
        ));
    }
    Ok(())
}

/// Canonical containment check for a write target about to be created:
/// refuse when any existing ancestor of `target` below `dest` (or
/// `dest` itself) is a symlink escaping `dest`, or when the canonical
/// parent is outside the canonical dest. Defeats symlink-chain escapes
/// where lexical depth checks pass but canonical resolution escapes:
/// parent components that do not exist yet are created by callers only
/// after this check, and creation goes through `create_dir_all` on the
/// checked parent, never through a symlinked component below dest.
fn check_write_parent_resolved(
    canon_dest: &Path,
    dest: &Path,
    target: &Path,
) -> Result<(), String> {
    // Walk existing ancestors of target from dest downward; a symlink
    // component whose canonical resolution leaves dest refuses the write.
    let mut cur = dest.to_path_buf();
    let rel_owned = target
        .parent()
        .and_then(|p| p.strip_prefix(dest).ok())
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let rel = rel_owned.as_path();
    for comp in rel.components() {
        let std::path::Component::Normal(name) = comp else {
            continue;
        };
        cur.push(name);
        if let Ok(md) = std::fs::symlink_metadata(&cur)
            && md.file_type().is_symlink()
        {
            let canon = canonicalize(&cur)
                .map_err(|e| format!("refusing write through symlink {}: {e}", cur.display()))?;
            if !canon.starts_with(canon_dest) {
                return Err(format!(
                    "refusing write through symlink {} escaping the install dir",
                    cur.display()
                ));
            }
        }
    }
    // One resolved-parent verdict per entry: a symlinked parent
    // component must still resolve inside dest after FULL resolution,
    // which is what the per-component walk above cannot conclude alone
    // (it only sees components that already exist). This single walk
    // replaces the duplicate canonicalize the old pair of checks made.
    if let Some(parent) = target.parent()
        && parent.exists()
    {
        let canon_parent = canonicalize(parent)?;
        if !canon_parent.starts_with(canon_dest) {
            return Err(format!(
                "refusing write to {} escaping the install dir",
                target.display()
            ));
        }
    }
    Ok(())
}

fn is_zip_symlink<R: std::io::Read>(file: &zip::read::ZipFile<'_, R>) -> bool {
    #[cfg(unix)]
    {
        file.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        false
    }
}

fn strip_first_component(path: &Path) -> Option<std::path::PathBuf> {
    let mut components = path.components();
    match components.next()? {
        Component::Normal(_) => {}
        Component::CurDir => {}
        _ => return Some(path.to_path_buf()),
    }
    let rest: std::path::PathBuf = components.collect();
    if rest.as_os_str().is_empty() {
        None
    } else {
        Some(rest)
    }
}

fn check_entry_path(path: &Path) -> Result<(), String> {
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!(
                    "refusing archive entry with '..' component: {}",
                    path.display()
                ));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "refusing absolute archive entry: {}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

/// Canonical containment for an about-to-be-created symlink at
/// `dest/link_rel` pointing at `target`: resolve the link's parent
/// (which may itself traverse symlinks planted by earlier entries)
/// and resolve the target kernel-faithfully against that canonical
/// parent, refusing when the resolution leaves canonical `dest`.
/// The lexical depth check alone misses chain escapes:
/// `x/y/linkdir -> ..` stays inside dest, then
/// `x/y/linkdir/bin/esc -> ../../../outside` passes lexically but
/// resolves one level above dest from its canonical parent
/// `x/bin`. Ship #6 round 2: folding the target lexically against
/// the canonical parent STILL misses escapes whose intermediate
/// components traverse a planted symlink (`bin/linkdir -> ../sub`,
/// then `bin/esc -> linkdir/../../outside` folds to
/// `dest/outside` lexically but the kernel expands `linkdir`
/// first, landing one level above dest). The target is therefore
/// resolved the way the kernel resolves it (see
/// [`resolve_link_target`]); dangling tail components fold
/// lexically only after the longest existing prefix resolves.
/// [`check_link_target_resolved`] is the same gate for a caller that
/// already holds the canonical dest: extraction resolves the root once
/// per archive and the post-extraction sweep once per tree, so each
/// link costs only its own parent resolve.
fn check_link_target_resolved(
    canon_dest: &Path,
    link_rel: &Path,
    target: &Path,
) -> Result<(), String> {
    let parent = canon_dest.join(link_rel.parent().unwrap_or(Path::new("")));
    let canon_parent =
        canonicalize(&parent).map_err(|e| format!("link parent {}: {e}", parent.display()))?;
    if target.is_absolute() {
        return Err(format!(
            "refusing absolute symlink target {} for {}",
            target.display(),
            link_rel.display()
        ));
    }
    let joined = resolve_link_target(&canon_parent, target)
        .map_err(|e| format!("refusing symlink {}: {e}", link_rel.display()))?;
    if joined != *canon_dest && !joined.starts_with(canon_dest) {
        return Err(format!(
            "refusing symlink {} escaping the install dir (canonical target outside dest)",
            link_rel.display()
        ));
    }
    Ok(())
}

/// Kernel-faithful resolution of `canon_parent.join(target)`: every
/// existing prefix component that is a symlink is expanded (its
/// body spliced ahead of the remaining tail, exactly like kernel
/// namei, so a following `..` lands on the EXPANDED location),
/// restarts are bounded (kernel MAXSYMLINKS = 40; a loop refuses),
/// and the nonexistent tail folds lexically — no expansion is
/// possible below a path that does not exist. An absolute symlink
/// body restarts from the filesystem root; the containment verdict
/// stays with the caller.
pub(crate) fn resolve_link_target(canon_parent: &Path, target: &Path) -> Result<PathBuf, String> {
    const MAX_EXPANSIONS: usize = 40;
    fn body_queue(body: &Path) -> std::collections::VecDeque<std::ffi::OsString> {
        body.components()
            .filter_map(|c| match c {
                Component::Normal(name) => Some(name.to_os_string()),
                Component::ParentDir => Some(std::ffi::OsString::from("..")),
                Component::CurDir | Component::RootDir | Component::Prefix(_) => None,
            })
            .collect()
    }
    let mut resolved: PathBuf = canon_parent.to_path_buf();
    let mut queue = body_queue(target);
    let mut expansions = 0usize;
    while let Some(comp) = queue.pop_front() {
        if comp == ".." {
            resolved.pop();
            continue;
        }
        let candidate = resolved.join(&comp);
        let Ok(md) = std::fs::symlink_metadata(&candidate) else {
            resolved.push(comp);
            for rest in queue {
                if rest == ".." {
                    resolved.pop();
                } else {
                    resolved.push(rest);
                }
            }
            break;
        };
        if md.file_type().is_symlink() {
            expansions += 1;
            if expansions > MAX_EXPANSIONS {
                return Err(format!(
                    "escaping the install dir (link loop in target resolution at {})",
                    candidate.display()
                ));
            }
            // A read failure is an I/O problem, never a loop: reporting
            // it as one would send operators chasing a cycle that does
            // not exist.
            let body = std::fs::read_link(&candidate)
                .map_err(|e| format!("read link {}: {e}", candidate.display()))?;
            if body.is_absolute() {
                resolved = PathBuf::from(std::ffi::OsStr::new("/"));
            }
            let mut spliced = body_queue(&body);
            spliced.append(&mut queue);
            queue = spliced;
        } else {
            resolved.push(comp);
        }
    }
    Ok(resolved)
}

/// Post-extraction sweep (ship #6 round 2): re-validate every
/// symlink in the extracted tree with kernel-faithful resolution.
/// A creation-time check cannot catch an escaping link whose
/// intermediate symlink was planted LATER in the archive (the
/// check ran before the intermediate existed). The sweep sees the
/// final tree; directory symlinks are recorded, never descended.
pub fn sweep_symlink_containment(dest: &Path) -> Result<(), String> {
    fn walk(dir: &Path, canon_dest: &Path) -> Result<(), String> {
        let read = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
        for entry in read {
            let entry = entry.map_err(|e| format!("read entry in {}: {e}", dir.display()))?;
            let path = entry.path();
            let md = std::fs::symlink_metadata(&path)
                .map_err(|e| format!("stat {}: {e}", path.display()))?;
            if md.file_type().is_symlink() {
                let body = std::fs::read_link(&path)
                    .map_err(|e| format!("read link {}: {e}", path.display()))?;
                let rel = path.strip_prefix(canon_dest).unwrap_or(&path);
                check_link_target_resolved(canon_dest, rel, &body)
                    .map_err(|e| format!("post-extraction sweep: {e}"))?;
            } else if md.is_dir() {
                walk(&path, canon_dest)?;
            }
        }
        Ok(())
    }
    let canon_dest = canonicalize(dest)?;
    walk(&canon_dest, &canon_dest)
}

fn check_link_target(link_path: &Path, target: &Path) -> Result<(), String> {
    if target.is_absolute() {
        return Err(format!(
            "refusing absolute symlink target {} for {}",
            target.display(),
            link_path.display()
        ));
    }
    let mut depth: i64 = link_path
        .parent()
        .map(|p| p.components().count() as i64)
        .unwrap_or(0);
    for component in target.components() {
        match component {
            Component::Normal(_) | Component::CurDir => depth += 1,
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!(
                        "refusing symlink {} escaping the install dir",
                        link_path.display()
                    ));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "refusing absolute symlink target for {}",
                    link_path.display()
                ));
            }
        }
    }
    Ok(())
}
