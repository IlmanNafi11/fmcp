//! Configuration: file (`fmcp.toml`) first, then `FMCP_*` environment overrides.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use crate::error::FmcpError;

/// Where the AES-256 secret key comes from.
///
/// `Display` never prints key material; the enum carries a location (or, in
/// tests only, an injected value), never a derived secret in user-facing output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretKeyValue {
    /// Read `FMCP_SECRET_KEY` from the process environment at resolve time.
    Env,
    /// Read base64 key material from this file.
    File(PathBuf),
    /// Test-only constructor value: the raw `FMCP_SECRET_KEY` string, so tests
    /// never need to mutate process-global env. Hidden from public docs.
    #[doc(hidden)]
    EnvWithValue(String),
}

impl std::fmt::Display for SecretKeyValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretKeyValue::Env => write!(f, "env:FMCP_SECRET_KEY"),
            SecretKeyValue::File(path) => write!(f, "file:{}", path.display()),
            SecretKeyValue::EnvWithValue(_) => write!(f, "env:FMCP_SECRET_KEY"),
        }
    }
}

/// A credential string whose `Debug` never prints its value.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The credential value; callers must never log or echo it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretString(<redacted>)")
    }
}

/// Trim and treat an empty string as unset.
fn non_empty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// Optional fields as they appear in `fmcp.toml` (all absent by default).
#[derive(Debug, Default, serde::Deserialize)]
struct ConfigFile {
    http_listen: Option<String>,
    data_dir: Option<PathBuf>,
    public_base_url: Option<String>,
    cookie_secure: Option<bool>,
    secret_key: Option<SecretKeyValueFile>,
    upstream_allow_cidrs: Option<Vec<String>>,
    trusted_hosts: Option<Vec<String>>,
    stdio_runtimes_enabled: Option<bool>,
    stdio_runtime_dir: Option<PathBuf>,
    stdio_fetch_timeout_secs: Option<u64>,
    google_client_id: Option<String>,
    google_client_secret: Option<String>,
    resend_api_key: Option<String>,
    reset_from_email: Option<String>,
}

/// `secret_key` in the file: either a path string or `{ file = "..." }`.
#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
enum SecretKeyValueFile {
    File(PathBuf),
    Tagged { file: PathBuf },
}

/// How many times one [`Config`]'s `trusted_host_allowlist()` ran.
///
/// Test seam only, compiled out of production builds (like `Crypto`'s
/// decrypt counter). Equality ignores the count so the derived `Config`
/// comparison stays about configuration; a clone starts a fresh counter.
#[cfg(any(test, feature = "test-fixtures"))]
#[derive(Debug, Default)]
pub struct AllowlistBuilds(std::sync::atomic::AtomicUsize);

