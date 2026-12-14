//! Managed-runtime download and archive extraction (Task 3).
//!
//! The download client is deliberately separate from the SEC-01 guarded
//! builder (spec D9): release redirects must be allowed, but only to the
//! catalog entry's host allowlist. SHA-256 verification is the second line.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;

use super::ArchiveFormat;

pub const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_EXTRACTED_BYTES: u64 = 1024 * 1024 * 1024;

/// Injectable download source. Tests serve in-test archives; production
/// uses [`HttpFetcher`]. No test may touch the network.
#[async_trait::async_trait]
pub trait Fetcher: Send + Sync {
    async fn fetch(
        &self,
        url: &str,
        hosts: &[&str],
        max_bytes: u64,
        timeout: Duration,
    ) -> Result<Vec<u8>, String>;
}

/// Production fetcher over a dedicated rustls `reqwest::Client`.
///
/// Redirects follow only to hosts in the per-asset allowlist (plus hosts
/// already visited); a redirect to any other host is refused. `max_bytes`
/// is enforced on both `Content-Length` and the streamed body.
#[derive(Debug, Clone)]
pub struct HttpFetcher {
    client: reqwest::Client,
}

impl Default for HttpFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpFetcher {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("runtime download client");
        Self { client }
    }
}

#[async_trait::async_trait]
impl Fetcher for HttpFetcher {
    async fn fetch(
        &self,
        url: &str,
        hosts: &[&str],
        max_bytes: u64,
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut current = url.to_string();
        for _ in 0..=10 {
            let request = self
                .client
                .get(&current)
                .timeout(timeout)
                .build()
                .map_err(|e| format!("build request for {current}: {e}"))?;
            let resp = tokio::time::timeout_at(deadline, self.client.execute(request))
                .await
                .map_err(|_| format!("download of {url} timed out"))?
                .map_err(|e| format!("download of {url} failed: {e}"))?;
            let status = resp.status();
            if status.is_redirection() {
                let Some(location) = resp.headers().get(reqwest::header::LOCATION) else {
                    return Err(format!("redirect from {current} without Location"));
                };
                let location = location
                    .to_str()
                    .map_err(|_| "redirect Location header is not valid text".to_string())?;
                let next = resolve_redirect(&current, location)?;
                let host = next
                    .host_str()
                    .ok_or_else(|| format!("redirect target {next} has no host"))?
                    .to_string();
                if !hosts.contains(&host.as_str()) {
                    return Err(format!("redirect to unapproved host {host} refused"));
                }
                current = next.to_string();
                continue;
            }
            if !status.is_success() {
                return Err(format!("download of {url} returned HTTP {status}"));
            }
            if let Some(len) = resp.content_length()
                && len > max_bytes
            {
                return Err(format!(
                    "download of {url} is {len} bytes, over the {max_bytes}-byte cap"
                ));
            }
            let mut body: Vec<u8> = Vec::new();
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| format!("download of {url} failed: {e}"))?;
                if (body.len() as u64).saturating_add(chunk.len() as u64) > max_bytes {
                    return Err(format!(
                        "download of {url} exceeded the {max_bytes}-byte cap while streaming"
                    ));
                }
                body.extend_from_slice(&chunk);
            }
            return Ok(body);
        }
        Err(format!("download of {url} exceeded the redirect limit"))
    }
}

fn resolve_redirect(base: &str, location: &str) -> Result<url::Url, String> {
    let base_url = url::Url::parse(base).map_err(|e| format!("invalid URL {base}: {e}"))?;
    base_url
        .join(location)
        .map_err(|e| format!("invalid redirect {location}: {e}"))
}

/// Extract `archive` into `dest`, stripping one leading path component
/// (upstream tarballs nest under e.g. `node-v26.15.0-linux-x64-musl/`).
/// Entries with absolute paths, `..` components, or escaping symlinks are
/// refused before anything is written; total bytes are capped.
pub fn extract_archive(archive: &[u8], format: ArchiveFormat, dest: &Path) -> Result<(), String> {
    match format {
        ArchiveFormat::TarGz => {
            let decoder = flate2::read::GzDecoder::new(archive);
            extract_tar(decoder, dest)
        }
        ArchiveFormat::TarXz => {
            let decoder = xz2::read::XzDecoder::new(archive);
            extract_tar(decoder, dest)
        }
        ArchiveFormat::Zip => extract_zip(archive, dest),
    }
}

