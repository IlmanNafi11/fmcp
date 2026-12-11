//! Configuration: file (`fmcp.toml`) first, then `FMCP_*` environment overrides.

use std::net::SocketAddr;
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

/// Optional fields as they appear in `fmcp.toml` (all absent by default).
#[derive(Debug, Default, serde::Deserialize)]
struct ConfigFile {
    http_listen: Option<String>,
    data_dir: Option<PathBuf>,
    public_base_url: Option<String>,
    secret_key: Option<SecretKeyValueFile>,
    cookie_secure: Option<bool>,
}

/// `secret_key` in the file: either a path string or `{ file = "..." }`.
#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
enum SecretKeyValueFile {
    File(PathBuf),
    Tagged { file: PathBuf },
}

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
}

impl Config {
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
                _ => {}
            }
        }

        cfg.cookie_secure = cookie_secure.unwrap_or_else(|| {
            cfg.public_base_url.as_deref().is_some_and(|u| {
                u.get(..8)
                    .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
            })
        });
        Ok(cfg)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!none.cookie_secure);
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
}
