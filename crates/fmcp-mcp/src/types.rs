//! Domain types for upstream MCP registry. Wire spellings are stable (T12 REST
//! + T8 store columns depend on them).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    StreamableHttp,
    Sse,
    Stdio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthMode {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "api_key")]
    ApiKey,
    #[serde(rename = "oauth2_client_credentials")]
    OAuth2ClientCredentials,
    #[serde(rename = "oauth2_code")]
    OAuth2Code,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiKeyLocation {
    Header,
    Query,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKeyAuth {
    pub location: ApiKeyLocation,
    pub name: String,
    pub value: String,
}

impl std::fmt::Debug for ApiKeyAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiKeyAuth")
            .field("location", &self.location)
            .field("name", &self.name)
            .field("value", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OAuth2Auth {
    #[serde(default)]
    pub client_id: String,
    pub client_secret: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    pub authorize_url: Option<String>,
    pub token_url: Option<String>,
}

impl std::fmt::Debug for OAuth2Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuth2Auth")
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("scopes", &self.scopes)
            .field("authorize_url", &self.authorize_url)
            .field("token_url", &self.token_url)
            .finish()
    }
}

/// Encrypted at rest (T8). `value`/`client_secret` must never reach responses.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AuthConfig {
    pub api_key: Option<ApiKeyAuth>,
    pub oauth2: Option<OAuth2Auth>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

impl std::fmt::Debug for AuthConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: BTreeMap<&String, &str> =
            self.headers.keys().map(|k| (k, "[REDACTED]")).collect();
        f.debug_struct("AuthConfig")
            .field("api_key", &self.api_key)
            .field("oauth2", &self.oauth2)
            .field("headers", &headers)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerRecord {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub transport: Transport,
    pub url: Option<String>,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub auth_mode: AuthMode,
    #[serde(default)]
    pub auth_config: AuthConfig,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
    pub verified_at: Option<String>,
}

impl std::fmt::Debug for McpServerRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: BTreeMap<&String, &str> = self.env.keys().map(|k| (k, "[REDACTED]")).collect();
        f.debug_struct("McpServerRecord")
            .field("id", &self.id)
            .field("slug", &self.slug)
            .field("name", &self.name)
            .field("transport", &self.transport)
            .field("url", &self.url)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("env", &env)
            .field("auth_mode", &self.auth_mode)
            .field("auth_config", &self.auth_config)
            .field("enabled", &self.enabled)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .field("verified_at", &self.verified_at)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ServerStatus {
    Disabled,
    Connecting,
    Connected { tools: usize, since: String },
    Reconnecting { attempt: u32, last_error: String },
    NeedsReauth,
    Failed { last_error: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub input_schema: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSnapshot {
    pub server_id: String,
    pub tools: Vec<ToolDef>,
    pub fetched_at: String,
    pub stale: bool,
}

/// Secret-free account identity under one MCP server (ADR-013). The
/// runtime keys supervisors, snapshots, sessions and credentials by `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: String,
    pub server_id: String,
    pub name: String,
    pub handle: String,
    pub is_primary: bool,
    pub enabled: bool,
}

/// Decrypted per-account credentials (auth config + stdio env). Never
/// serialized or logged.
#[derive(Default, Clone)]
pub struct AccountSecrets {
    pub auth_config: AuthConfig,
    pub env: BTreeMap<String, String>,
}

impl std::fmt::Debug for AccountSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountSecrets")
            .field("auth_config", &self.auth_config)
            .field("env_keys", &self.env.keys().collect::<Vec<&String>>())
            .finish()
    }
}

/// OAuth tokens for one upstream server (encrypted at rest by `fmcp-store`).
/// Carries secrets — never serialize to clients.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCredentials {
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// RFC3339 instant after which the access token must be refreshed.
    pub expires_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_type: Option<String>,
}

impl std::fmt::Debug for StoredCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredCredentials")
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .field("token_type", &self.token_type)
            .finish()
    }
}

impl StoredCredentials {
    /// True when `expires_at` is at or before `now_rfc3339` (both normalized
    /// UTC RFC3339, so lexicographic order is chronological).
    pub fn is_expired(&self, now_rfc3339: &str) -> bool {
        self.expires_at.as_str() <= now_rfc3339
    }
}

