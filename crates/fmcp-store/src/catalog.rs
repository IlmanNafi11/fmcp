//! Built-in MCP catalog: eight upstream templates served by `/api/catalog`.
//!
//! [`CATALOG`] is the static source of truth and the only place an entry
//! lives. It is never inserted into `mcp_servers`: a fresh database has zero
//! servers, and a server appears only after an admin adds one (Catalogs
//! dialog or Create server). `configured` is derived from the slug registry
//! (`endpoint_slugs`), so it reflects "this endpoint is currently taken",
//! not "a seeded row exists".

use fmcp_core::error::FmcpError;
use fmcp_mcp::types::{ApiKeyLocation, AuthMode, Transport};
use serde::Serialize;
use sqlx::SqlitePool;

/// One built-in catalog entry: upstream template + verification stamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CatalogEntry {
    pub slug: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub transport: Transport,
    pub url: Option<&'static str>,
    pub command: Option<&'static str>,
    pub args: &'static [&'static str],
    pub auth_mode: AuthMode,
    /// Card grouping used by the Catalogs dialog pills
    /// (`code | docs | design | issues | search`).
    pub category: &'static str,
    /// Display string for the *implemented* auth mode, never a value; names
    /// the real vendor constraint (e.g. `API key · header CONTEXT7_API_KEY`).
    pub auth_detail: &'static str,
    /// Auth template copied into the record: which header/query carries the
    /// key (api_key entries), `None` for stdio and oauth2 entries.
    pub api_key: Option<ApiKeyTemplate>,
    pub doc_url: &'static str,
    /// RFC3339 instant of the endpoint probe recorded in the design doc;
    /// empty when the entry's OAuth metadata discovery has not been
    /// probe-verified live (see the `CATALOG` probe note).
    pub verified_at: &'static str,
}

impl CatalogEntry {
    /// `Some(stamp)` when probe-verified, `None` when the empty
    /// sentinel marks a never-verified entry — the single conversion
    /// every surface (Seeder records, API views) goes through.
    pub fn verified_at_opt(&self) -> Option<String> {
        (!self.verified_at.is_empty()).then(|| self.verified_at.to_owned())
    }
}

/// Static api-key location/name template (never a value).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ApiKeyTemplate {
    pub location: ApiKeyLocation,
    pub name: &'static str,
}

