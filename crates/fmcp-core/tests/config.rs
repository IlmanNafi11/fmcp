//! Config loading: `fmcp.toml` file first, then `FMCP_*` env overrides.

use std::path::Path;

use base64::Engine as _;
use fmcp_core::config::{Config, SecretKeyValue};
use fmcp_core::error::FmcpError;

#[test]
fn env_overrides_file() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("fmcp.toml");
    std::fs::write(&cfg_path, "http_listen = \"127.0.0.1:9000\"\n").unwrap();
    // Config::from_parts accepts an env map so tests stay deterministic;
    // Config::load calls from_parts with the real process env.
    let cfg = Config::from_parts(
        Some(&cfg_path),
        &[
            ("FMCP_HTTP_LISTEN", "0.0.0.0:1234"),
            ("FMCP_DATA_DIR", dir.path().join("d").to_str().unwrap()),
        ],
    )
    .unwrap();
    assert_eq!(cfg.http_listen.to_string(), "0.0.0.0:1234");
    assert_eq!(cfg.data_dir, dir.path().join("d"));
}

#[test]
fn defaults_apply_without_file_or_env() {
    let cfg = Config::from_parts(None, &[]).unwrap();
    assert_eq!(cfg.http_listen.to_string(), "127.0.0.1:8080");
    assert_eq!(cfg.data_dir, Path::new("./data"));
    assert_eq!(cfg.public_base_url, None);
    assert_eq!(cfg.secret_key, None);
}

#[test]
fn toml_parse_error_is_config_error() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("fmcp.toml");
    std::fs::write(&cfg_path, "http_listen = ///").unwrap();
    let err = Config::from_parts(Some(&cfg_path), &[]).unwrap_err();
    assert!(matches!(err, FmcpError::Config(_)));
}

#[test]
fn env_sets_secret_key_and_base_url() {
    let b64 = base64::engine::general_purpose::STANDARD.encode([9u8; 32]);
    let cfg = Config::from_parts(
        None,
        &[
            ("FMCP_SECRET_KEY", b64.as_str()),
            ("FMCP_PUBLIC_BASE_URL", "https://mcp.example.com"),
        ],
    )
    .unwrap();
    match cfg.secret_key {
        Some(SecretKeyValue::EnvWithValue(v)) => assert_eq!(v, b64),
        other => panic!("expected env secret key, got {other:?}"),
    }
    assert_eq!(
        cfg.public_base_url.as_deref(),
        Some("https://mcp.example.com")
    );
}

#[test]
fn env_listen_parse_failure_is_config_error() {
    let err = Config::from_parts(None, &[("FMCP_HTTP_LISTEN", "not-an-addr")]).unwrap_err();
    assert!(matches!(err, FmcpError::Config(_)));
}