#[cfg(any(test, feature = "test-fixtures"))]
impl AllowlistBuilds {
    /// Calls recorded so far.
    pub fn count(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn bump(&self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(any(test, feature = "test-fixtures"))]
impl Clone for AllowlistBuilds {
    fn clone(&self) -> Self {
        Self(std::sync::atomic::AtomicUsize::new(self.count()))
    }
}

#[cfg(any(test, feature = "test-fixtures"))]
impl PartialEq for AllowlistBuilds {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

#[cfg(any(test, feature = "test-fixtures"))]
impl Eq for AllowlistBuilds {}

/// Fully resolved runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Address the HTTP server binds, default `127.0.0.1:8080`.
    pub http_listen: SocketAddr,
    /// Data directory for the SQLite database and the generated secret key file.
    pub data_dir: PathBuf,
    /// Public base URL used for OAuth callbacks; required for OAuth-capable upstreams.
    pub public_base_url: Option<String>,
    /// Whether session cookies carry the `Secure` attribute. Explicit file/env
    /// values win; otherwise derived from `public_base_url` being `https://`.
    pub cookie_secure: bool,
    /// Secret key source; none means "generate `data_dir/secret.key` on first boot".
    pub secret_key: Option<SecretKeyValue>,
    /// CIDR ranges (network, prefix-len) whose IPs are exempt from the
    /// upstream-URL SSRF rejection of non-global addresses (SEC-01).
    /// Parsed from `upstream_allow_cidrs` / `FMCP_UPSTREAM_ALLOW_CIDRS`.
    /// Scope is process-wide: one list for every upstream (pooled,
    /// per-record, and OAuth clients all share it), so admitting a LAN
    /// CIDR admits it for all dial paths, not per-server. Loopback is
    /// always implicit and cannot be removed.
    pub upstream_allow_cidrs: Vec<(IpAddr, u8)>,
    /// Bare (port-stripped, lowercased) hostnames additionally accepted by
    /// the Host/Origin guards, on top of loopback/listen-IP. The host of
    /// `public_base_url` is always trusted (a TLS proxy passes it through
    /// as `Host`); list extra public names here. Parsed from
    /// `trusted_hosts` / `FMCP_TRUSTED_HOSTS`.
    pub trusted_hosts: Vec<String>,
    /// Whether STDIO commands may be satisfied by downloading a pinned,
    /// checksum-verified runtime into `stdio_runtime_dir` (design D1/D2).
    /// `false` restricts resolution to the command path and the host
    /// `PATH` — an air-gapped operator pre-seeds the cache and turns
    /// downloads off. Cached runtimes are still honored when disabled.
    pub stdio_runtimes_enabled: bool,
    /// Root of the managed-runtime cache; `None` resolves to
    /// `<data_dir>/runtimes`. Single-writer: two `fmcp serve` processes
    /// must not share one directory (design D11).
    pub stdio_runtime_dir: Option<PathBuf>,
    /// Cap on a single runtime download, in seconds. Rejects `0`.
    pub stdio_fetch_timeout_secs: u64,
    /// Google OAuth client id; absent disables Google sign-in.
    pub google_client_id: Option<String>,
    /// Google OAuth client secret; never logged.
    pub google_client_secret: Option<SecretString>,
    /// Resend API key; absent disables reset-email delivery.
    pub resend_api_key: Option<SecretString>,
    /// Sender address for reset emails.
    pub reset_from_email: Option<String>,
    /// Test seam (compiled out of production builds): how often this
    /// config's `trusted_host_allowlist()` ran. The startup builder must be
    /// its only caller; the state test asserts exactly that.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub trusted_host_allowlist_builds: AllowlistBuilds,
}

impl Config {
    /// True when every input needed to build a Google authorize URL and
    /// exchange the code is configured (client id, secret, public base URL).
    pub fn google_signin_enabled(&self) -> bool {
        self.google_client_id.is_some()
            && self.google_client_secret.is_some()
            && non_empty(self.public_base_url.clone()).is_some()
    }

    /// Load configuration: `explicit_path` (or `./fmcp.toml` when it exists) first,
    /// then `FMCP_*` env overrides. See `from_parts` for the override order.
    pub fn load(explicit_path: Option<&Path>) -> Result<Config, FmcpError> {
        // Materialize the real process env into an ordered map so override
        // application matches `from_parts` exactly.
        let env: Vec<(String, String)> = std::env::vars().collect();
        let env_refs: Vec<(&str, &str)> = env
            .iter()
            .filter(|(k, _)| k.starts_with("FMCP_"))
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        Self::from_parts(explicit_path, &env_refs)
    }

    /// Deterministic core of `load`: parse the file (when given), then apply the
    /// provided env entries in order. Only `FMCP_*` keys are meaningful.
    pub fn from_parts(
        explicit_path: Option<&Path>,
        env: &[(&str, &str)],
    ) -> Result<Config, FmcpError> {
        let mut cookie_secure: Option<bool> = None;
        let mut cfg = Config {
            http_listen: "127.0.0.1:8080"
                .parse()
                .expect("static default is a valid socket address"),
            data_dir: PathBuf::from("./data"),
            public_base_url: None,
            cookie_secure: false,
            secret_key: None,
            upstream_allow_cidrs: Vec::new(),
            trusted_hosts: Vec::new(),
            stdio_runtimes_enabled: true,
            stdio_runtime_dir: None,
            stdio_fetch_timeout_secs: 300,
            google_client_id: None,
            google_client_secret: None,
            resend_api_key: None,
            reset_from_email: None,
            #[cfg(any(test, feature = "test-fixtures"))]
            trusted_host_allowlist_builds: AllowlistBuilds::default(),
        };

        let path = explicit_path.map_or_else(|| Path::new("fmcp.toml"), Path::new);
        if path.exists() {
            let raw = std::fs::read_to_string(path)
                .map_err(|e| FmcpError::Config(format!("cannot read {}: {e}", path.display())))?;
            let file: ConfigFile = toml::from_str(&raw)
                .map_err(|e| FmcpError::Config(format!("cannot parse {}: {e}", path.display())))?;
            if let Some(listen) = file.http_listen {
                cfg.http_listen = parse_listen(&listen)?;
            }
            if let Some(dir) = file.data_dir {
                cfg.data_dir = dir;
            }
            cfg.public_base_url = file.public_base_url;
            cookie_secure = file.cookie_secure.or(cookie_secure);
            if let Some(list) = &file.upstream_allow_cidrs {
                cfg.upstream_allow_cidrs = parse_cidrs(list)?;
            }
            if let Some(list) = &file.trusted_hosts {
                cfg.trusted_hosts = parse_trusted_hosts(list);
            }
            cfg.stdio_runtimes_enabled = file.stdio_runtimes_enabled.unwrap_or(true);
            // Trim like the env seam below: a kept-padded path
            // would silently resolve under a wrong directory.
            cfg.stdio_runtime_dir = file
                .stdio_runtime_dir
                .clone()
                .map(|d| PathBuf::from(d.to_string_lossy().trim().to_string()));
            if let Some(dir) = &cfg.stdio_runtime_dir
                && dir.to_str().is_some_and(|s| s.trim().is_empty())
            {
                return Err(FmcpError::Config(
                    "stdio_runtime_dir must not be empty".into(),
                ));
            }
            if let Some(secs) = file.stdio_fetch_timeout_secs {
                cfg.stdio_fetch_timeout_secs = parse_positive_secs(secs)?;
            }
            cfg.google_client_id = non_empty(file.google_client_id);
            cfg.google_client_secret = non_empty(file.google_client_secret).map(SecretString::new);
            cfg.resend_api_key = non_empty(file.resend_api_key).map(SecretString::new);
            cfg.reset_from_email = non_empty(file.reset_from_email);
            if let Some(sk) = file.secret_key {
                let file_path = match sk {
                    SecretKeyValueFile::File(p) => p,
                    SecretKeyValueFile::Tagged { file } => file,
                };
                cfg.secret_key = Some(SecretKeyValue::File(file_path));
            }
        }

        for (key, value) in env {
            match *key {
                "FMCP_HTTP_LISTEN" => cfg.http_listen = parse_listen(value)?,
                "FMCP_DATA_DIR" => cfg.data_dir = PathBuf::from(value),
                "FMCP_PUBLIC_BASE_URL" => cfg.public_base_url = Some(value.to_string()),
                "FMCP_SECRET_KEY" => {
                    cfg.secret_key = Some(SecretKeyValue::EnvWithValue(value.to_string()))
                }
                "FMCP_COOKIE_SECURE" => {
                    cookie_secure = Some(parse_bool(value)?);
                }
                "FMCP_UPSTREAM_ALLOW_CIDRS" => {
                    cfg.upstream_allow_cidrs =
                        parse_cidrs(&value.split(',').map(str::trim).collect::<Vec<_>>())?;
                }
                "FMCP_TRUSTED_HOSTS" => {
                    cfg.trusted_hosts =
                        parse_trusted_hosts(&value.split(',').map(str::trim).collect::<Vec<_>>());
                }
                "FMCP_STDIO_RUNTIMES_ENABLED" => cfg.stdio_runtimes_enabled = parse_bool(value)?,
                "FMCP_STDIO_RUNTIME_DIR" => {
                    if value.trim().is_empty() {
                        return Err(FmcpError::Config(
                            "FMCP_STDIO_RUNTIME_DIR must not be empty".into(),
                        ));
                    }
                    cfg.stdio_runtime_dir = Some(PathBuf::from(value.trim()));
                }
                "FMCP_STDIO_FETCH_TIMEOUT_SECS" => {
                    cfg.stdio_fetch_timeout_secs = parse_secs_str(value)?;
                }
                "FMCP_GOOGLE_CLIENT_ID" => {
                    cfg.google_client_id = non_empty(Some(value.to_string()))
                }
                "FMCP_GOOGLE_CLIENT_SECRET" => {
                    cfg.google_client_secret =
                        non_empty(Some(value.to_string())).map(SecretString::new)
                }
                "FMCP_RESEND_API_KEY" => {
                    cfg.resend_api_key = non_empty(Some(value.to_string())).map(SecretString::new)
                }
                "FMCP_RESET_FROM_EMAIL" => {
                    cfg.reset_from_email = non_empty(Some(value.to_string()))
                }
                _ => {}
            }
        }

        // SEC-05: secure by default. Only a plain-http loopback
        // public_base_url (local dev) defaults to insecure; no URL at
        // all (container/loopback or TLS-terminating proxy) leans secure.
        cfg.cookie_secure = cookie_secure.unwrap_or_else(|| {
            !matches!(
                &cfg.public_base_url,
                Some(u) if url_is_loopback_http(u)
            )
        });
        Ok(cfg)
    }

    /// Bare hosts the Host/Origin guards accept beyond loopback/listen-IP:
    /// the explicitly trusted hosts plus the `public_base_url` host. The
    /// public-base host is trusted automatically because the recommended
    /// TLS-terminating proxy forwards it as the request `Host` — without
    /// this, proxied deployments would 403 on every request.
    pub fn trusted_host_allowlist(&self) -> Vec<String> {
        #[cfg(any(test, feature = "test-fixtures"))]
        self.trusted_host_allowlist_builds.bump();
        let mut out = self.trusted_hosts.clone();
        if let Some(host) = self
            .public_base_url
            .as_deref()
            .and_then(crate::net::host_of_url)
            && !out.contains(&host)
        {
            out.push(host);
        }
        out
    }
}

/// Normalize configured trusted hosts to bare form (`bare_host`:
/// port-stripped, lowercased) so guard comparisons are exact string
/// equality on the same normalization the request side applies.
fn parse_trusted_hosts(list: &[impl AsRef<str>]) -> Vec<String> {
    let mut out = Vec::new();
    for entry in list {
        let bare = crate::net::bare_host(entry.as_ref().trim());
        if !bare.is_empty() && !out.contains(&bare) {
            out.push(bare);
        }
    }
    out
}
fn parse_listen(value: &str) -> Result<SocketAddr, FmcpError> {
    value
        .parse::<SocketAddr>()
        .map_err(|e| FmcpError::Config(format!("invalid http_listen {value:?}: {e}")))
}

fn parse_bool(value: &str) -> Result<bool, FmcpError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => Err(FmcpError::Config(format!(
            "invalid boolean value {value:?} (expected true/false, 1/0, or yes/no)"
        ))),
    }
}