/// Probe-verified 2026-12-09: canva/notion/github 401, exa 406, context7 400 —
/// all endpoints live. Linear probe-verified 2026-12-16: metadata 200 (with
/// `registration_endpoint`, so automatic DCR works) and `/mcp` 401. Trello is
/// included per design decision but NOT probe-verified: `/v1` is alive (401)
/// while its OAuth metadata discovery returned 503 (`no_healthy_upstream`) at
/// probe time, so authorize may fail at discovery until Atlassian's edge
/// recovers — hence its empty `verified_at`.
pub const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        slug: "canva",
        name: "Canva",
        description: "Design tools: create, edit, and export Canva designs.",
        transport: Transport::StreamableHttp,
        url: Some("https://mcp.canva.com/mcp"),
        command: None,
        args: &[],
        category: "design",
        auth_detail: "OAuth 2.1 · per user",
        auth_mode: AuthMode::OAuth2Code,
        api_key: None,
        doc_url: "https://www.canva.dev/docs/apps/mcp",
        verified_at: "2026-12-09T00:00:00Z",
    },
    CatalogEntry {
        slug: "notion",
        name: "Notion",
        description: "Search, read, and edit Notion pages and databases.",
        transport: Transport::StreamableHttp,
        url: Some("https://mcp.notion.com/mcp"),
        command: None,
        args: &[],
        category: "docs",
        auth_detail: "OAuth 2.1 · per workspace",
        auth_mode: AuthMode::OAuth2Code,
        api_key: None,
        doc_url: "https://developers.notion.com/guides/mcp/get-started-with-mcp",
        verified_at: "2026-12-09T00:00:00Z",
    },
    CatalogEntry {
        slug: "context7",
        name: "Context7",
        description: "Up-to-date library documentation for LLMs. Works without a key.",
        transport: Transport::StreamableHttp,
        url: Some("https://mcp.context7.com/mcp"),
        command: None,
        args: &[],
        category: "docs",
        auth_detail: "API key · header CONTEXT7_API_KEY (upstream key optional)",
        auth_mode: AuthMode::ApiKey,
        api_key: Some(ApiKeyTemplate {
            location: ApiKeyLocation::Header,
            name: "CONTEXT7_API_KEY",
        }),
        doc_url: "https://github.com/upstash/context7",
        verified_at: "2026-12-09T00:00:00Z",
    },
    CatalogEntry {
        slug: "exa",
        name: "Exa",
        description: "Web search and research API.",
        transport: Transport::StreamableHttp,
        url: Some("https://mcp.exa.ai/mcp"),
        command: None,
        args: &[],
        category: "search",
        auth_detail: "API key · query exaApiKey",
        auth_mode: AuthMode::ApiKey,
        api_key: Some(ApiKeyTemplate {
            location: ApiKeyLocation::Query,
            name: "exaApiKey",
        }),
        doc_url: "https://docs.exa.ai/reference/mcp",
        verified_at: "2026-12-09T00:00:00Z",
    },
    CatalogEntry {
        slug: "shadcn",
        name: "Shadcn-UI",
        description: "Browse and install shadcn/ui components (local npx process).",
        transport: Transport::Stdio,
        url: None,
        command: Some("npx"),
        args: &["-y", "shadcn@latest", "mcp"],
        category: "code",
        auth_detail: "None · no login on the default registry",
        auth_mode: AuthMode::None,
        api_key: None,
        doc_url: "https://ui.shadcn.com/docs/mcp",
        verified_at: "2026-12-09T00:00:00Z",
    },
    CatalogEntry {
        slug: "github",
        name: "GitHub",
        description: "Repositories, issues, and pull requests via GitHub MCP.",
        transport: Transport::StreamableHttp,
        url: Some("https://api.githubcopilot.com/mcp/"),
        command: None,
        args: &[],
        category: "code",
        auth_detail: "API key · header Authorization (PAT)",
        auth_mode: AuthMode::ApiKey,
        api_key: Some(ApiKeyTemplate {
            location: ApiKeyLocation::Header,
            name: "Authorization",
        }),
        doc_url: "https://github.com/github/github-mcp-server",
        verified_at: "2026-12-09T00:00:00Z",
    },
    CatalogEntry {
        slug: "linear",
        name: "Linear",
        description: "Issue tracking: search, create, and update Linear issues.",
        transport: Transport::StreamableHttp,
        url: Some("https://mcp.linear.app/mcp"),
        command: None,
        args: &[],
        category: "issues",
        auth_detail: "OAuth 2.1 · DCR, per user",
        auth_mode: AuthMode::OAuth2Code,
        api_key: None,
        doc_url: "https://linear.app/docs/mcp",
        verified_at: "2026-12-16T00:00:00Z",
    },
    CatalogEntry {
        slug: "trello",
        name: "Trello",
        description: "Project boards: manage Trello boards, lists, and cards.",
        transport: Transport::StreamableHttp,
        url: Some("https://mcp.trello.com/v1"),
        command: None,
        args: &[],
        category: "issues",
        auth_detail: "OAuth 2.0 · one workspace",
        auth_mode: AuthMode::OAuth2Code,
        api_key: None,
        doc_url: "https://support.atlassian.com/trello/docs/connect-trello-to-ai-assistants-with-trello-mcp/",
        // Metadata discovery was 503 at probe time (see CATALOG note);
        // no verification stamp is claimed for this entry.
        verified_at: "",
    },
];

/// Read side of the catalog: the static entries joined with the slug
/// registry. No catalog row is ever written to `mcp_servers`.
pub struct CatalogReader {
    slugs: crate::slug_registry::SlugRegistryRepo,
}

impl CatalogReader {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            slugs: crate::slug_registry::SlugRegistryRepo::new(pool),
        }
    }

    /// Every slug currently owned by an MCP server or virtual MCP, read in
    /// one statement (audit N4/N15).
    pub async fn claimed_slugs(&self) -> Result<std::collections::HashSet<String>, FmcpError> {
        self.slugs.claimed_slugs().await
    }

    /// True when any MCP server or virtual MCP currently owns this slug.
    pub async fn slug_configured(&self, slug: &str) -> Result<bool, FmcpError> {
        self.slugs.is_claimed(slug).await
    }
}