/// `[a-z0-9-]{1,40}` — no leading/trailing/double hyphen.
pub fn is_valid_slug(slug: &str) -> bool {
    (1..=40).contains(&slug.len())
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod t20_slug_tests {
    use super::is_valid_slug;

    #[test]
    fn valid_and_invalid_slugs() {
        assert!(is_valid_slug("writing"));
        assert!(is_valid_slug("a"));
        assert!(is_valid_slug("srv-1"));
        assert!(!is_valid_slug(""));
        assert!(!is_valid_slug("-a"));
        assert!(!is_valid_slug("a-"));
        assert!(!is_valid_slug("a--b"));
        assert!(!is_valid_slug("UPPER"));
        assert!(!is_valid_slug("a_b"));
        assert!(!is_valid_slug("a/b"));
        assert!(!is_valid_slug(&"a".repeat(41)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_serde_roundtrip() {
        for (t, wire) in [
            (Transport::StreamableHttp, "\"streamable_http\""),
            (Transport::Sse, "\"sse\""),
            (Transport::Stdio, "\"stdio\""),
        ] {
            assert_eq!(serde_json::to_string(&t).unwrap(), wire);
            assert_eq!(serde_json::from_str::<Transport>(wire).unwrap(), t);
        }
    }

    #[test]
    fn auth_mode_serde_roundtrip() {
        for (m, wire) in [
            (AuthMode::None, "\"none\""),
            (AuthMode::ApiKey, "\"api_key\""),
            (
                AuthMode::OAuth2ClientCredentials,
                "\"oauth2_client_credentials\"",
            ),
            (AuthMode::OAuth2Code, "\"oauth2_code\""),
        ] {
            assert_eq!(serde_json::to_string(&m).unwrap(), wire);
            assert_eq!(serde_json::from_str::<AuthMode>(wire).unwrap(), m);
        }
    }

    #[test]
    fn api_key_location_serde_roundtrip() {
        for (l, wire) in [
            (ApiKeyLocation::Header, "\"header\""),
            (ApiKeyLocation::Query, "\"query\""),
        ] {
            assert_eq!(serde_json::to_string(&l).unwrap(), wire);
            assert_eq!(serde_json::from_str::<ApiKeyLocation>(wire).unwrap(), l);
        }
    }

    #[test]
    fn slug_validation_accepts_valid() {
        for s in [
            "a",
            "github",
            "mcp-server-1",
            "a".repeat(40).as_str(),
            "0abc",
        ] {
            assert!(is_valid_slug(s), "expected valid: {s}");
        }
    }

    #[test]
    fn slug_validation_rejects_invalid() {
        for s in [
            "",
            "-leading",
            "trailing-",
            "double--hyphen",
            "Upper",
            "under_score",
            "dot.name",
            "white space",
            "a".repeat(41).as_str(),
        ] {
            assert!(!is_valid_slug(s), "expected invalid: {s:?}");
        }
    }

    #[test]
    fn record_serde_roundtrip() {
        let rec = McpServerRecord {
            id: "1".into(),
            slug: "echo".into(),
            name: "Echo".into(),
            transport: Transport::StreamableHttp,
            url: Some("http://127.0.0.1:9/mcp".into()),
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            auth_mode: AuthMode::ApiKey,
            auth_config: AuthConfig {
                api_key: Some(ApiKeyAuth {
                    location: ApiKeyLocation::Header,
                    name: "X-Api-Key".into(),
                    value: "sk-test".into(),
                }),
                oauth2: None,
                headers: BTreeMap::from([("X-Trace".into(), "1".into())]),
            },
            enabled: true,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        };
        let json = serde_json::to_string(&rec).unwrap();
        let back: McpServerRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(back, rec);
    }

    #[test]
    fn server_status_serde_roundtrip() {
        for s in [
            ServerStatus::Disabled,
            ServerStatus::Connecting,
            ServerStatus::Connected {
                tools: 3,
                since: "2026-12-09T00:00:00Z".into(),
            },
            ServerStatus::Reconnecting {
                attempt: 2,
                last_error: "down".into(),
            },
            ServerStatus::NeedsReauth,
            ServerStatus::Failed {
                last_error: "boom".into(),
            },
        ] {
            let json = serde_json::to_string(&s).unwrap();
            assert_eq!(serde_json::from_str::<ServerStatus>(&json).unwrap(), s);
            assert!(json.contains("\"status\""), "tagged: {json}");
        }
    }

    #[test]
    fn tool_snapshot_serde_roundtrip() {
        let snap = ToolSnapshot {
            server_id: "1".into(),
            tools: vec![ToolDef {
                name: "echo".into(),
                title: Some("Echo".into()),
                description: None,
                input_schema: serde_json::json!({"type": "object"}),
            }],
            fetched_at: "2026-12-09T00:00:00Z".into(),
            stale: true,
        };
        let json = serde_json::to_string(&snap).unwrap();
        assert_eq!(serde_json::from_str::<ToolSnapshot>(&json).unwrap(), snap);
    }
}

#[cfg(test)]
mod debug_redaction_tests {
    use super::*;

    #[test]
    fn secret_debugs_are_redacted() {
        let rec = McpServerRecord {
            id: "1".into(),
            slug: "s".into(),
            name: "S".into(),
            transport: Transport::Stdio,
            url: None,
            command: Some("cmd".into()),
            args: vec![],
            env: BTreeMap::from([("KEY".into(), "env-secret-value".into())]),
            auth_mode: AuthMode::ApiKey,
            auth_config: AuthConfig {
                api_key: Some(ApiKeyAuth {
                    location: ApiKeyLocation::Header,
                    name: "X-Key".into(),
                    value: "apikey-secret-value".into(),
                }),
                oauth2: Some(OAuth2Auth {
                    client_id: "cid".into(),
                    client_secret: Some("cs-secret-value".into()),
                    scopes: vec![],
                    authorize_url: None,
                    token_url: None,
                }),
                headers: BTreeMap::from([("X-H".into(), "header-secret-value".into())]),
            },
            enabled: true,
            created_at: "t".into(),
            updated_at: "t".into(),
            verified_at: None,
        };
        let rendered = format!("{rec:?}");
        for secret in [
            "env-secret-value",
            "apikey-secret-value",
            "cs-secret-value",
            "header-secret-value",
        ] {
            assert!(!rendered.contains(secret), "leaked {secret}: {rendered}");
        }
        assert!(rendered.contains("[REDACTED]"), "{rendered}");

        let creds = StoredCredentials {
            client_id: "cid".into(),
            client_secret: Some("cs2-secret".into()),
            access_token: "access-secret".into(),
            refresh_token: Some("refresh-secret".into()),
            expires_at: "2999-01-01T00:00:00Z".into(),
            scope: None,
            token_type: Some("Bearer".into()),
        };
        let rendered = format!("{creds:?}");
        for secret in ["cs2-secret", "access-secret", "refresh-secret"] {
            assert!(!rendered.contains(secret), "leaked {secret}: {rendered}");
        }
    }
}
