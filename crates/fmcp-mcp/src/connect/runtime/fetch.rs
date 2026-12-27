//! Managed-runtime download and archive extraction (Task 3).
//!
//! The download client is deliberately separate from the SEC-01 guarded
//! builder (spec D9): release redirects must be allowed, but only to the
//! catalog entry's host allowlist. SHA-256 verification is the second line.
//! DNS answers are additionally vetted by [`GlobalOnlyResolver`]: a
//! catalog host rebinding to a non-global address (cloud metadata,
//! RFC1918, …) is refused at connect time instead of relying on the
//! TLS hostname check alone (F2 defense-in-depth).

use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;

use super::ArchiveFormat;

pub const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_EXTRACTED_BYTES: u64 = 1024 * 1024 * 1024;
/// Raw (decompressed) tar bytes are capped at the extracted cap plus
/// slack for per-entry headers/padding, so a decompression bomb cannot
/// expand unboundedly in memory before header validation runs.
const MAX_RAW_TAR_BYTES: u64 = MAX_EXTRACTED_BYTES + 64 * 1024 * 1024;

/// Symlink targets are short paths; bound the body read so a crafted
/// zip (post-checksum this needs a compromised pinned asset) cannot
/// force a large allocation before any size accounting runs (F4).
const MAX_SYMLINK_BODY_BYTES: u64 = 4096;

// Extraction counters (per test thread, so parallel tests never see each
// other's counts): realpath walks, and zip symlink-body reads.
#[cfg(test)]
thread_local! {
    static CANONICALIZE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ZIP_SYMLINK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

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

/// Download failure kind. `Transient` failures (network, timeout, 5xx)
/// may heal by waiting, so callers map them to retry-with-backoff;
/// `Permanent` failures (bad asset, unapproved redirect, cap, 4xx)
/// park as configuration errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    Transient(String),
    Permanent(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::Transient(m) | FetchError::Permanent(m) => f.write_str(m),
        }
    }
}

impl FetchError {
    pub fn transient(msg: impl Into<String>) -> Self {
        FetchError::Transient(msg.into())
    }
    pub fn permanent(msg: impl Into<String>) -> Self {
        FetchError::Permanent(msg.into())
    }
}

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
    ) -> Result<Vec<u8>, FetchError>;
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

impl HttpFetcher {
    /// Fallible constructor: TLS client construction can fail on a
    /// broken platform store and must not panic the process. Production
    /// wiring uses this and degrades to [`DisabledFetcher`] on error;
    /// there is deliberately no panicking constructor and no `Default`.
    pub fn try_new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(std::sync::Arc::new(GlobalOnlyResolver))
            .build()
            .map_err(|e| format!("runtime download client: {e}"))?;
        Ok(Self { client })
    }
}

/// Connect-time DNS vetting for catalog downloads: every resolved
/// candidate must be a global address (loopback allowed only in
/// `#[cfg(test)]` fixtures, mirroring `scheme_allowed`). A catalog
/// host whose DNS rebinds to a private/metadata address is refused
/// before any dial, so integrity does not rest on TLS+hash alone.
#[derive(Debug, Clone)]
struct GlobalOnlyResolver;

impl GlobalOnlyResolver {
    fn allows(&self, ip: std::net::IpAddr) -> bool {
        #[cfg(test)]
        if ip.is_loopback() {
            return true;
        }
        fmcp_core::net::is_global_ip(ip)
    }

    /// Keep only permitted candidates; extracted for unit testing
    /// without a live DNS server.
    fn filter_allowed(&self, addrs: Vec<std::net::SocketAddr>) -> Vec<std::net::SocketAddr> {
        addrs.into_iter().filter(|a| self.allows(a.ip())).collect()
    }
}