/// The catalog's display endpoint line: the URL, or `command args` for
/// STDIO entries that have no remote endpoint.
pub fn endpoint_label(entry: &CatalogEntry) -> String {
    match entry.url {
        Some(url) => url.to_owned(),
        None => {
            let mut line = entry.command.unwrap_or_default().to_owned();
            for arg in entry.args {
                line.push(' ');
                line.push_str(arg);
            }
            line
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use fmcp_core::crypto::Crypto;
    use fmcp_mcp::types::{AuthConfig, McpServerRecord};

    use super::*;

    fn auth_detail_says_implemented_mode(entry: &CatalogEntry) -> bool {
        let detail = entry.auth_detail;
        match entry.auth_mode {
            AuthMode::None => detail.starts_with("None"),
            AuthMode::ApiKey => detail.starts_with("API key"),
            AuthMode::OAuth2ClientCredentials => detail.starts_with("OAuth 2.0"),
            AuthMode::OAuth2Code => detail.starts_with("OAuth 2."),
        }
    }

    #[test]
    fn every_entry_is_complete_and_self_consistent() {
        assert_eq!(CATALOG.len(), 8);
        let mut categories = std::collections::BTreeMap::new();
        for entry in CATALOG {
            assert!(!entry.description.is_empty(), "{} description", entry.slug);
            assert!(
                entry.doc_url.starts_with("https://"),
                "{} doc_url",
                entry.slug
            );
            assert!(
                ["code", "docs", "design", "issues", "search"].contains(&entry.category),
                "{} category {}",
                entry.slug,
                entry.category
            );
            assert!(
                auth_detail_says_implemented_mode(entry),
                "{} auth_detail names a different mode than {:?}",
                entry.slug,
                entry.auth_mode
            );
            *categories.entry(entry.category).or_insert(0) += 1;
            // Endpoint line is never empty: a URL, or `command args`.
            assert!(!endpoint_label(entry).is_empty(), "{} endpoint", entry.slug);
            match entry.transport {
                Transport::Stdio => assert!(entry.url.is_none() && entry.command.is_some()),
                Transport::StreamableHttp | Transport::Sse => {
                    assert!(entry.url.is_some_and(|u| u.starts_with("https://")))
                }
            }
        }
        // Pills in the dialog read these counts.
        assert_eq!(categories["code"], 2, "shadcn, github");
        assert_eq!(categories["docs"], 2, "notion, context7");
        assert_eq!(categories["design"], 1, "canva");
        assert_eq!(categories["issues"], 2, "linear, trello");
        assert_eq!(categories["search"], 1, "exa");
    }

    #[test]
    fn stdio_entry_labels_its_command() {
        let shadcn = CATALOG.iter().find(|e| e.slug == "shadcn").unwrap();
        assert_eq!(endpoint_label(shadcn), "npx -y shadcn@latest mcp");
    }

    #[tokio::test]
    async fn configured_comes_from_the_slug_registry_only() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open(&dir.path().join("test.db"))
            .await
            .unwrap();
        let reader = CatalogReader::new(store.pool().clone());
        // A fresh database has no catalogs configured and no server rows.
        let servers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mcp_servers")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(servers, 0, "a fresh database starts empty");
        for entry in CATALOG {
            assert!(
                !reader.slug_configured(entry.slug).await.unwrap(),
                "{} must not be preconfigured",
                entry.slug
            );
        }

        // Adding one server claims its slug; only that slug flips.
        let repo = crate::McpServersRepo::new(
            store.pool().clone(),
            Arc::new(Crypto::from_raw_key([7u8; 32])),
        );
        let now = crate::now_rfc3339().unwrap();
        repo.insert(&McpServerRecord {
            id: "srv-1".into(),
            slug: "canva".into(),
            name: "Canva".into(),
            transport: Transport::StreamableHttp,
            url: Some("https://mcp.canva.com/mcp".into()),
            command: None,
            args: vec![],
            env: Default::default(),
            auth_mode: AuthMode::OAuth2Code,
            auth_config: AuthConfig::default(),
            enabled: false,
            created_at: now.clone(),
            updated_at: now,
            verified_at: None,
        })
        .await
        .unwrap();
        assert!(reader.slug_configured("canva").await.unwrap());
        assert!(!reader.slug_configured("notion").await.unwrap());
    }
}