/// Upper bound for a single runtime download: an absurd value would
/// overflow the fetcher's deadline arithmetic and pin a supervisor.
pub const MAX_STDIO_FETCH_TIMEOUT_SECS: u64 = 3600;

/// A fetch timeout of zero would fail every download instantly; the file
/// and env paths share this rejection (and the upper bound) so both
/// paths fail the same way.
fn parse_positive_secs(secs: u64) -> Result<u64, FmcpError> {
    if secs == 0 {
        return Err(FmcpError::Config(
            "stdio_fetch_timeout_secs must be greater than 0".into(),
        ));
    }
    if secs > MAX_STDIO_FETCH_TIMEOUT_SECS {
        return Err(FmcpError::Config(format!(
            "stdio_fetch_timeout_secs must be at most {MAX_STDIO_FETCH_TIMEOUT_SECS}"
        )));
    }
    Ok(secs)
}

fn parse_secs_str(value: &str) -> Result<u64, FmcpError> {
    let secs = value.trim().parse::<u64>().map_err(|e| {
        FmcpError::Config(format!("invalid stdio_fetch_timeout_secs {value:?}: {e}"))
    })?;
    parse_positive_secs(secs)
}

/// Parse `a.b.c.d/prefix` (v4) or `ipv6/prefix` entries (SEC-01 allowlist).
pub fn parse_cidrs(list: &[impl AsRef<str>]) -> Result<Vec<(IpAddr, u8)>, FmcpError> {
    let mut out = Vec::new();
    for entry in list {
        let entry = entry.as_ref().trim();
        if entry.is_empty() {
            continue;
        }
        let (ip_str, prefix_str) = entry.split_once('/').ok_or_else(|| {
            FmcpError::Config(format!(
                "invalid upstream_allow_cidrs entry {entry:?}: expected CIDR ip/prefix"
            ))
        })?;
        let ip: IpAddr = ip_str.trim().parse().map_err(|e| {
            FmcpError::Config(format!("invalid upstream_allow_cidrs entry {entry:?}: {e}"))
        })?;
        let prefix: u8 = prefix_str.trim().parse().map_err(|e| {
            FmcpError::Config(format!("invalid upstream_allow_cidrs entry {entry:?}: {e}"))
        })?;
        let max = if ip.is_ipv4() { 32 } else { 128 };
        if prefix > max {
            return Err(FmcpError::Config(format!(
                "invalid upstream_allow_cidrs entry {entry:?}: prefix > {max}"
            )));
        }
        out.push((ip, prefix));
    }
    Ok(out)
}

