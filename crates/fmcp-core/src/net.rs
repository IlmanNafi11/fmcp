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

/// True when `url` carries the `http` scheme (any ASCII case).
pub fn url_scheme_is_http(url: &str) -> bool {
    url.get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("http:"))
        && url.get(5..7).is_some_and(|s| s == "//")
}

/// True when `url` carries the `https` scheme (any ASCII case).
pub fn url_scheme_is_https(url: &str) -> bool {
    url.get(..6)
        .is_some_and(|s| s.eq_ignore_ascii_case("https:"))
        && url.get(6..8).is_some_and(|s| s == "//")
}

/// True for loopback hosts (`localhost`, `127.0.0.0/8`, `::1`) in `url`.
pub fn is_loopback_host_of(url: &str) -> bool {
    let Some(host) = host_of_url(url) else {
        return false;
    };
    if host == "localhost" || host == "[::1]" || host == "::1" {
        return true;
    }
    host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Validate a discovered secret-bearing endpoint URL (SEC-01/SEC-02
/// policy, same shape as the server-side registration validation):
/// http(s) scheme only; plain http only on loopback hosts or IP-literal
/// hosts inside `allow_cidrs`; IP-literal hosts must be loopback, global
/// ([`is_global_ip`]), or allowlisted. DNS names are NOT resolved here —
/// the connect-time guarded resolver re-checks every dialed address,
/// so a name resolving private is refused at dial time. Returns `Err`
/// with a static reason string (never echoing the URL, which may carry
/// credentials in userinfo) on violation.
pub fn validate_endpoint_url(url: &str, allow_cidrs: &[(IpAddr, u8)]) -> Result<(), &'static str> {
    let url = url.trim();
    if !(url_scheme_is_http(url) || url_scheme_is_https(url)) {
        return Err("endpoint must use the http(s) scheme");
    }
    if url_scheme_is_http(url) && !is_loopback_host_of(url) {
        let ip_ok = host_of_url(url)
            .and_then(|h| h.trim_matches(['[', ']']).parse::<IpAddr>().ok())
            .is_some_and(|ip| ip_in_cidrs(ip, allow_cidrs));
        if !ip_ok {
            return Err("endpoint must use https (http allowed only on loopback hosts)");
        }
    }
    let Some(host) = host_of_url(url) else {
        return Err("endpoint missing host");
    };
    let bare = host.trim_matches(['[', ']']);
    if let Ok(ip) = bare.parse::<IpAddr>() {
        if ip.is_loopback() || ip_in_cidrs(ip, allow_cidrs) {
            return Ok(());
        }
        if !is_global_ip(ip) {
            return Err(
                "endpoint host must be a global address (private/link-local/metadata ranges rejected)",
            );
        }
    }
    Ok(())
}

/// Origin (`scheme://authority`, lowercased scheme+authority) of `url`,
/// for pinning a discovered endpoint against an operator-configured
/// endpoint. Returns `None` when the URL has no `://` authority.
pub fn url_origin(url: &str) -> Option<String> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() {
        return None;
    }
    Some(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase()
    ))
}

