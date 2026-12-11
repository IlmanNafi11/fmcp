//! Host parsing shared by config (loopback detection) and the server's
//! SSRF / origin guards. One implementation: `bare_host` normalizes a
//! `Host`-style authority, `host_of_url` extracts the host from a URL.

/// Strip `:port` (and IPv6 brackets' port) and lowercase a `Host`-style
/// authority. Returns the bare host: `example.com`, `127.0.0.1`, or
/// `[::1]` for bracketed IPv6.
pub fn bare_host(host: &str) -> String {
    let host = host.trim().to_ascii_lowercase();
    match host.rfind(']') {
        Some(end) => host[..=end].to_owned(),
        None => host.split(':').next().unwrap_or(&host).to_owned(),
    }
}

/// Host part of `url` (`scheme://[user@]host[:port]/...`), lowercased, port
/// stripped, userinfo removed. Returns `example.com`, `127.0.0.1`, or
/// `[::1]`. `None` when the URL has no `://` authority or an empty host.
pub fn host_of_url(url: &str) -> Option<String> {
    let rest = url.trim().split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let hostport = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    if hostport.is_empty() {
        return None;
    }
    Some(bare_host(hostport))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_host_strips_port_and_lowercases() {
        assert_eq!(bare_host("LOCALHOST:3000"), "localhost");
        assert_eq!(bare_host("127.0.0.1:8080"), "127.0.0.1");
        assert_eq!(bare_host("[::1]:8080"), "[::1]");
        assert_eq!(bare_host("example.com"), "example.com");
    }

    #[test]
    fn host_of_url_extracts_and_normalizes() {
        assert_eq!(
            host_of_url("https://User@Example.COM:8443/path").as_deref(),
            Some("example.com")
        );
        assert_eq!(host_of_url("http://[::1]:8080/x").as_deref(), Some("[::1]"));
        assert_eq!(
            host_of_url("http://127.0.0.1:4321").as_deref(),
            Some("127.0.0.1")
        );
        assert!(host_of_url("").is_none());
        assert!(host_of_url("https://").is_none());
        assert!(host_of_url("no-scheme").is_none());
    }
}