/// True for plain-`http://` loopback URLs (`localhost`, `127.0.0.0/8`, `::1`).
fn url_is_loopback_http(url: &str) -> bool {
    crate::net::url_scheme_is_http(url) && crate::net::is_loopback_host_of(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdio_runtime_defaults_and_overrides() {
        let cfg = Config::from_parts(None, &[]).unwrap();
        assert!(cfg.stdio_runtimes_enabled);
        assert_eq!(cfg.stdio_runtime_dir, None);
        assert_eq!(cfg.stdio_fetch_timeout_secs, 300);

        let env = [
            ("FMCP_STDIO_RUNTIMES_ENABLED", "false"),
            ("FMCP_STDIO_RUNTIME_DIR", "/srv/rt"),
            ("FMCP_STDIO_FETCH_TIMEOUT_SECS", "45"),
        ];
        let cfg = Config::from_parts(None, &env).unwrap();
        assert!(!cfg.stdio_runtimes_enabled);
        assert_eq!(
            cfg.stdio_runtime_dir.as_deref(),
            Some(std::path::Path::new("/srv/rt"))
        );
        assert_eq!(cfg.stdio_fetch_timeout_secs, 45);

        assert!(
            Config::from_parts(None, &[("FMCP_STDIO_RUNTIMES_ENABLED", "maybe")]).is_err(),
            "a bad bool is a config error, not a silent default"
        );
        assert!(
            Config::from_parts(None, &[("FMCP_STDIO_FETCH_TIMEOUT_SECS", "0")]).is_err(),
            "a zero fetch timeout would make every download fail instantly"
        );
        assert!(
            Config::from_parts(None, &[("FMCP_STDIO_FETCH_TIMEOUT_SECS", "abc")]).is_err(),
            "a non-numeric fetch timeout is a config error"
        );
        assert!(
            Config::from_parts(None, &[("FMCP_STDIO_RUNTIME_DIR", "")]).is_err(),
            "an empty runtime dir must not silently resolve against cwd"
        );
        assert!(
            Config::from_parts(None, &[("FMCP_STDIO_RUNTIME_DIR", "  ")]).is_err(),
            "a whitespace runtime dir is empty"
        );
        // Padded valid value: surrounding whitespace is trimmed, not
        // kept (a kept-padded path would silently resolve under a
        // wrong directory). Removing `.trim()` turns this red.
        assert_eq!(
            Config::from_parts(None, &[("FMCP_STDIO_RUNTIME_DIR", "  /srv/rt  ")])
                .unwrap()
                .stdio_runtime_dir
                .as_deref(),
            Some(std::path::Path::new("/srv/rt")),
            "padded runtime dir must be stored trimmed"
        );
        assert!(
            Config::from_parts(None, &[("FMCP_STDIO_FETCH_TIMEOUT_SECS", "3601")]).is_err(),
            "a fetch timeout over the 3600 ceiling is a config error"
        );
        assert_eq!(
            Config::from_parts(None, &[("FMCP_STDIO_FETCH_TIMEOUT_SECS", "3600")])
                .unwrap()
                .stdio_fetch_timeout_secs,
            3600,
            "3600 is the accepted ceiling"
        );
    }

    #[test]
    fn stdio_runtime_keys_from_file_and_zero_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fmcp.toml");
        std::fs::write(
            &path,
            "stdio_runtimes_enabled = false\nstdio_runtime_dir = \"/srv/rt-file\"\nstdio_fetch_timeout_secs = 60\n",
        )
        .unwrap();
        let cfg = Config::from_parts(Some(&path), &[]).unwrap();
        assert!(!cfg.stdio_runtimes_enabled);
        assert_eq!(
            cfg.stdio_runtime_dir.as_deref(),
            Some(std::path::Path::new("/srv/rt-file"))
        );
        assert_eq!(cfg.stdio_fetch_timeout_secs, 60);

        std::fs::write(&path, "stdio_fetch_timeout_secs = 0\n").unwrap();
        assert!(
            Config::from_parts(Some(&path), &[]).is_err(),
            "file zero timeout rejected like env zero"
        );
        std::fs::write(&path, "stdio_runtime_dir = \"\"\n").unwrap();
        assert!(
            Config::from_parts(Some(&path), &[]).is_err(),
            "file empty runtime dir rejected like env empty"
        );
        // Padded valid value from file: trimmed like the env seam.
        // Storing the padded form would resolve under a wrong
        // directory — removing `.trim()` turns this red.
        std::fs::write(&path, "stdio_runtime_dir = \"  /srv/rt-file  \"\n").unwrap();
        assert_eq!(
            Config::from_parts(Some(&path), &[])
                .unwrap()
                .stdio_runtime_dir
                .as_deref(),
            Some(std::path::Path::new("/srv/rt-file")),
            "padded file runtime dir must be stored trimmed"
        );
        std::fs::write(&path, "stdio_fetch_timeout_secs = 3601\n").unwrap();
        assert!(
            Config::from_parts(Some(&path), &[]).is_err(),
            "file timeout over the ceiling rejected like env"
        );
    }
    #[test]
    fn auth_keys_parse_from_env_and_file_and_secrets_redact() {
        let env = [
            ("FMCP_GOOGLE_CLIENT_ID", "cid"),
            ("FMCP_GOOGLE_CLIENT_SECRET", "gsecret-xyz"),
            ("FMCP_PUBLIC_BASE_URL", "https://fmcp.example.com"),
            ("FMCP_RESEND_API_KEY", "re_secret-key-123"),
            ("FMCP_RESET_FROM_EMAIL", " no-reply@fmcp.example.com "),
        ];
        let cfg = Config::from_parts(None, &env).unwrap();
        assert!(cfg.google_signin_enabled());
        assert_eq!(cfg.google_client_id.as_deref(), Some("cid"));
        assert_eq!(
            cfg.google_client_secret.as_ref().unwrap().expose(),
            "gsecret-xyz"
        );
        assert_eq!(
            cfg.resend_api_key.as_ref().unwrap().expose(),
            "re_secret-key-123"
        );
        assert_eq!(
            cfg.reset_from_email.as_deref(),
            Some("no-reply@fmcp.example.com")
        );
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("gsecret-xyz"), "client secret leaked: {dbg}");
        assert!(
            !dbg.contains("re_secret-key-123"),
            "resend key leaked: {dbg}"
        );

        // Missing any Google input disables sign-in; blank values count as unset.
        let partial = Config::from_parts(
            None,
            &[
                ("FMCP_GOOGLE_CLIENT_ID", "cid"),
                ("FMCP_GOOGLE_CLIENT_SECRET", "  "),
                ("FMCP_PUBLIC_BASE_URL", "https://fmcp.example.com"),
            ],
        )
        .unwrap();
        assert!(partial.google_client_secret.is_none());
        assert!(!partial.google_signin_enabled());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fmcp.toml");
        std::fs::write(
            &path,
            "google_client_id = \"cid\"\ngoogle_client_secret = \"sec\"\npublic_base_url = \"https://x.example\"\nresend_api_key = \"re_k\"\nreset_from_email = \"a@x.example\"\n",
        )
        .unwrap();
        let file_cfg = Config::from_parts(Some(&path), &[]).unwrap();
        assert!(file_cfg.google_signin_enabled());
        assert_eq!(file_cfg.resend_api_key.as_ref().unwrap().expose(), "re_k");
        assert_eq!(file_cfg.reset_from_email.as_deref(), Some("a@x.example"));
    }

    #[test]
    fn cookie_secure_defaults_from_public_base_url() {
        let https =
            Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "https://mcp.example.com")])
                .unwrap();
        assert!(https.cookie_secure);
        let http =
            Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "http://localhost:8080")]).unwrap();
        assert!(!http.cookie_secure);
        let none = Config::from_parts(None, &[]).unwrap();
        assert!(
            none.cookie_secure,
            "SEC-05: no public_base_url defaults secure"
        );
        // Scheme case must not downgrade the default: `HTTPS://` is https.
        let upper =
            Config::from_parts(None, &[("FMCP_PUBLIC_BASE_URL", "HTTPS://mcp.example.com")])
                .unwrap();
        assert!(upper.cookie_secure, "uppercase https scheme must be secure");
    }

    #[test]
    fn cookie_secure_explicit_file_overrides_https_and_env_overrides_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fmcp.toml");
        std::fs::write(
            &path,
            "public_base_url = \"https://mcp.example.com\"\ncookie_secure = false\n",
        )
        .unwrap();
        let cfg = Config::from_parts(Some(&path), &[]).unwrap();
        assert!(!cfg.cookie_secure, "explicit false must beat https default");
        let cfg = Config::from_parts(Some(&path), &[("FMCP_COOKIE_SECURE", "true")]).unwrap();
        assert!(cfg.cookie_secure, "env must override file");
        let cfg = Config::from_parts(None, &[("FMCP_COOKIE_SECURE", "1")]).unwrap();
        assert!(cfg.cookie_secure);
        let cfg = Config::from_parts(None, &[("FMCP_COOKIE_SECURE", "yes")]).unwrap();
        assert!(cfg.cookie_secure);
        let cfg = Config::from_parts(
            None,
            &[
                ("FMCP_PUBLIC_BASE_URL", "https://mcp.example.com"),
                ("FMCP_COOKIE_SECURE", "false"),
            ],
        )
        .unwrap();
        assert!(!cfg.cookie_secure);
        assert!(Config::from_parts(None, &[("FMCP_COOKIE_SECURE", "bogus")]).is_err());
    }
    #[test]
    fn default_listen_is_valid() {
        let cfg = Config::from_parts(None, &[]).unwrap();
        assert_eq!(cfg.http_listen.to_string(), "127.0.0.1:8080");
    }

    #[test]
    fn secret_key_display_does_not_leak_value() {
        let sk = SecretKeyValue::EnvWithValue("supersecret".into());
        assert!(!sk.to_string().contains("supersecret"));
    }

    #[test]
    fn trusted_hosts_parse_and_allowlist_includes_public_base_host() {
        // Env: comma-separated, normalized to bare host (port stripped,
        // lowercased); public_base_url host rides along automatically.
        let cfg = Config::from_parts(
            None,
            &[
                ("FMCP_PUBLIC_BASE_URL", "https://mcp.example.com:8443"),
                ("FMCP_TRUSTED_HOSTS", "Alt.Example.com:443, mcp.example.com"),
            ],
        )
        .unwrap();
        let allow = cfg.trusted_host_allowlist();
        assert!(allow.contains(&"alt.example.com".to_string()), "{allow:?}");
        assert!(
            allow.contains(&"mcp.example.com".to_string()),
            "public_base_url host trusted exactly once: {allow:?}"
        );
        assert_eq!(
            allow
                .iter()
                .filter(|h| h.as_str() == "mcp.example.com")
                .count(),
            1
        );

        // File form wins the same way env does.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fmcp.toml");
        std::fs::write(&path, "trusted_hosts = [\"Files.Example.com\"]\n").unwrap();
        let file_cfg = Config::from_parts(Some(&path), &[]).unwrap();
        assert_eq!(
            file_cfg.trusted_host_allowlist(),
            vec!["files.example.com".to_string()]
        );

        // Nothing configured -> empty allowlist (loopback/listen-IP only).
        let bare = Config::from_parts(None, &[]).unwrap();
        assert!(bare.trusted_host_allowlist().is_empty());
    }

    #[test]
    fn upstream_allow_cidrs_parse_and_validate() {
        let cfg = Config::from_parts(
            None,
            &[("FMCP_UPSTREAM_ALLOW_CIDRS", "10.0.0.0/8, 192.168.0.0/16")],
        )
        .unwrap();
        assert_eq!(cfg.upstream_allow_cidrs.len(), 2);
        assert!(Config::from_parts(None, &[("FMCP_UPSTREAM_ALLOW_CIDRS", "10.0.0.0")]).is_err());
        assert!(Config::from_parts(None, &[("FMCP_UPSTREAM_ALLOW_CIDRS", "10.0.0.0/33")]).is_err());
        assert!(Config::from_parts(None, &[("FMCP_UPSTREAM_ALLOW_CIDRS", "bogus/8")]).is_err());
    }
}
