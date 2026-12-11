//! Host parsing shared by config (loopback detection) and the server's
//! SSRF / origin guards. One implementation: `bare_host` normalizes a
//! `Host`-style authority, `host_of_url` extracts the host from a URL.

use std::net::IpAddr;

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

/// True when `ip` is a globally routable unicast address (not loopback,
/// private, link-local, multicast, broadcast, documentation, CGNAT, or
/// unspecified). Std `is_global` (unstable) is avoided; the checks mirror
/// the IANA special-purpose registries (SEC-01 SSRF guard).
pub fn is_global_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(o[0] == 0
                || o[0] == 10
                || o[0] == 127
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 169 && o[1] == 254)
                || (o[0] == 172 && (16..=31).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 192 && o[1] == 88 && o[2] == 99)
                || (o[0] == 192 && o[1] == 168)
                || (o[0] == 198 && (18..=19).contains(&o[1]))
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
                || o[0] >= 224)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_global_ip(IpAddr::V4(v4));
            }
            let s = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xff0e) == 0xff00
                || s[0] == 0x2001 && s[1] == 0x0db8)
        }
    }
}

/// True when `ip` falls inside any `(network, prefix-len)` CIDR allowlist
/// entry of the same address family (SEC-01).
pub fn ip_in_cidrs(ip: IpAddr, cidrs: &[(IpAddr, u8)]) -> bool {
    cidrs.iter().any(|(net, prefix)| match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(n)) => {
            let bits = (*prefix).min(32) as u32;
            if bits == 0 {
                return true;
            }
            let shift = 32 - bits;
            (a.to_bits() >> shift) == (n.to_bits() >> shift)
        }
        (IpAddr::V6(a), IpAddr::V6(n)) => {
            let bits = (*prefix).min(128) as u32;
            if bits == 0 {
                return true;
            }
            let shift = 128 - bits;
            (a.to_bits() >> shift) == (n.to_bits() >> shift)
        }
        _ => false,
    })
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