/// Percent-decode one `application/x-www-form-urlencoded` value: `%XX`
/// bytes and `+` → space. Invalid escapes pass through literally;
/// invalid UTF-8 is lossy-decoded (a malformed OAuth code/state then
/// simply fails the downstream state check rather than panicking).
/// Single implementation shared by the OAuth callback handler
/// (fmcp-server) and the authorize-URL parser (fmcp-mcp).
pub fn percent_decode_form(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = |b: u8| -> Option<u8> {
                    match b {
                        b'0'..=b'9' => Some(b - b'0'),
                        b'a'..=b'f' => Some(b - b'a' + 10),
                        b'A'..=b'F' => Some(b - b'A' + 10),
                        _ => None,
                    }
                };
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(hi), Some(lo)) => {
                        out.push((hi << 4) | lo);
                        i += 3;
                    }
                    _ => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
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
            // Transition ranges embedding an IPv4 target are not plain
            // global unicast: a 6to4/NAT64/Teredo translator on the path
            // could reach the embedded (possibly private) IPv4. Reject the
            // whole range regardless of the embedded address (SEC-A2).
            let embedded_v4_range = s[0] == 0x2002 // 6to4 2002::/16
                || (s[0] == 0x0064 && s[1] == 0xff9b) // NAT64 well-known 64:ff9b::/96 (+ local-use 64:ff9b:1::/48)
                || (s[0] == 0x2001 && s[1] == 0x0000) // Teredo 2001::/32
                || (s[0] == 0x2001 && (s[1] & 0xfff0) == 0x0020); // ORCHIDv2 2001:20::/28
            !(embedded_v4_range
                || v6.is_loopback()
                || v6.is_unspecified()
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xff00) == 0xff00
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

    // Edge-table for every special-purpose range in is_global_ip
    // (/ship test gap): boundaries just inside/outside each range.
    #[test]
    fn is_global_ip_range_boundaries() {
        let cases: &[(&str, bool)] = &[
            ("0.0.0.0", false),       // unspecified-ish /0 block head
            ("0.255.255.255", false), // 0/8
            ("1.0.0.0", true),
            ("9.255.255.255", true),
            ("10.0.0.0", false), // RFC1918 /8 low edge
            ("10.255.255.255", false),
            ("11.0.0.0", true),
            ("100.63.255.255", true),   // just below CGNAT 100.64/10
            ("100.64.0.0", false),      // CGNAT low edge
            ("100.127.255.255", false), // CGNAT high edge
            ("100.128.0.0", true),
            ("126.255.255.255", true),
            ("127.0.0.1", false), // loopback /8
            ("128.0.0.0", true),
            ("169.253.255.255", true),
            ("169.254.0.1", false), // link-local low edge
            ("169.254.255.255", false),
            ("169.255.0.0", true),
            ("172.15.255.255", true), // below RFC1918 172.16/12
            ("172.16.0.0", false),
            ("172.31.255.255", false),
            ("172.32.0.0", true),
            ("192.0.0.0", false), // 192.0.0/24 (incl. 192.0.0.170 NAT64 well-known)
            ("192.0.0.255", false),
            ("192.0.1.0", true),
            ("192.0.2.55", false),  // TEST-NET-1
            ("192.88.99.0", false), // 6to4 relay (deprecated)
            ("192.88.100.0", true),
            ("192.167.255.255", true),
            ("192.168.0.0", false),
            ("192.168.255.255", false),
            ("192.169.0.0", true),
            ("198.17.255.255", true),
            ("198.18.0.0", false), // benchmarking /15 low
            ("198.19.255.255", false),
            ("198.20.0.0", true),
            ("198.51.100.7", false), // TEST-NET-2
            ("203.0.113.9", false),  // TEST-NET-3
            ("223.255.255.255", true),
            ("224.0.0.1", false),       // multicast
            ("255.255.255.255", false), // broadcast (in >=224)
            ("::1", false),
            ("::", false),
            ("fe80::1", false),
            ("fe81::1", false),
            ("febf:ffff::1", false), // link-local /10 high edge
            ("fec0::1", true),       // site-local deprecated, NOT in fe80/10
            ("fc00::1", false),      // ULA low
            ("fdff:ffff::1", false), // ULA high
            ("fe00::1", true),
            ("ff02::1", false),     // multicast
            ("2001:db8::1", false), // documentation
            ("2001:db9::1", true),
            ("2606:4700:4700::1111", true),
            ("::ffff:10.0.0.5", false), // v4-mapped private
            ("::ffff:93.184.216.34", true),
        ];
        for (ip, want) in cases {
            let parsed: IpAddr = ip.parse().expect("test ip literal");
            assert_eq!(is_global_ip(parsed), *want, "{ip}");
        }
    }

    #[test]
    fn ip_in_cidrs_prefix_edges() {
        let v4 = |s: &str| s.parse::<IpAddr>().unwrap();
        // /0 matches everything in-family
        assert!(ip_in_cidrs(v4("203.0.113.9"), &[(v4("0.0.0.0"), 0)]));
        // /32 exact only
        assert!(ip_in_cidrs(v4("10.0.0.5"), &[(v4("10.0.0.5"), 32)]));
        assert!(!ip_in_cidrs(v4("10.0.0.6"), &[(v4("10.0.0.5"), 32)]));
        // over-long prefix clamps to full length
        assert!(ip_in_cidrs(v4("10.0.0.5"), &[(v4("10.0.0.5"), 250)]));
        // family mismatch never matches
        assert!(!ip_in_cidrs(v4("10.0.0.5"), &[(v4("::1"), 128)]));
        assert!(!ip_in_cidrs(v4("::1"), &[(v4("10.0.0.0"), 8)]));
        // v6 /128 exact
        assert!(ip_in_cidrs(v4("fd00::1"), &[(v4("fd00::1"), 128)]));
        assert!(!ip_in_cidrs(v4("fd00::2"), &[(v4("fd00::1"), 128)]));
    }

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