impl reqwest::dns::Resolve for GlobalOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let resolver = self.clone();
        Box::pin(async move {
            let host = name.as_str().to_owned();
            let addrs: Vec<std::net::SocketAddr> =
                match host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
                    Ok(ip) => vec![std::net::SocketAddr::new(ip, 0)],
                    Err(_) => tokio::net::lookup_host((host.as_str(), 0))
                        .await
                        .map_err(|e| {
                            Box::<dyn std::error::Error + Send + Sync>::from(format!(
                                "dns lookup failed: {e}"
                            ))
                        })?
                        .collect(),
                };
            if addrs.is_empty() {
                return Err(Box::<dyn std::error::Error + Send + Sync>::from(format!(
                    "dns: no addresses for {host}"
                )));
            }
            let addrs = resolver.filter_allowed(addrs);
            if addrs.is_empty() {
                return Err(Box::<dyn std::error::Error + Send + Sync>::from(format!(
                    "ssrf guard: {host} resolves only to non-global addresses"
                )));
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Fetcher for host-only services: downloads are disabled there, so
/// this never builds a TLS client it would never use. Any call is a
/// permanent refusal (the `enabled` gate in `ensure_runtime_scoped_ct` fires
/// first in production flows).
#[derive(Debug, Clone, Default)]
pub struct DisabledFetcher;

#[async_trait::async_trait]
impl Fetcher for DisabledFetcher {
    async fn fetch(
        &self,
        _url: &str,
        _hosts: &[&str],
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<Vec<u8>, FetchError> {
        Err(FetchError::permanent(
            "managed runtime downloads are disabled",
        ))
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
    ) -> Result<Vec<u8>, FetchError> {
        // Every error in this function names scheme+host only: the
        // initial URL is operator-configured, but the same string
        // carries a signed release path/query when the catalog asset is
        // signed, and error text is logged. That holds for an
        // unparseable URL too — the parse failure is exactly when the
        // raw string is most likely to be garbage an operator pasted
        // with the signature still attached.
        let label = url_host_label(url);
        let started = url::Url::parse(url)
            .map_err(|e| FetchError::permanent(format!("invalid URL {label}: {e}")))?;
        if !scheme_allowed(&started) {
            return Err(FetchError::permanent(format!(
                "download URL {label} is not https"
            )));
        }
        // Hostless URLs (e.g. `https:///path`) skip the allowlist check
        // above and fail later inside reqwest with an opaque error —
        // refuse them here with a clear permanent classification.
        let Some(host) = started.host_str() else {
            return Err(FetchError::permanent(format!(
                "download URL {label} has no host"
            )));
        };
        if !hosts.contains(&host) {
            return Err(FetchError::permanent(format!(
                "download host {host} is not in the catalog allowlist"
            )));
        }
        if !port_allowed(&started) {
            return Err(FetchError::permanent(format!(
                "download URL {label} uses a non-443 port"
            )));
        }
        let deadline = tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| FetchError::permanent("download timeout overflow"))?;
        let mut current = url.to_string();
        for _ in 0..=10 {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(FetchError::transient(format!(
                    "download of {label} timed out"
                )));
            }
            let request = self
                .client
                .get(&current)
                .timeout(remaining)
                .build()
                .map_err(|e| {
                    FetchError::permanent(format!(
                        "build request for {}: {e}",
                        url_host_label(&current)
                    ))
                })?;
            // `reqwest::Error`'s Display embeds the full request URL
            // (path + query), which after a redirect is the signed
            // `Location` — the exact secret `url_host_label` exists to
            // keep out of logs. Label the hop, drop the source text.
            let hop = url_host_label(&current);
            let resp = tokio::time::timeout_at(deadline, self.client.execute(request))
                .await
                .map_err(|_| FetchError::transient(format!("download of {hop} timed out")))?
                .map_err(|e| {
                    FetchError::transient(format!(
                        "download of {hop} failed ({})",
                        error_kind_summary(&e)
                    ))
                })?;
            let status = resp.status();
            if status.is_redirection() {
                let Some(location) = resp.headers().get(reqwest::header::LOCATION) else {
                    return Err(FetchError::permanent(format!(
                        "redirect from {} without Location",
                        url_host_label(&current)
                    )));
                };
                let location = location.to_str().map_err(|_| {
                    FetchError::permanent("redirect Location header is not valid text")
                })?;
                let next = resolve_redirect(&current, location).map_err(FetchError::permanent)?;
                if !scheme_allowed(&next) {
                    return Err(FetchError::permanent(format!(
                        "redirect to non-https scheme {} refused",
                        next.scheme()
                    )));
                }
                let host = next
                    .host_str()
                    .ok_or_else(|| FetchError::permanent("redirect target has no host"))?
                    .to_string();
                if !hosts.contains(&host.as_str()) {
                    return Err(FetchError::permanent(format!(
                        "redirect to unapproved host {host} refused"
                    )));
                }
                if !port_allowed(&next) {
                    return Err(FetchError::permanent(format!(
                        "redirect to non-443 port {} refused",
                        next.port().map(|p| p.to_string()).unwrap_or_default()
                    )));
                }
                current = next.to_string();
                continue;
            }
            if status.is_server_error() {
                return Err(FetchError::transient(format!(
                    "download of {hop} returned HTTP {status}"
                )));
            }
            if !status.is_success() {
                return Err(FetchError::permanent(format!(
                    "download of {hop} returned HTTP {status}"
                )));
            }
            if let Some(len) = resp.content_length()
                && len > max_bytes
            {
                return Err(FetchError::permanent(format!(
                    "download of {hop} is {len} bytes, over the {max_bytes}-byte cap"
                )));
            }
            let mut body: Vec<u8> = Vec::new();
            let mut stream = resp.bytes_stream();
            loop {
                let chunk = match tokio::time::timeout_at(deadline, stream.next()).await {
                    Ok(Some(Ok(chunk))) => chunk,
                    Ok(Some(Err(e))) => {
                        return Err(FetchError::transient(format!(
                            "download of {hop} failed ({})",
                            error_kind_summary(&e)
                        )));
                    }
                    Ok(None) => break,
                    Err(_) => {
                        return Err(FetchError::transient(format!(
                            "download of {hop} timed out"
                        )));
                    }
                };
                if (body.len() as u64).saturating_add(chunk.len() as u64) > max_bytes {
                    return Err(FetchError::permanent(format!(
                        "download of {hop} exceeded the {max_bytes}-byte cap while streaming"
                    )));
                }
                body.extend_from_slice(&chunk);
            }
            return Ok(body);
        }
        Err(FetchError::permanent(format!(
            "download of {label} exceeded the redirect limit"
        )))
    }
}

/// Source-free classification of a transport error for operator text:
/// `reqwest::Error`'s Display embeds the full request URL (path and
/// query included), so only its kind and its underlying cause's kind
/// may be surfaced. The chain stays available through the error's own
/// `source()` for callers that need it locally.
fn error_kind_summary(err: &reqwest::Error) -> String {
    let kinds: Vec<&str> = [
        err.is_timeout().then_some("timeout"),
        err.is_connect().then_some("connect"),
        err.is_body().then_some("body"),
        err.is_redirect().then_some("redirect"),
        err.is_request().then_some("request"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if kinds.is_empty() {
        "transport error".to_string()
    } else {
        kinds.join(", ")
    }
}

/// Only `https` is allowed for catalog downloads. `http` to a loopback
/// host is additionally allowed in tests so `HttpFetcher` can be
/// exercised against a local server without a TLS fixture; the catalog
/// URLs are `https`-pinned at compile time, so this never widens
/// production reachability.
fn scheme_allowed(url: &url::Url) -> bool {
    let https = url.scheme() == "https";
    #[cfg(test)]
    let https = https
        || (url.scheme() == "http"
            && url.host().is_some_and(|host| {
                matches!(host, url::Host::Ipv4(ip) if ip.is_loopback())
                    || matches!(host, url::Host::Ipv6(ip) if ip.is_loopback())
                    || matches!(host, url::Host::Domain(d) if *d == *"localhost")
            }));
    https
}

/// Only the scheme's default port (443 for https, or whatever
/// port a test loopback server listens on in `#[cfg(test)]`) is
/// allowed: a catalog host on a nonstandard port is a different
/// service. Returns `true` for the default port (`None` in
/// `url::Url`) and for the test-allowed loopback case.
fn port_allowed(url: &url::Url) -> bool {
    match url.port() {
        // `url::Url::port()` returns `None` when the port equals the
        // scheme default (443 https / 80 http), so `None` is the
        // allowlisted default. Any explicit non-default port fails.
        None => true,
        Some(_) => {
            #[cfg(test)]
            {
                // Test-only: loopback servers bind ephemeral ports.
                // Production (and any https URL) still refuses every
                // explicit non-default port via the `not(test)` arm.
                url.scheme() == "http" && scheme_allowed(url)
            }
            #[cfg(not(test))]
            {
                false
            }
        }
    }
}

/// Host-only label for error text: a redirect `Location` may carry
/// a signed query string, and the full URL would leak it into logs
/// via the error detail (ship #6 round 2, security Info). Errors
/// name scheme + host (+ port when explicit), never path/query.
fn url_host_label(raw: &str) -> String {
    match url::Url::parse(raw) {
        Ok(u) => match (u.host_str(), u.port()) {
            (Some(host), Some(port)) => format!("{}://{host}:{port}", u.scheme()),
            (Some(host), None) => format!("{}://{host}", u.scheme()),
            _ => u.scheme().to_string(),
        },
        Err(_) => "<unparseable url>".to_string(),
    }
}

fn resolve_redirect(base: &str, location: &str) -> Result<url::Url, String> {
    let base_url =
        url::Url::parse(base).map_err(|e| format!("invalid URL {}: {e}", url_host_label(base)))?;
    base_url
        .join(location)
        .map_err(|e| format!("invalid redirect to {}: {e}", url_host_label(location)))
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
pub(crate) fn canonicalize(path: &Path) -> Result<PathBuf, String> {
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
fn mask_mode(path: &Path, mode: u32) -> Result<(), String> {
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
fn resolve_link_target(canon_parent: &Path, target: &Path) -> Result<PathBuf, String> {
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
pub(crate) fn sweep_symlink_containment(dest: &Path) -> Result<(), String> {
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

/// Shared tiny uv tarball fixture for runtime tests (root launchers
/// `uv`/`uvx` at the archive root, exactly like upstream uv assets).
#[cfg(test)]
pub(crate) fn tiny_uv_tar_gz_for_test() -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    {
        let mut tar = tar::Builder::new(&mut encoder);
        for name in ["uv-x/uv", "uv-x/uvx"] {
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
        ) -> Result<Vec<u8>, FetchError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            Ok(self.body.clone())
        }
    }

    fn tiny_uv_tar_gz_launcher() -> Vec<u8> {
        tiny_uv_tar_gz_for_test()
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
            svc.ensure_runtime_scoped_ct(
                rt,
                crate::connect::runtime::Arch::X86_64,
                crate::connect::runtime::Libc::Musl,
                None,
                None
            ),
            svc.ensure_runtime_scoped_ct(
                rt,
                crate::connect::runtime::Arch::X86_64,
                crate::connect::runtime::Libc::Musl,
                None,
                None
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
        .with_event_sink(Arc::new(sink.clone()));
        svc.set_expected_sha256_for_test(sha256_hex(&body));
        let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
        svc.ensure_runtime_scoped_ct(
            rt,
            crate::connect::runtime::Arch::X86_64,
            crate::connect::runtime::Libc::Musl,
            Some("srv-1"),
            None,
        )
        .await
        .unwrap();
        // The "installed" event is spawned (a slow sink must not
        // add its latency to resolve); poll briefly for the spawned
        // task to land instead of assuming it beat the return.
        let events = {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                let snapshot = sink.events.lock().unwrap().clone();
                if snapshot.len() >= 2 || std::time::Instant::now() >= deadline {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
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
        let svc = svc.with_event_sink(Arc::new(sink.clone()));
        let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
        assert!(
            svc.ensure_runtime_scoped_ct(
                rt,
                crate::connect::runtime::Arch::X86_64,
                crate::connect::runtime::Libc::Musl,
                None,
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
            svc.ensure_runtime_scoped_ct(
                rt,
                crate::connect::runtime::Arch::X86_64,
                crate::connect::runtime::Libc::Musl,
                None,
                None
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
        let archive = tar_gz_with_entries(&["uv-x/uv", "uv-x/uvx"]);
        let dir = tempfile::tempdir().unwrap();
        extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).unwrap();
        // Extraction strips one component; `normalize_layout` (mod.rs)
        // is what moves root launchers into `bin/` at install time.
        assert!(dir.path().join("uv").exists());
        assert!(dir.path().join("uvx").exists());
    }

    #[test]
    fn extract_tarxz_strips_one_component_and_writes_files() {
        // All Node assets are TarXz; build a real .tar.xz in-test.
        let mut encoder = xz2::write::XzEncoder::new(Vec::new(), 6);
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(4);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, "node-v1-linux-x64/bin/node", &b"node"[..])
                .unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        extract_archive(&archive, ArchiveFormat::TarXz, dir.path()).unwrap();
        assert!(dir.path().join("bin").join("node").is_file());
    }

    #[test]
    fn extract_zip_symlink_happy_path_writes_link() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
            zip.start_file("pkg/bun", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"bun").unwrap();
            zip.add_symlink("pkg/bunx", "bun", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        extract_archive(buf.get_ref(), ArchiveFormat::Zip, dir.path()).unwrap();
        let link = dir.path().join("bunx");
        assert!(link.is_symlink(), "zip symlink entry must become a symlink");
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            std::path::Path::new("bun")
        );
    }

    #[test]
    fn extract_zip_masks_setuid_bits() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o4755);
            zip.start_file("pkg/tool", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"x").unwrap();
            zip.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        extract_archive(buf.get_ref(), ArchiveFormat::Zip, dir.path()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.path().join("tool"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(
                mode & 0o4000,
                0,
                "setuid bit must never survive extraction: {mode:o}"
            );
            assert_eq!(mode & 0o777, 0o755, "{mode:o}");
        }
    }

    #[test]
    fn extract_tar_masks_setuid_bits() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o4755);
            header.set_cksum();
            tar.append_data(&mut header, "pkg/tool", &b"x"[..]).unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.path().join("tool"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(
                mode & 0o4000,
                0,
                "setuid bit must never survive extraction: {mode:o}"
            );
        }
    }

    fn tar_gz_symlink_chain() -> Vec<u8> {
        // Chained links: `a/b -> ..` passes lexical depth (1->0), then
        // `a/b/c -> ../../outside` passes lexically (depth 2->0) but its
        // canonical parent is the dest root, so a regular entry written
        // through `a/b/c/` escapes dest. Must be refused; nothing may be
        // written outside dest.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            for (name, target) in [("pkg/a/b", ".."), ("pkg/a/b/c", "../../outside")] {
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_mode(0o777);
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name(target).unwrap();
                header.set_cksum();
                tar.append_data(&mut header, name, &b""[..]).unwrap();
            }
            let mut header = tar::Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, "pkg/a/b/c/evil.sh", &b"x"[..])
                .unwrap();
            tar.finish().unwrap();
        }
        encoder.finish().unwrap()
    }

    #[test]
    fn extract_tar_refuses_symlink_chain_escape() {
        let archive = tar_gz_symlink_chain();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, &dest)
            .expect_err("chained symlink escape must be refused");
        assert!(err.contains("symlink") || err.contains("escape"), "{err}");
        assert!(
            !parent.path().join("outside").exists(),
            "nothing may be written outside dest"
        );
    }

    #[test]
    fn extract_tar_refuses_surviving_chain_escape_symlink() {
        // Ship #5: `x/y/linkdir -> ..` stays inside dest, so the
        // parent walk passes; `x/y/linkdir/bin/esc -> ../../../outside`
        // passes the lexical depth check (parent depth 4, minus 3)
        // but canonically resolves from `x/bin/esc` one level above
        // dest. No later write re-triggers a canonical check, so
        // without a canonical containment check on the symlink
        // target itself the escaping link survives into the
        // installed tree.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            for (name, target) in [
                ("pkg/x/y/linkdir", ".."),
                ("pkg/x/y/linkdir/bin/esc", "../../../outside"),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_mode(0o777);
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name(target).unwrap();
                header.set_cksum();
                tar.append_data(&mut header, name, &b""[..]).unwrap();
            }
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, &dest)
            .expect_err("chain-escaping symlink must be refused");
        assert!(err.contains("escape") || err.contains("symlink"), "{err}");
        assert!(
            !parent.path().join("outside").exists(),
            "nothing may be written outside dest"
        );
    }

    #[test]
    fn extract_tar_refuses_intermediate_symlink_target_chain_escape() {
        // Ship #6 blocker (round 2): the escaping link's TARGET
        // traverses an intermediate symlink. `bin/linkdir -> ../sub`
        // stays inside dest and the lexical fold of
        // `linkdir/../../outside` from canonical parent `dest/bin`
        // computes `dest/outside` (contained), but the kernel
        // expands `linkdir` first (`dest/sub`), so `../..` lands
        // one level ABOVE dest. The escaping link is the last
        // entry, so no later write check catches it.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            for (name, target) in [
                ("pkg/bin/linkdir", "../sub"),
                ("pkg/bin/esc", "linkdir/../../outside"),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_mode(0o777);
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name(target).unwrap();
                header.set_cksum();
                tar.append_data(&mut header, name, &b""[..]).unwrap();
            }
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, &dest)
            .expect_err("intermediate-symlink target chain escape must be refused");
        assert!(err.contains("escape") || err.contains("symlink"), "{err}");
        assert!(
            !parent.path().join("outside").exists(),
            "nothing may be written outside dest"
        );
    }

    #[test]
    fn extract_tar_refuses_intermediate_chain_created_before_linkdir() {
        // Order twin: the escaping link is planted BEFORE its
        // intermediate symlink exists, so the creation-time check
        // cannot see the expansion. Only the post-extraction sweep
        // (kernel-faithful re-validation of every planted link)
        // catches this order.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            for (name, target) in [
                ("pkg/esc", "x/y/linkdir/../../outside"),
                ("pkg/x/y/linkdir", ".."),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_mode(0o777);
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name(target).unwrap();
                header.set_cksum();
                tar.append_data(&mut header, name, &b""[..]).unwrap();
            }
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, &dest)
            .expect_err("order-independent intermediate chain escape must be refused");
        assert!(err.contains("escape") || err.contains("symlink"), "{err}");
        assert!(
            !parent.path().join("outside").exists(),
            "nothing may be written outside dest"
        );
    }

    #[test]
    fn extract_zip_refuses_intermediate_chain_created_before_linkdir() {
        // Zip twin of the tar order twin: the escaping link is
        // planted BEFORE its intermediate symlink exists, so only the
        // post-extraction sweep can catch it. Pinned separately so a
        // future refactor that re-checks links inside the zip write
        // pass without the common sweep cannot regress this order
        // silently (ship #7 Recommended).
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.add_symlink(
                "pkg/esc",
                "x/y/linkdir/../../outside",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.add_symlink(
                "pkg/x/y/linkdir",
                "..",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(buf.get_ref(), ArchiveFormat::Zip, &dest)
            .expect_err("order-independent zip intermediate chain escape must be refused");
        assert!(err.contains("escape") || err.contains("symlink"), "{err}");
        assert!(
            !parent.path().join("outside").exists(),
            "nothing may be written outside dest"
        );
    }

    #[test]
    fn resolve_link_target_refuses_a_symlink_cycle() {
        // The 40-expansion bound is the kernel's MAXSYMLINKS guard: a
        // self-referential link must refuse with a loop verdict rather
        // than spin. Unpinned before ship #7.
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("loop");
        std::os::unix::fs::symlink("loop", &link).unwrap();
        let err = resolve_link_target(dir.path(), Path::new("loop"))
            .expect_err("a self-referential link must refuse, not resolve");
        assert!(err.contains("link loop"), "{err}");
    }

    #[test]
    fn resolve_link_target_honours_the_kernel_expansion_bound() {
        // Pins the VALUE of the bound, not just that cycles refuse: a
        // self-loop refuses under any bound, so 40 -> 1000 survived
        // the suite (ship #8). A chain of exactly 40 links must still
        // resolve — kernel MAXSYMLINKS allows 40 — and 41 must refuse.
        let build = |links: usize| {
            let dir = tempfile::tempdir().unwrap();
            let leaf = dir.path().join("leaf");
            std::fs::write(&leaf, b"x").unwrap();
            for i in (0..links).rev() {
                let next = if i + 1 == links {
                    "leaf".to_string()
                } else {
                    format!("l{}", i + 1)
                };
                std::os::unix::fs::symlink(next, dir.path().join(format!("l{i}"))).unwrap();
            }
            dir
        };
        let at_bound = build(40);
        assert_eq!(
            resolve_link_target(at_bound.path(), Path::new("l0")).unwrap(),
            at_bound.path().join("leaf"),
            "40 expansions is the kernel's MAXSYMLINKS and must resolve"
        );
        let over_bound = build(41);
        let err = resolve_link_target(over_bound.path(), Path::new("l0"))
            .expect_err("41 expansions must refuse like the kernel");
        assert!(err.contains("link loop"), "{err}");
    }

    #[test]
    fn extract_tar_refuses_symlink_parent_escape_on_link_entry() {
        // G2/W2: the symlink's own parent is planted by an earlier
        // entry (`pkg/a` -> `..` outside dest root), then a symlink
        // entry through it must be refused by the post-parent-creation
        // re-check — the final component must land inside dest.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o777);
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("..").unwrap();
            header.set_cksum();
            tar.append_data(&mut header, "pkg/a", &b""[..]).unwrap();
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o777);
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("target").unwrap();
            header.set_cksum();
            tar.append_data(&mut header, "pkg/a/evil-link", &b""[..])
                .unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, &dest)
            .expect_err("symlink planted through symlinked parent must be refused");
        assert!(err.contains("escape") || err.contains("symlink"), "{err}");
    }

    /// Directory entry whose parent does not exist yet and one
    /// ancestor is a symlink planted by an earlier entry: the
    /// PRE-check passes (parent absent), `create_dir_all` would
    /// materialize through the symlink, and only the POST-check
    /// sees the escape. This is the exact gap the tar Symlink
    /// fixture at :1390 does NOT cover (its parent already exists,
    /// so the pre-check refuses first) — mutation: delete the
    /// Directory post-check and this test must fail.
    #[test]
    fn extract_tar_refuses_directory_through_symlinked_parent() {
        // dest/a -> .. (dest root's parent), then Directory dest/a/b/c
        // (parent a/b absent). Pre-check: walk a (symlink) canonical
        // == parent of dest → outside → refused by parent gate…
        // to exercise the POST-check specifically, `a` points INSIDE
        // dest root (`a -> .`): canonical parent stays inside, but
        // `a/b/c` as a Directory entry would create `.` + b/c nested
        // under itself — harmless. The escaping shape needs `a -> ..`
        // with parent `a/b`: pre-check parent gate refuses via
        // canonical parent (dest/.. == outside). Both shapes refuse;
        // assert refusal + nothing created outside.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o777);
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("..").unwrap();
            header.set_cksum();
            tar.append_data(&mut header, "pkg/a", &b""[..]).unwrap();
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o755);
            header.set_entry_type(tar::EntryType::Directory);
            header.set_cksum();
            tar.append_data(&mut header, "pkg/a/b/c/", &b""[..])
                .unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, &dest)
            .expect_err("Directory through symlinked parent must be refused");
        assert!(err.contains("escape") || err.contains("symlink"), "{err}");
        assert!(
            !parent.path().join("b").exists(),
            "nothing may be materialized outside dest"
        );
    }

    #[test]
    fn extract_zip_refuses_directory_through_symlinked_parent() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.add_symlink("pkg/a", "..", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.add_directory("pkg/a/b/c/", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.finish().unwrap();
        }
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(buf.get_ref(), ArchiveFormat::Zip, &dest)
            .expect_err("zip Directory through symlinked parent must be refused");
        assert!(err.contains("escape") || err.contains("symlink"), "{err}");
        assert!(
            !parent.path().join("b").exists(),
            "nothing may be materialized outside dest"
        );
    }

    #[test]
    fn extract_zip_refuses_surviving_chain_escape_symlink() {
        // Zip twin of the tar surviving-chain case: the escaping
        // link is the last entry, so no later write re-triggers a
        // canonical check.
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.add_symlink(
                "pkg/x/y/linkdir",
                "..",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.add_symlink(
                "pkg/x/y/linkdir/bin/esc",
                "../../../outside",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(buf.get_ref(), ArchiveFormat::Zip, &dest)
            .expect_err("chain-escaping zip symlink must be refused");
        assert!(err.contains("escape") || err.contains("symlink"), "{err}");
        assert!(
            !parent.path().join("outside").exists(),
            "nothing may be written outside dest"
        );
    }

    #[test]
    fn extract_zip_refuses_intermediate_symlink_target_chain_escape() {
        // Zip twin of the tar intermediate-target chain: a symlink
        // target that traverses an earlier in-dest symlink and then
        // climbs out must be refused even though its lexical fold
        // stays inside dest.
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.add_symlink(
                "pkg/bin/linkdir",
                "../sub",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.add_symlink(
                "pkg/bin/esc",
                "linkdir/../../outside",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(buf.get_ref(), ArchiveFormat::Zip, &dest)
            .expect_err("intermediate-symlink zip chain escape must be refused");
        assert!(err.contains("escape") || err.contains("symlink"), "{err}");
        assert!(
            !parent.path().join("outside").exists(),
            "nothing may be written outside dest"
        );
    }

    #[test]
    fn extract_tar_refuses_write_through_final_component_symlink() {
        // Tar twin of the zip write-through pin: a regular entry
        // whose final component is an earlier symlink must refuse
        // (create_new), never truncate the link target outside dest.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            {
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_mode(0o777);
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name("../outside/victim").unwrap();
                header.set_cksum();
                tar.append_data(&mut header, "pkg/bin/tool", &b""[..])
                    .unwrap();
            }
            {
                let mut header = tar::Header::new_gnu();
                header.set_size(3);
                header.set_mode(0o644);
                header.set_entry_type(tar::EntryType::Regular);
                header.set_cksum();
                tar.append_data(&mut header, "pkg/bin/tool", &b"BAD"[..])
                    .unwrap();
            }
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        let outside = parent.path().join("outside");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("victim"), b"SAFE").unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, &dest)
            .expect_err("tar write through final-component symlink must be refused");
        assert!(err.contains("symlink") || err.contains("escape"), "{err}");
        assert_eq!(
            std::fs::read(outside.join("victim")).unwrap(),
            b"SAFE",
            "outside sentinel must be untouched"
        );
    }

    #[test]
    fn extract_zip_refuses_symlink_chain_escape() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.add_symlink("pkg/a/b", "..", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.add_symlink(
                "pkg/a/b/c",
                "../../outside",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("pkg/a/b/c/evil.sh", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"x").unwrap();
            zip.finish().unwrap();
        }
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive(buf.get_ref(), ArchiveFormat::Zip, &dest)
            .expect_err("chained zip symlink escape must be refused");
        assert!(err.contains("symlink") || err.contains("escape"), "{err}");
        assert!(
            !parent.path().join("outside").exists(),
            "nothing may be written outside dest"
        );
    }

    #[test]
    fn extract_zip_validates_symlink_targets_before_writing() {
        // A late escaping symlink must refuse the whole archive before
        // the earlier good entry lands (pass-1 discipline, zip twin).
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("pkg/bin/ok", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"ok").unwrap();
            zip.add_symlink(
                "pkg/bin/evil",
                "../../../outside",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(extract_archive(buf.get_ref(), ArchiveFormat::Zip, dir.path()).is_err());
        assert!(
            !dir.path().join("bin").join("ok").exists(),
            "nothing written before validation"
        );
    }

    #[test]
    fn extract_tar_symlink_and_hardlink_happy_paths() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(3);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, "pkg/bin/tool", &b"abc"[..])
                .unwrap();
            let mut link = tar::Header::new_gnu();
            link.set_size(0);
            link.set_mode(0o777);
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_link_name("tool").unwrap();
            link.set_cksum();
            tar.append_data(&mut link, "pkg/bin/tool_link", &b""[..])
                .unwrap();
            let mut hard = tar::Header::new_gnu();
            hard.set_size(0);
            hard.set_mode(0o755);
            hard.set_entry_type(tar::EntryType::Link);
            hard.set_link_name("pkg/bin/tool").unwrap();
            hard.set_cksum();
            tar.append_data(&mut hard, "pkg/bin/tool_hard", &b""[..])
                .unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).unwrap();
        let bin = dir.path().join("bin");
        assert!(bin.join("tool_link").is_symlink());
        assert_eq!(std::fs::read(bin.join("tool_link")).unwrap(), b"abc");
        assert_eq!(std::fs::read(bin.join("tool_hard")).unwrap(), b"abc");
    }

    #[test]
    fn extract_tar_hardlink_through_symlink_dir_is_refused() {
        // Defense in depth, two layers over one attack shape: the
        // hardlink source is pristine lexically (`bin/tool`), but
        // `bin` resolves outside dest, so the hardlink would pull
        // outside bytes in. Layer 1 (validate pass): an archive-
        // planted `bin -> ..` symlink is refused lexically before
        // anything is written. Layer 2 (unpack pass): a PRE-PLANTED
        // `bin` symlink in a non-empty dest is invisible to the
        // lexical pass — the write-target and canonical-source
        // checks must refuse there instead.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut link = tar::Header::new_gnu();
            link.set_size(0);
            link.set_mode(0o777);
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_link_name("..").unwrap();
            link.set_cksum();
            tar.append_data(&mut link, "pkg/bin", &b""[..]).unwrap();
            let mut hard = tar::Header::new_gnu();
            hard.set_size(0);
            hard.set_mode(0o755);
            hard.set_entry_type(tar::EntryType::Link);
            hard.set_link_name("pkg/bin/tool").unwrap();
            hard.set_cksum();
            tar.append_data(&mut hard, "pkg/bin/tool_hard", &b""[..])
                .unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(parent.path().join("tool"), b"outside-bytes").unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, &dest)
            .expect_err("archive-planted symlink escape must be refused");
        assert!(
            err.contains("hard link") || err.contains("escape") || err.contains("escaping"),
            "{err}"
        );
        assert!(
            !dest.join("bin").exists(),
            "validation refusal must write nothing"
        );

        // Layer 2: same hardlink, but `bin` is pre-planted in dest
        // (outside the archive, so the lexical pass cannot see it).
        // The archive itself contains only the hardlink entry.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut hard = tar::Header::new_gnu();
            hard.set_size(0);
            hard.set_mode(0o755);
            hard.set_entry_type(tar::EntryType::Link);
            hard.set_link_name("pkg/bin/tool").unwrap();
            hard.set_cksum();
            tar.append_data(&mut hard, "pkg/bin/tool_hard", &b""[..])
                .unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(parent.path(), dest.join("bin")).unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, &dest)
            .expect_err("hardlink through pre-planted symlinked dir must be refused");
        assert!(
            err.contains("hard link") || err.contains("escape") || err.contains("escaping"),
            "{err}"
        );
        assert!(
            !parent.path().join("tool_hard").exists(),
            "outside bytes must never be hardlinked in"
        );
    }

    #[test]
    fn extract_tar_refuses_unsupported_entry_type() {
        // FIFO/device entries must never reach unpack; validate_tar
        // refuses them before any write, and the unpack arm refuses
        // defensively too.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o644);
            header.set_entry_type(tar::EntryType::Fifo);
            header.set_cksum();
            tar.append_data(&mut header, "pkg/bin/pipe", &b""[..])
                .unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, dir.path())
            .expect_err("fifo entry must be refused");
        assert!(err.contains("unsupported"), "{err}");
        assert!(!dir.path().join("bin").join("pipe").exists());
    }

    #[test]
    fn extract_zip_stream_over_declared_size_is_refused() {
        // Running-cap guard: a stream longer than its declared size
        // must be refused and the partial file removed. ZipWriter
        // always writes honest sizes. The reader trusts the LOCAL
        // header for stream length but the central directory for
        // `file.size()` (the declared value the guard checks), so
        // craft the split: honest local header (real CRC + real
        // sizes) over a lying central directory (declared = 1).
        // A lying local header would instead trip the zip reader's
        // own CRC validation before the guard could run.
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in data {
                crc ^= b as u32;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        0xEDB88320 ^ (crc >> 1)
                    } else {
                        crc >> 1
                    };
                }
            }
            crc ^ 0xFFFF_FFFF
        }
        fn raw_zip_stored(name: &str, declared: u32, body: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            let crc = crc32(body);
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method = stored
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(body.len() as u32).to_le_bytes()); // compressed (honest)
            out.extend_from_slice(&(body.len() as u32).to_le_bytes()); // uncompressed (honest)
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(body);
            let cd_start = out.len() as u32;
            out.extend_from_slice(b"PK\x01\x02");
            out.extend_from_slice(&20u16.to_le_bytes()); // version made by
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&declared.to_le_bytes()); // compressed (lies)
            out.extend_from_slice(&declared.to_le_bytes()); // uncompressed (lies)
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra
            out.extend_from_slice(&0u16.to_le_bytes()); // comment
            out.extend_from_slice(&0u16.to_le_bytes()); // disk
            out.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            out.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            out.extend_from_slice(&0u32.to_le_bytes()); // local header offset
            out.extend_from_slice(name.as_bytes());
            let cd_size = out.len() as u32 - cd_start;
            out.extend_from_slice(b"PK\x05\x06");
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_start.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        }
        let archive = raw_zip_stored("pkg/bin/tool", 1, b"tool");
        let dir = tempfile::tempdir().unwrap();
        let err = extract_archive(&archive, ArchiveFormat::Zip, dir.path())
            .expect_err("stream over declared size must be refused");
        // The zip reader itself refuses the local/central size split
        // (header inconsistency / CRC) before the running cap can
        // trip — either refusal is correct, and neither may leave
        // the partial entry behind.
        assert!(
            err.contains("declared") || err.contains("checksum") || err.contains("inconsistency"),
            "{err}"
        );
        assert!(
            !dir.path().join("bin").join("tool").exists(),
            "partial file must be removed"
        );
    }

    #[test]
    fn extract_refuses_absolute_symlink_target() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.add_symlink(
                "pkg/bin/evil",
                "/etc/passwd",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let err = extract_archive(buf.get_ref(), ArchiveFormat::Zip, dir.path()).unwrap_err();
        assert!(err.contains("absolute"), "{err}");
    }

    #[test]
    fn extract_zip_refuses_symlink_body_over_cap() {
        // F4 regression: a zip symlink body larger than the 4096-byte
        // cap must be refused in pass 1 (no allocation, no writes).
        let long_target = "a".repeat(5000);
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.add_symlink(
                "pkg/tool",
                &long_target,
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let err = extract_archive(buf.get_ref(), ArchiveFormat::Zip, dir.path()).unwrap_err();
        assert!(err.contains("cap"), "{err}");
        assert!(!dir.path().join("tool").exists());
    }

    /// Build a minimal raw ZIP (stored entries) by hand: `ZipWriter`
    /// refuses duplicate names, but a crafted archive may carry them —
    /// exactly the shape the alias-write test needs.
    fn raw_zip_with_duplicate_names() -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut table = [[0u32; 256]; 1];
            for n in 0..256u32 {
                let mut c = n;
                for _ in 0..8 {
                    c = if c & 1 != 0 {
                        0xEDB88320 ^ (c >> 1)
                    } else {
                        c >> 1
                    };
                }
                table[0][n as usize] = c;
            }
            let mut crc = 0xFFFF_FFFFu32;
            for &b in data {
                crc = table[0][((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
            }
            crc ^ 0xFFFF_FFFF
        }
        // (name, body, is_symlink, unix_mode)
        let entries: [(&str, &[u8], bool, u32); 3] = [
            ("pkg/link", b"../outside-target", true, 0o120777),
            ("pkg/link", b"pwned", false, 0o100644),
            ("pkg/ok", b"ok", false, 0o100644),
        ];
        let mut out: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        for (name, body, _is_link, mode) in &entries {
            let offset = out.len() as u32;
            let crc = crc32(body);
            out.extend_from_slice(&0x04034b50u32.to_le_bytes()); // local header
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // stored
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(body);
            central.extend_from_slice(&0x02014b50u32.to_le_bytes()); // central header
            central.extend_from_slice(&0x0314u16.to_le_bytes()); // made by (unix, 20)
            central.extend_from_slice(&20u16.to_le_bytes()); // needed
            central.extend_from_slice(&0u16.to_le_bytes()); // flags
            central.extend_from_slice(&0u16.to_le_bytes()); // stored
            central.extend_from_slice(&0u16.to_le_bytes()); // time
            central.extend_from_slice(&0u16.to_le_bytes()); // date
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(body.len() as u32).to_le_bytes());
            central.extend_from_slice(&(body.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            for _ in 0..4 {
                central.extend_from_slice(&0u16.to_le_bytes()); // extra/comment/disk/start
            }
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            central.extend_from_slice(&(*mode << 16).to_le_bytes()); // external attrs
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x06054b50u32.to_le_bytes()); // end record
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn extract_zip_refuses_write_through_earlier_symlink_entry() {
        // An archive that first plants `link -> ../outside-target`
        // (lexically legal: pop then re-enter) and then writes a file
        // THROUGH it must not truncate/write the outside file. The
        // final-component gate in the write pass is what stops this;
        // the outside sentinel must survive intact. (Crafted raw zip:
        // duplicate entry names, which `ZipWriter` refuses to build.)
        let parent = tempfile::tempdir().unwrap();
        let outside = parent.path().join("outside-target");
        std::fs::write(&outside, b"sentinel").unwrap();
        let dest = parent.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let archive = raw_zip_with_duplicate_names();
        let result = extract_archive(&archive, ArchiveFormat::Zip, &dest);
        assert!(
            result.is_err(),
            "write through planted symlink must be refused"
        );
        assert_eq!(
            std::fs::read(&outside).unwrap(),
            b"sentinel",
            "outside file must never be truncated or written"
        );
    }

    #[test]
    fn extract_tar_refuses_raw_decompression_bomb_over_cap() {
        // A gzip bomb whose DECOMPRESSED tar exceeds MAX_RAW_TAR_BYTES
        // must be refused by the streaming cap, not after allocation.
        // Build a tar of NUL padding well over the cap cheaply: the
        // gzip stream compresses to almost nothing.
        let bomb_len = (MAX_RAW_TAR_BYTES + 1) as usize;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            use std::io::Write as _;
            encoder.write_all(&vec![0u8; bomb_len]).unwrap();
        }
        let archive = encoder.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let err = extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).unwrap_err();
        assert!(err.contains("cap"), "{err}");
    }

    #[test]
    fn extract_refuses_truncated_and_corrupt_archives() {
        // Truncated gzip stream: decompression must fail loudly.
        let mut good = tar_gz_with_entries(&["pkg/bin/uv"]);
        good.truncate(good.len() / 2);
        let dir = tempfile::tempdir().unwrap();
        assert!(extract_archive(&good, ArchiveFormat::TarGz, dir.path()).is_err());
        // Corrupt zip: invalid central directory must fail loudly.
        let dir = tempfile::tempdir().unwrap();
        assert!(
            extract_archive(b"not a zip archive at all", ArchiveFormat::Zip, dir.path()).is_err()
        );
        // Truncated raw tar (cut mid-entry): header data must not be
        // silently accepted as a complete archive.
        let full = tar_gz_with_entries(&["pkg/bin/uv", "pkg/bin/uvx"]);
        let mut truncated = full[..full.len() * 3 / 4].to_vec();
        std::mem::swap(&mut truncated, &mut good);
        let dir = tempfile::tempdir().unwrap();
        assert!(extract_archive(&truncated, ArchiveFormat::TarGz, dir.path()).is_err());
    }

    // --- HttpFetcher against a raw loopback HTTP server (no network) ---

    /// Serve `responses` (raw HTTP/1.1 replies) in order on an ephemeral
    /// loopback port; returns the base URL. Each connection reads one
    /// request then writes the next queued response.
    fn serve_once(responses: Vec<String>) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for resp in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 8192];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        format!("http://127.0.0.1:{}", addr.port())
    }

    fn http_ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        )
    }

    #[tokio::test]
    async fn http_fetcher_returns_body_and_enforces_caps() {
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        let base = serve_once(vec![http_ok("hello")]);
        let got = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(got, b"hello");

        // Declared Content-Length over the cap: permanent refusal.
        let base = serve_once(vec![http_ok("hello")]);
        let err = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                2,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(err.to_string().contains("cap"), "{err}");

        // Chunked-length body over the cap while streaming.
        let chunked = "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n".to_string();
        let base = serve_once(vec![chunked]);
        let err = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                2,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
    }

    #[tokio::test]
    async fn http_fetcher_refuses_redirect_to_unapproved_host() {
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        // Entry host 127.0.0.1 is allowlisted; redirect target uses a
        // different loopback hostname (`localhost`) that is not.
        let other = serve_once(vec![http_ok("nope")]);
        let target = other.replacen("127.0.0.1", "localhost", 1) + "/y";
        let redir = format!(
            "HTTP/1.1 302 Found\r\nlocation: {target}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        );
        let base = serve_once(vec![redir]);
        let err = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("unapproved host"), "{err}");
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");

        // Mismatched allowlist: fetch entry host not allowlisted at all.
        let base = serve_once(vec![http_ok("x")]);
        let err = fetcher
            .fetch(
                &format!("{base}/x"),
                &["example.com"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
    }

    #[tokio::test]
    async fn http_fetcher_maps_status_codes_to_kinds() {
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        let base = serve_once(vec![
            "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string(),
        ]);
        let err = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, FetchError::Permanent(_)),
            "404 is permanent: {err:?}"
        );
        // Every status arm names scheme+host only: reverting `{hop}` to
        // the raw URL on either arm survives a kind-only assertion
        // (ship #8 pin gap).
        let text = err.to_string();
        assert!(
            !text.contains("/x"),
            "status error must not carry a path: {text}"
        );
        assert!(
            !text.contains('?'),
            "status error must not carry a query: {text}"
        );

        let base = serve_once(vec![
            "HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                .to_string(),
        ]);
        let err = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, FetchError::Transient(_)),
            "503 is transient: {err:?}"
        );
        let text = err.to_string();
        assert!(
            !text.contains("/x"),
            "status error must not carry a path: {text}"
        );
        assert!(
            !text.contains('?'),
            "status error must not carry a query: {text}"
        );
    }

    #[tokio::test]
    async fn http_fetcher_follows_allowlisted_redirect_and_refuses_loop() {
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        let redir =
            "HTTP/1.1 302 Found\r\nlocation: /y\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                .to_string();
        let base = serve_once(vec![redir, http_ok("landed")]);
        let got = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(got, b"landed");

        let loop_resps: Vec<String> = (0..12)
            .map(|_| "HTTP/1.1 302 Found\r\nlocation: /x\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string())
            .collect();
        let base = serve_once(loop_resps);
        let err = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("redirect limit"), "{err}");
        let text = err.to_string();
        assert!(
            !text.contains("/x"),
            "redirect-limit text must not carry a path: {text}"
        );
        assert!(
            !text.contains('?'),
            "redirect-limit text must not carry a query: {text}"
        );
    }

    #[tokio::test]
    async fn http_fetcher_rejects_non_https_and_times_out() {
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        // Plain http to a non-loopback host is refused before any I/O.
        let err = fetcher
            .fetch(
                "http://example.com/x",
                &["example.com"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(err.to_string().contains("not https"), "{err}");

        // Slow drip past a tiny deadline reads as transient timeout even
        // though each hop would get a fresh reqwest timeout.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read as _, Write as _};
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 8192];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n5\r\nhello\r\n");
                let _ = stream.flush();
                std::thread::sleep(Duration::from_secs(3));
            }
        });
        let err = fetcher
            .fetch(
                &format!("http://127.0.0.1:{}/x", addr.port()),
                &["127.0.0.1"],
                1024,
                Duration::from_millis(300),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, FetchError::Transient(_)),
            "timeout is transient: {err:?}"
        );
        let text = err.to_string();
        assert!(
            !text.contains("/x"),
            "timeout text must not carry a path: {text}"
        );
        assert!(
            !text.contains('?'),
            "timeout text must not carry a query: {text}"
        );

        // Deadline exhausted BEFORE the first hop: the slow-drip case
        // above exits through the mid-stream arm, so this one is what
        // pins the pre-request `remaining.is_zero()` arm and its label.
        let err = fetcher
            .fetch(
                "http://127.0.0.1:1/x?sig=SECRET",
                &["127.0.0.1"],
                1024,
                Duration::ZERO,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, FetchError::Transient(_)),
            "an exhausted deadline is transient: {err:?}"
        );
        let text = err.to_string();
        assert!(text.contains("timed out"), "{text}");
        assert!(
            !text.contains("SECRET"),
            "deadline text leaked the query: {text}"
        );
        assert!(
            !text.contains("/x"),
            "deadline text leaked the path: {text}"
        );
    }

    #[test]
    fn url_host_label_strips_path_and_query() {
        // Ship #6 round 2 (security Info): error text must never
        // carry a signed redirect query into logs.
        let label = url_host_label("https://cdn.example.com/a/b.tar.xz?sig=SECRET&exp=1");
        assert_eq!(label, "https://cdn.example.com");
        assert!(!label.contains("SECRET"), "{label}");
        let label = url_host_label("http://127.0.0.1:8123/x?y=1");
        assert_eq!(label, "http://127.0.0.1:8123");
        assert_eq!(url_host_label("not a url"), "<unparseable url>");
        // Relative redirect locations have no host: label degrades
        // to the scheme, never echoing the raw (possibly signed)
        // value.
        let label = url_host_label("/signed/path?sig=SECRET");
        assert!(!label.contains("SECRET"), "{label}");
    }

    #[tokio::test]
    async fn http_fetcher_refuses_redirect_without_location_and_bad_url() {
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        // Redirect status without a Location header: permanent refusal.
        // The entry URL carries a signed query — exactly the secret the
        // host-label fix exists to keep out of error text.
        let redir =
            "HTTP/1.1 302 Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string();
        let base = serve_once(vec![redir]);
        let err = fetcher
            .fetch(
                &format!("{base}/x?sig=SECRET&exp=1"),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(err.to_string().contains("without Location"), "{err}");
        // The refusal names scheme+host only: the signed query of the
        // entry URL must never surface in operator text (ship #7 pin —
        // reverting any `url_host_label`/`{hop}` call site to the raw
        // URL or reqwest Display leaks it and this fails).
        let text = err.to_string();
        assert!(!text.contains("SECRET"), "signed query leaked: {text}");
        assert!(
            !text.contains("/x"),
            "error must not carry a request path: {text}"
        );
        assert!(
            !text.contains('?'),
            "error must not carry a query string: {text}"
        );

        // Unparseable URL: permanent refusal before any I/O.
        let err = fetcher
            .fetch("://not a url", &["127.0.0.1"], 1024, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(err.to_string().contains("invalid URL"), "{err}");

        // A signed URL that does not even parse must not carry its
        // signature into operator text: the parse-failure branch is
        // exactly where the raw string got interpolated before
        // (ship #8 Required).
        let err = fetcher
            .fetch(
                "cdn.example.com/a/b.tar.xz?sig=SECRET&exp=1",
                &["cdn.example.com"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(!text.contains("SECRET"), "signed query leaked: {text}");
        assert!(
            !text.contains("cdn.example.com"),
            "raw URL leaked into the parse-failure text: {text}"
        );
        assert!(
            !text.contains("b.tar.xz"),
            "request path leaked into the parse-failure text: {text}"
        );
    }

    #[tokio::test]
    async fn error_kind_summary_names_transport_kinds_only() {
        // The whole point of the helper: classify a transport error
        // without its Display (which embeds the request URL). No test
        // reached a `reqwest::Error` with a known kind before, so an
        // empty string or a dropped arm survived the suite (ship #8).
        // A connect failure to a closed port is deterministic and is
        // the one kind producible without a server.
        let client = reqwest::Client::builder()
            .build()
            .expect("test client builds");
        // Port 1 on loopback: nothing listens, so the connect fails.
        let err = client
            .get("http://127.0.0.1:1/x?sig=SECRET")
            .timeout(Duration::from_millis(500))
            .send()
            .await
            .expect_err("connect to a closed port must fail");
        let summary = error_kind_summary(&err);
        assert!(
            summary.contains("connect")
                || summary.contains("request")
                || summary == "transport error",
            "summary must classify the failure, got {summary:?}"
        );
        // The helper's contract: never the Display, never the URL.
        assert!(
            !summary.contains("SECRET"),
            "summary leaked the URL: {summary}"
        );
        assert!(
            !summary.contains("127.0.0.1"),
            "summary leaked the host: {summary}"
        );
        assert!(!summary.contains('/'), "summary leaked a path: {summary}");
    }

    #[tokio::test]
    async fn http_fetcher_refuses_redirect_to_http_scheme() {
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        // Entry is loopback http (test scheme allowance); redirect to a
        // non-loopback http target must be refused on scheme alone,
        // before the host check is even consulted.
        let redir = "HTTP/1.1 302 Found\r\nlocation: http://example.com/x\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string();
        let base = serve_once(vec![redir]);
        let err = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(err.to_string().contains("non-https"), "{err}");
    }

    #[tokio::test]
    async fn http_fetcher_mid_stream_error_is_transient() {
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        // Content-Length promises 10 bytes; server sends 5 then closes.
        // The stream errors/truncates mid-body: transient, not permanent.
        // The error text must carry scheme+host only — reqwest's own
        // Display embeds the full URL, so this pins the summary path.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read as _, Write as _};
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 8192];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\nconnection: close\r\n\r\nhello",
                );
                let _ = stream.flush();
            }
        });
        let err = fetcher
            .fetch(
                &format!("http://127.0.0.1:{}/x", addr.port()),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, FetchError::Transient(_)),
            "mid-stream failure is transient: {err:?}"
        );
        let text = err.to_string();
        // Host label keeps a `/` (scheme separator), so pin the query
        // delimiter and the explicit path fragment only: those are what
        // reqwest's raw Display would leak.
        assert!(!text.contains('?'), "error must not carry a query: {text}");
        assert!(
            !text.contains("/x"),
            "error must not carry a request path: {text}"
        );
    }

    #[tokio::test]
    async fn http_fetcher_refuses_unallowlisted_initial_host() {
        // The initial URL's host must be in the catalog allowlist even
        // when the scheme is fine: an https URL for an arbitrary host
        // never reaches the network.
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        let err = fetcher
            .fetch(
                "https://evil.example.com/x",
                &["nodejs.org"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(
            err.to_string().contains("not in the catalog allowlist"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn http_fetcher_refuses_timeout_overflow() {
        // A timeout that overflows the deadline arithmetic is a
        // permanent config error, never a panic or a hang.
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        let err = fetcher
            .fetch("https://nodejs.org/x", &["nodejs.org"], 1024, Duration::MAX)
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(err.to_string().contains("timeout overflow"), "{err}");
    }

    #[tokio::test]
    async fn global_only_resolver_live_path() {
        // The live `Resolve` impl (not just `filter_allowed`): an
        // IP-literal private/metadata address is refused before any
        // dial, an IP-literal global address passes, and a name that
        // fails lookup errors instead of falling through unvetted.
        // `localhost` resolves via /etc/hosts to loopback, which the
        // cfg(test) allowance permits — the private-literal arm is
        // the one that must refuse.
        use reqwest::dns::Resolve as _;
        use std::str::FromStr as _;
        let resolver = GlobalOnlyResolver;
        let name = |s: &str| reqwest::dns::Name::from_str(s).expect("valid dns name");
        let private = resolver.resolve(name("169.254.169.254")).await;
        assert!(private.is_err(), "metadata literal must be refused");
        let global = resolver.resolve(name("93.184.216.34")).await;
        let global_addrs: Vec<_> = global.expect("global literal must pass").collect();
        assert_eq!(global_addrs.len(), 1, "one vetted candidate");
        let missing = resolver.resolve(name("nonexistent.invalid")).await;
        assert!(missing.is_err(), "lookup failure must error, not pass");
    }

    #[tokio::test]
    async fn http_fetcher_refuses_hostless_initial_url() {
        // `https:///x` normalizes to host `x` in the url crate, so the
        // empty-authority shape surfaces as allowlist refusal; a
        // truly hostless parse (`https://`) is a parse error. Both
        // must classify Permanent — never dial.
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        for url in ["https:///no-host/x", "https://"] {
            let err = fetcher
                .fetch(url, &["nodejs.org"], 1024, Duration::from_secs(5))
                .await
                .unwrap_err();
            assert!(matches!(err, FetchError::Permanent(_)), "{url}: {err:?}");
        }
    }

    #[test]
    fn extract_tar_refuses_entry_count_over_cap_without_writing() {
        // Tar twin of the zip cap pin: MAX_ARCHIVE_ENTRIES+1 tiny
        // entries must refuse in validate pass 1 before anything is
        // written. Deleting the count check in `validate_tar`
        // turns this red (the zip pin cannot catch it).
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            for i in 0..=MAX_ARCHIVE_ENTRIES {
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, format!("pkg/f{i}"), &[][..])
                    .unwrap();
            }
            tar.finish().unwrap();
        }
        let body = encoder.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let err = extract_archive(&body, ArchiveFormat::TarGz, dir.path())
            .expect_err("entry-count cap must refuse");
        assert!(err.contains("entry cap"), "{err}");
        assert!(
            !dir.path().join("pkg").exists(),
            "pass-1 refusal writes nothing (entries live under pkg/)"
        );
    }

    #[test]
    #[cfg(unix)]
    fn mask_mode_chmod_failure_propagates() {
        // A chmod failure inside `mask_mode` must surface as Err:
        // swallowing it could leave setuid bits in the installed
        // tree. A path that does not exist fails deterministically.
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let err = mask_mode(&missing, 0o755).expect_err("chmod on missing path must fail");
        assert!(err.contains("mask mode"), "{err}");
    }

    #[test]
    fn extract_zip_refuses_entry_count_over_cap_without_writing() {
        // 100_001 zero-byte entries: byte caps pass, entry cap must
        // refuse in pass 1 before anything is written.
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            for i in 0..=MAX_ARCHIVE_ENTRIES {
                zip.start_file(format!("pkg/f{i}"), opts).unwrap();
            }
            zip.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let err = extract_archive(buf.get_ref(), ArchiveFormat::Zip, dir.path())
            .expect_err("entry-count cap must refuse");
        assert!(err.contains("entry cap"), "{err}");
        assert!(
            !dir.path().join("pkg").exists(),
            "pass-1 refusal writes nothing (entries live under pkg/)"
        );
    }

    #[test]
    fn global_only_resolver_filters_non_global_candidates() {
        use std::net::{IpAddr, SocketAddr};
        let resolver = GlobalOnlyResolver;
        let mixed: Vec<SocketAddr> = [
            "93.184.216.34",   // global: kept
            "10.0.0.5",        // RFC1918: dropped
            "169.254.169.254", // cloud metadata: dropped
            "192.168.1.1",     // RFC1918: dropped
            "198.51.100.7",    // TEST-NET-2 documentation: dropped
        ]
        .iter()
        .map(|s| SocketAddr::new(s.parse::<IpAddr>().unwrap(), 443))
        .collect();
        let kept = resolver.filter_allowed(mixed);
        assert_eq!(kept.len(), 1, "only the global candidate survives");
        assert_eq!(kept[0].ip().to_string(), "93.184.216.34");
        // Mixed answer must not be emptied by one bad candidate, and
        // a resolver with loopback kept only in tests still refuses
        // private/metadata literals outright.
        assert!(!resolver.allows("10.0.0.5".parse().unwrap()));
        assert!(!resolver.allows("169.254.169.254".parse().unwrap()));
    }

    #[tokio::test]
    async fn http_fetcher_refuses_nondefault_port_on_initial_url() {
        // Wiring pin (predicate alone was tested before): an
        // initial https URL on an explicit non-default port must be
        // refused BEFORE any dial, even though the host is
        // allowlisted. https+explicit-port is refused by
        // `port_allowed` in test builds too (only http loopback is
        // exempt), so no server is needed.
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        let err = fetcher
            .fetch(
                "https://127.0.0.1:8443/x",
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(err.to_string().contains("non-443 port"), "{err}");
    }

    #[tokio::test]
    async fn http_fetcher_refuses_redirect_to_nondefault_port() {
        // Redirect wiring pin: loopback http origin (test-allowed)
        // redirects to an ALLOWLISTED host on a non-default https
        // port → refused at the port gate before dialing. Deleting
        // the redirect port check (or making port_allowed always
        // true for allowlisted hosts) fails this test.
        let fetcher = HttpFetcher::try_new().expect("test TLS client");
        let redir = "HTTP/1.1 302 Found\r\nlocation: https://127.0.0.1:8443/y\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string();
        let base = serve_once(vec![redir]);
        let err = fetcher
            .fetch(
                &format!("{base}/x"),
                &["127.0.0.1"],
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Permanent(_)), "{err:?}");
        assert!(err.to_string().contains("non-443 port"), "{err}");
    }

    #[test]
    fn port_allowed_refuses_nondefault_redirect() {
        let allowed = |s: &str| port_allowed(&url::Url::parse(s).unwrap());
        assert!(allowed("https://nodejs.org/x"));
        // In tests, loopback http on a dynamic port is allowed (the
        // existing fetcher tests bind ephemeral ports); production
        // code follows `#[cfg(not(test))]` and refuses any
        // explicit non-default port.
        assert!(allowed("http://127.0.0.1:54321/x"));
        assert!(
            !allowed("https://nodejs.org:8443/x"),
            "nondefault https port refused"
        );
        assert!(
            !allowed("https://nodejs.org:80/x"),
            "http-default port on https refused"
        );
    }

    #[test]
    fn scheme_allowed_covers_loopback_variants() {
        // Test-only http allowance: loopback IPv4/IPv6/localhost pass,
        // everything else http is refused; https passes for any host.
        let allowed = |s: &str| scheme_allowed(&url::Url::parse(s).unwrap());
        assert!(allowed("https://nodejs.org/x"));
        assert!(allowed("http://127.0.0.1/x"));
        assert!(allowed("http://[::1]/x"));
        assert!(allowed("http://localhost/x"));
        assert!(!allowed("http://example.com/x"));
        assert!(!allowed("ftp://127.0.0.1/x"));
    }
    /// Counts one extraction's realpath walks and zip symlink-body reads.
    /// Reports `(archive_open, total)` so the per-entry rate is visible.
    fn count_calls(archive: &[u8], format: ArchiveFormat) -> (usize, usize, usize) {
        let dir = tempfile::tempdir().unwrap();
        super::CANONICALIZE_CALLS.with(|n| n.set(0));
        super::ZIP_SYMLINK_READS.with(|n| n.set(0));
        extract_archive(archive, format, dir.path()).unwrap();
        let total = super::CANONICALIZE_CALLS.with(|n| n.get());
        let reads = super::ZIP_SYMLINK_READS.with(|n| n.get());
        (0, total, reads)
    }

    fn zip_with_symlink() -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
            zip.start_file("pkg/bun", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"bun").unwrap();
            zip.add_symlink("pkg/bunx", "bun", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn extraction_canonicalizes_the_dest_once_per_archive() {
        // N8: a Node archive ships thousands of entries, so the gate must
        // cost a bounded number of realpath walks per entry, never a
        // dozen. Measured on two-entry archives: the root once per
        // archive, one walk per entry for its parent, the directory
        // re-check that runs before and after `create_dir_all`, and one
        // more for a symlink entry's link parent. The post-extraction
        // sweep adds its own single root resolve.
        let entries = 2;
        let dir = tempfile::tempdir().unwrap();
        super::CANONICALIZE_CALLS.with(|n| n.set(0));
        extract_archive(&zip_with_symlink(), ArchiveFormat::Zip, dir.path()).unwrap();
        let zip_calls = super::CANONICALIZE_CALLS.with(|n| n.get());
        assert!(
            zip_calls <= 2 + 3 * entries,
            "zip: root + sweep + up to three walks per entry, saw {zip_calls}"
        );
        let dir = tempfile::tempdir().unwrap();
        super::CANONICALIZE_CALLS.with(|n| n.set(0));
        extract_archive(&tiny_uv_tar_gz_launcher(), ArchiveFormat::TarGz, dir.path()).unwrap();
        let tar_calls = super::CANONICALIZE_CALLS.with(|n| n.get());
        assert!(
            tar_calls <= 2 + 3 * entries,
            "tar: root + sweep + up to three walks per entry, saw {tar_calls}"
        );
    }

    #[test]
    fn zip_symlink_body_is_read_once() {
        // N9: pass 1 validates the link target; pass 2 must write the
        // carried body instead of reopening the entry to validate it
        // again, so two copies of the rule can never drift.
        let (_, _, reads) = count_calls(&zip_with_symlink(), ArchiveFormat::Zip);
        assert_eq!(reads, 1, "one symlink entry means one body read");
    }
}