fn extract_tar<R: std::io::Read>(mut reader: R, dest: &Path) -> Result<(), String> {
    // Two passes over an in-memory copy: the first validates every entry
    // and the total size without writing, so a malicious entry late in
    // the archive cannot leave earlier files behind; the second unpacks.
    let mut raw = Vec::new();
    reader
        .read_to_end(&mut raw)
        .map_err(|e| format!("read tar archive: {e}"))?;
    validate_tar(&raw)?;
    unpack_tar(&raw, dest)
}

fn validate_tar(raw: &[u8]) -> Result<(), String> {
    let mut archive = tar::Archive::new(raw);
    let mut extracted: u64 = 0;
    for entry in archive
        .entries()
        .map_err(|e| format!("invalid tar archive: {e}"))?
    {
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
                std::fs::create_dir_all(&target)
                    .map_err(|e| format!("create {}: {e}", target.display()))?;
            }
            tar::EntryType::Regular | tar::EntryType::XHeader | tar::EntryType::XGlobalHeader => {
                if entry.header().entry_type() == tar::EntryType::Regular {
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("create {}: {e}", parent.display()))?;
                    }
                    entry
                        .unpack(&target)
                        .map_err(|e| format!("unpack {}: {e}", target.display()))?;
                }
            }
            entry_type @ (tar::EntryType::Symlink | tar::EntryType::Link) => {
                let link_target = entry
                    .header()
                    .link_name()
                    .map_err(|e| format!("invalid tar link target: {e}"))?
                    .map(|p| p.into_owned())
                    .ok_or_else(|| format!("link entry {} has no target", stripped.display()))?;
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("create {}: {e}", parent.display()))?;
                }
                if entry_type == tar::EntryType::Link {
                    let rel = strip_first_component(&link_target).ok_or_else(|| {
                        format!(
                            "refusing hard link {} with foreign target {}",
                            stripped.display(),
                            link_target.display()
                        )
                    })?;
                    std::fs::hard_link(dest.join(rel), &target)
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
    let mut extracted: u64 = 0;
    let mut entries: Vec<(usize, PathBuf, bool)> = Vec::new();
    for i in 0..zip.len() {
        let file = zip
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
        let is_symlink = is_zip_symlink(&file);
        if !file.is_dir() {
            extracted = extracted.saturating_add(file.size());
            if extracted > MAX_EXTRACTED_BYTES {
                return Err(format!(
                    "extracted size exceeds the {MAX_EXTRACTED_BYTES}-byte cap"
                ));
            }
        }
        entries.push((i, stripped, is_symlink));
    }
    for (i, stripped, is_symlink) in entries {
        let mut file = zip
            .by_index(i)
            .map_err(|e| format!("invalid zip entry: {e}"))?;
        let target = dest.join(&stripped);
        if file.is_dir() {
            std::fs::create_dir_all(&target)
                .map_err(|e| format!("create {}: {e}", target.display()))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        if is_symlink {
            let mut link_target = String::new();
            std::io::Read::read_to_string(&mut file, &mut link_target)
                .map_err(|e| format!("read symlink {}: {e}", stripped.display()))?;
            check_link_target(&stripped, Path::new(&link_target))?;
            std::os::unix::fs::symlink(&link_target, &target)
                .map_err(|e| format!("symlink {}: {e}", target.display()))?;
            continue;
        }
        let mut out = std::fs::File::create(&target)
            .map_err(|e| format!("create {}: {e}", target.display()))?;
        std::io::copy(&mut file, &mut out)
            .map_err(|e| format!("write {}: {e}", target.display()))?;
        #[cfg(unix)]
        if let Some(mode) = file.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode));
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::connect::runtime::{CommandAvailability, RuntimeService, catalog};

    /// Fetcher that counts calls and serves one canned body.
    struct CountingFetcher {
        calls: AtomicUsize,
        body: Vec<u8>,
        delay: Duration,
    }

    impl CountingFetcher {
        fn serving(body: Vec<u8>) -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicUsize::new(0),
                body,
                delay: Duration::from_millis(50),
            })
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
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
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            Ok(self.body.clone())
        }
    }

    fn tiny_uv_tar_gz_launcher() -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(2);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, "uv-x/bin/uv", &b"uv"[..])
                .unwrap();
            tar.append_data(&mut header, "uv-x/bin/uvx", &b"uv"[..])
                .unwrap();
            tar.finish().unwrap();
        }
        encoder.finish().unwrap()
    }

    fn tar_gz_with_entries(names: &[&str]) -> Vec<u8> {
        // `tar::Builder` refuses `..`/absolute paths, so build the malicious
        // entries as raw 512-byte header blocks.
        let mut raw_tar: Vec<u8> = Vec::new();
        for name in names {
            let mut header = [0u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[100] = b'0';
            header[108..116].copy_from_slice(b"0000644\0");
            header[124..136].copy_from_slice(b"00000000001\0");
            header[136..148].copy_from_slice(b"00000000000\0");
            header[148..156].copy_from_slice(b"        ");
            header[257..263].copy_from_slice(b"ustar\0");
            let sum: u64 = header.iter().map(|b| *b as u64).sum();
            let cks = format!("{sum:06o}\0 ");
            header[148..156].copy_from_slice(cks.as_bytes());
            raw_tar.extend_from_slice(&header);
            let mut data = [0u8; 512];
            data[0] = b'x';
            raw_tar.extend_from_slice(&data);
        }
        raw_tar.extend_from_slice(&[0u8; 1024]);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        use std::io::Write as _;
        encoder.write_all(&raw_tar).unwrap();
        encoder.finish().unwrap()
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::Digest as _;
        let digest = sha2::Sha256::digest(bytes);
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn fake_service_serving(root: &Path, body: &[u8]) -> (RuntimeService, Arc<CountingFetcher>) {
        let fetcher = CountingFetcher::serving(body.to_vec());
        let svc = RuntimeService::for_test(
            root,
            true,
            crate::connect::runtime::Arch::X86_64,
            crate::connect::runtime::Libc::Musl,
        )
        .with_fetcher(fetcher.clone());
        (svc, fetcher)
    }

    #[tokio::test]
    async fn concurrent_first_connects_download_once() {
        let body = tiny_uv_tar_gz_launcher();
        let fetcher = CountingFetcher::serving(body.clone());
        let dir = tempfile::tempdir().unwrap();
        let svc = RuntimeService::for_test(
            dir.path(),
            true,
            crate::connect::runtime::Arch::X86_64,
            crate::connect::runtime::Libc::Musl,
        )
        .with_fetcher(fetcher.clone());
        svc.set_expected_sha256_for_test(sha256_hex(&body));
        let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
        let (a, b) = tokio::join!(
            svc.ensure_runtime(
                rt,
                crate::connect::runtime::Arch::X86_64,
                crate::connect::runtime::Libc::Musl
            ),
            svc.ensure_runtime(
                rt,
                crate::connect::runtime::Arch::X86_64,
                crate::connect::runtime::Libc::Musl
            ),
        );
        assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
        assert_eq!(fetcher.calls(), 1, "N servers must not mean N downloads");
        assert!(a.unwrap().join(".ok").exists());
    }

    #[derive(Clone, Default)]
    struct RecordingSink {
        events: Arc<std::sync::Mutex<Vec<fmcp_core::events::NewEvent>>>,
    }
    impl fmcp_core::events::EventSink for RecordingSink {
        fn append(
            &self,
            event: fmcp_core::events::NewEvent,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<(), fmcp_core::error::FmcpError>> + Send + '_>,
        > {
            let events = self.events.clone();
            Box::pin(async move {
                events.lock().unwrap().push(event);
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn ensure_runtime_emits_download_events_without_raw_detail() {
        let body = tiny_uv_tar_gz_launcher();
        let dir = tempfile::tempdir().unwrap();
        let sink = RecordingSink::default();
        let fetcher = CountingFetcher::serving(body.clone());
        let svc = RuntimeService::for_test(
            dir.path(),
            true,
            crate::connect::runtime::Arch::X86_64,
            crate::connect::runtime::Libc::Musl,
        )
        .with_fetcher(fetcher)
        .with_event_sink_for_test(Arc::new(sink.clone()));
        svc.set_expected_sha256_for_test(sha256_hex(&body));
        let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
        svc.ensure_runtime_scoped(
            rt,
            crate::connect::runtime::Arch::X86_64,
            crate::connect::runtime::Libc::Musl,
            Some("srv-1"),
        )
        .await
        .unwrap();
        let events = sink.events.lock().unwrap().clone();
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(
            events[0].message,
            "stdio runtime download started: uv@0.13.15"
        );
        assert_eq!(events[0].server_id.as_deref(), Some("srv-1"));
        assert!(
            events[1]
                .message
                .starts_with("stdio runtime download installed: uv@0.13.15"),
            "{events:?}"
        );
        assert!(
            events
                .iter()
                .all(|e| e.detail.as_deref().is_none_or(|d| !d.contains("checksum"))),
            "no raw detail: {events:?}"
        );
    }

    #[tokio::test]
    async fn ensure_runtime_emits_failed_event_on_checksum_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let sink = RecordingSink::default();
        let (svc, _) = fake_service_serving(dir.path(), b"not the pinned archive");
        let svc = svc.with_event_sink_for_test(Arc::new(sink.clone()));
        let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
        assert!(
            svc.ensure_runtime_scoped(
                rt,
                crate::connect::runtime::Arch::X86_64,
                crate::connect::runtime::Libc::Musl,
                None
            )
            .await
            .is_err()
        );
        let events = sink.events.lock().unwrap().clone();
        assert!(
            events.iter().any(|e| e
                .message
                .starts_with("stdio runtime download failed: uv@0.13.15")),
            "{events:?}"
        );
        assert!(
            events.iter().all(|e| e
                .detail
                .as_deref()
                .is_none_or(|d| !d.contains("checksum mismatch") && !d.contains("expected"))),
            "raw detail must stay in tracing only: {events:?}"
        );
    }
    #[tokio::test]
    async fn checksum_mismatch_leaves_nothing_usable() {
        let dir = tempfile::tempdir().unwrap();
        let (svc, _) = fake_service_serving(dir.path(), b"not the pinned archive");
        let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
        assert!(
            svc.ensure_runtime(
                rt,
                crate::connect::runtime::Arch::X86_64,
                crate::connect::runtime::Libc::Musl
            )
            .await
            .is_err()
        );
        let dir = svc.install_dir(
            rt,
            crate::connect::runtime::Arch::X86_64,
            crate::connect::runtime::Libc::Musl,
        );
        assert!(
            !dir.join(".ok").exists(),
            "a failed install must never look installed"
        );
        assert_eq!(
            svc.check_command_in_for_test("uvx"),
            CommandAvailability::Missing
        );
    }

    #[test]
    fn extract_rejects_traversal_and_absolute_entries() {
        for names in [&["../escape"][..], &["/etc/passwd"][..]] {
            let archive = tar_gz_with_entries(names);
            let dir = tempfile::tempdir().unwrap();
            assert!(
                extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).is_err(),
                "{names:?}"
            );
            assert!(
                !dir.path().join("escape").exists(),
                "nothing written before validation"
            );
        }
        // Symlink escaping the install dir is refused too.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o777);
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("../../outside").unwrap();
            header.set_cksum();
            tar.append_data(&mut header, "pkg/bin/evil", &b""[..])
                .unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        assert!(extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).is_err());
        assert!(!dir.path().join("outside").exists());
    }

    #[test]
    fn extract_writes_nothing_when_a_later_entry_is_malicious() {
        // The good entry comes first; validation must still refuse the
        // whole archive before anything lands on disk.
        let archive = tar_gz_with_entries(&["pkg/bin/uv", "../escape"]);
        let dir = tempfile::tempdir().unwrap();
        assert!(extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).is_err());
        assert!(
            !dir.path().join("bin").join("uv").exists(),
            "a bad later entry must not leave earlier files behind"
        );
        assert!(!dir.path().join("escape").exists());
    }

    #[test]
    fn extract_refuses_oversize_archives() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            // Declare one byte over the cap without writing it: validation
            // must rely on the header, not on reading the payload.
            let mut header = tar::Header::new_gnu();
            header.set_size(MAX_EXTRACTED_BYTES + 1);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(
                &mut header,
                "pkg/bin/huge",
                std::io::Cursor::new(Vec::new()),
            )
            .unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).unwrap_err();
        assert!(err.contains("cap"), "{err}");
        assert!(!dir.path().join("bin").join("huge").exists());
    }

    #[test]
    fn extract_zip_refuses_traversal_and_writes_nothing() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("pkg/bin/ok", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"ok").unwrap();
            zip.start_file("pkg/../../escape", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"x").unwrap();
            zip.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(
            extract_archive(buf.get_ref(), ArchiveFormat::Zip, dir.path()).is_err(),
            "zip traversal must be refused"
        );
        assert!(!dir.path().join("bin").join("ok").exists());
    }

    #[test]
    fn extract_zip_strips_one_component_and_writes_files() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("bun-linux-x64-musl/bun", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"bun").unwrap();
            zip.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        extract_archive(buf.get_ref(), ArchiveFormat::Zip, dir.path()).unwrap();
        assert!(dir.path().join("bun").is_file());
    }

    #[test]
    fn extract_strips_one_leading_component() {
        let archive = tar_gz_with_entries(&["uv-x/bin/uv", "uv-x/bin/uvx"]);
        let dir = tempfile::tempdir().unwrap();
        extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).unwrap();
        assert!(dir.path().join("bin").join("uv").exists());
        assert!(dir.path().join("bin").join("uvx").exists());
    }
}
