//! Built-in MCP catalog (T13): eight pre-seeded upstream templates.
//!
//! [`CATALOG`] is the static source of truth; [`CatalogSeeder::seed_catalog`]
//! inserts every entry that is **absent** from `mcp_servers` (by slug) as a
//! disabled record, carrying the transport/auth template and the `verified_at`
//! stamp from the design probe (2026-12-09). Entries that already exist are
//! never touched — an admin may have renamed, wired, or enabled them.

use std::sync::Arc;

use fmcp_core::crypto::Crypto;
use fmcp_core::error::FmcpError;
use fmcp_mcp::types::{
    ApiKeyAuth, ApiKeyLocation, AuthConfig, AuthMode, McpServerRecord, Transport,
};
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
        auth_mode: AuthMode::OAuth2Code,
        api_key: None,
        doc_url: "https://support.atlassian.com/trello/docs/connect-trello-to-ai-assistants-with-trello-mcp/",
        // Metadata discovery was 503 at probe time (see CATALOG note);
        // no verification stamp is claimed for this entry.
        verified_at: "",
    },
];

/// Seeds [`CATALOG`] into `mcp_servers`; reuses the registry repo so inserted
/// records pass the same validation/encryption as REST-created ones.
#[derive(Clone)]
pub struct CatalogSeeder {
    repo: crate::mcp_servers::McpServersRepo,
    pool: SqlitePool,
}

impl CatalogSeeder {
    pub fn new(pool: SqlitePool, crypto: Arc<Crypto>) -> Self {
        Self {
            repo: crate::mcp_servers::McpServersRepo::new(pool.clone(), crypto),
            pool,
        }
    }

    /// Pool handle for tests.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Insert every catalog entry whose slug is absent; existing rows are
    /// never modified. Idempotent: a second run inserts nothing.
    pub async fn seed_catalog(&self) -> Result<(), FmcpError> {
        for entry in CATALOG {
            if self.repo.get_by_slug(entry.slug).await?.is_some() {
                continue;
            }
            let now = crate::now_rfc3339()?;
            let auth_config = AuthConfig {
                api_key: entry.api_key.map(|k| ApiKeyAuth {
                    location: k.location,
                    name: k.name.to_owned(),
                    // Template only: the admin fills the value.
                    value: String::new(),
                }),
                ..AuthConfig::default()
            };
            let rec = McpServerRecord {
                id: uuid::Uuid::new_v4().to_string(),
                slug: entry.slug.to_owned(),
                name: entry.name.to_owned(),
                transport: entry.transport,
                url: entry.url.map(str::to_owned),
                command: entry.command.map(str::to_owned),
                args: entry.args.iter().map(|s| (*s).to_owned()).collect(),
                env: Default::default(),
                auth_mode: entry.auth_mode,
                auth_config,
                enabled: false,
                created_at: now.clone(),
                updated_at: now,
                // Empty stamp = not probe-verified (see CATALOG note).
                verified_at: entry.verified_at_opt(),
            };
            self.repo.insert(&rec).await?;
        }
        Ok(())
    }

    /// True when a registry record with this slug exists (enabled or not).
    pub async fn slug_configured(&self, slug: &str) -> Result<bool, FmcpError> {
        Ok(self.repo.get_by_slug(slug).await?.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn open_seeder() -> (tempfile::TempDir, CatalogSeeder) {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open(&dir.path().join("test.db"))
            .await
            .unwrap();
        let seeder = CatalogSeeder::new(
            store.pool().clone(),
            Arc::new(Crypto::from_raw_key([5u8; 32])),
        );
        (dir, seeder)
    }

    fn registry(seeder: &CatalogSeeder) -> crate::mcp_servers::McpServersRepo {
        crate::mcp_servers::McpServersRepo::new(
            seeder.pool().clone(),
            Arc::new(Crypto::from_raw_key([5u8; 32])),
        )
    }

    #[tokio::test]
    async fn seeding_is_idempotent() {
        let (_d, seeder) = open_seeder().await;
        seeder.seed_catalog().await.unwrap();
        seeder.seed_catalog().await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mcp_servers")
            .fetch_one(seeder.pool())
            .await
            .unwrap();
        assert_eq!(count, 8, "8 entries after double seed, not 16");
    }

    #[tokio::test]
    async fn existing_rows_untouched() {
        let (_d, seeder) = open_seeder().await;
        seeder.seed_catalog().await.unwrap();
        let record = registry(&seeder);
        // Admin renamed and enabled the seeded entry.
        let mut rec = record.get_by_slug("github").await.unwrap().unwrap();
        rec.name = "My GitHub".into();
        rec.enabled = true;
        rec.updated_at = "2027-01-01T00:00:00Z".into();
        record.update(&rec).await.unwrap();

        seeder.seed_catalog().await.unwrap();

        let after = record.get_by_slug("github").await.unwrap().unwrap();
        assert_eq!(after.name, "My GitHub", "seed must not overwrite");
        assert!(after.enabled);
        assert_eq!(after.verified_at, rec.verified_at, "verified_at preserved");
    }

    #[tokio::test]
    async fn all_entries_have_verification_date() {
        let (_d, seeder) = open_seeder().await;
        seeder.seed_catalog().await.unwrap();
        let (n, missing): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*), COALESCE(SUM(verified_at IS NULL), 0) FROM mcp_servers",
        )
        .fetch_one(seeder.pool())
        .await
        .unwrap();
        assert_eq!(n, 8);
        // Every entry except the deliberately unverified Trello carries
        // a verification stamp (Trello metadata discovery was 503 at
        // probe time — see the CATALOG note).
        assert_eq!(
            missing, 1,
            "only the unverified Trello entry lacks verified_at"
        );
        let trello = registry(&seeder)
            .get_by_slug("trello")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(trello.verified_at, None, "trello is not probe-verified");
    }

    #[tokio::test]
    async fn seeded_entries_are_disabled_with_expected_wiring() {
        let (_d, seeder) = open_seeder().await;
        seeder.seed_catalog().await.unwrap();
        let record = registry(&seeder);
        for rec in record.list().await.unwrap() {
            assert!(!rec.enabled, "{} seeded disabled", rec.slug);
            match rec.slug.as_str() {
                "shadcn" => {
                    assert_eq!(rec.transport, Transport::Stdio);
                    assert_eq!(rec.command.as_deref(), Some("npx"));
                    assert_eq!(
                        rec.args,
                        vec![
                            "-y".to_string(),
                            "shadcn@latest".to_string(),
                            "mcp".to_string()
                        ]
                    );
                    assert_eq!(rec.auth_mode, AuthMode::None);
                    assert_eq!(rec.url, None);
                }
                "canva" | "notion" | "linear" | "trello" => {
                    assert_eq!(rec.transport, Transport::StreamableHttp);
                    assert_eq!(rec.auth_mode, AuthMode::OAuth2Code);
                    assert!(rec.url.as_deref().unwrap().starts_with("https://"));
                }
                "context7" | "exa" | "github" => {
                    assert_eq!(rec.transport, Transport::StreamableHttp);
                    assert_eq!(rec.auth_mode, AuthMode::ApiKey);
                    assert!(
                        rec.auth_config.api_key.is_some(),
                        "{} carries key template",
                        rec.slug
                    );
                }
                other => panic!("unexpected catalog entry {other}"),
            }
        }
        // Static catalog data: 8 entries, all fields present.
        assert_eq!(CATALOG.len(), 8);
        for e in CATALOG {
            assert!(!e.description.is_empty(), "{} has description", e.slug);
            assert!(e.doc_url.starts_with("https://"), "{} has doc_url", e.slug);
        }
    }

    #[tokio::test]
    async fn linear_and_trello_are_oauth2_code_with_expected_urls() {
        let (_d, seeder) = open_seeder().await;
        seeder.seed_catalog().await.unwrap();
        let record = registry(&seeder);
        for (slug, url) in [
            ("linear", "https://mcp.linear.app/mcp"),
            ("trello", "https://mcp.trello.com/v1"),
        ] {
            let rec = record.get_by_slug(slug).await.unwrap().unwrap();
            assert_eq!(rec.url.as_deref(), Some(url), "{slug} url");
            assert_eq!(rec.auth_mode, AuthMode::OAuth2Code, "{slug} auth");
            assert_eq!(rec.transport, Transport::StreamableHttp, "{slug} transport");
            assert!(!rec.enabled, "{slug} seeded disabled");
            assert!(
                rec.auth_config.oauth2.is_none(),
                "{slug} carries no OAuth client template (DCR-eligible)"
            );
        }
        assert!(
            !CATALOG.iter().any(|e| e.slug == "figma"),
            "figma is intentionally skipped"
        );
    }

    #[tokio::test]
    async fn slug_configured_tracks_presence() {
        let (_d, seeder) = open_seeder().await;
        assert!(!seeder.slug_configured("github").await.unwrap());
        seeder.seed_catalog().await.unwrap();
        assert!(seeder.slug_configured("github").await.unwrap());
        assert!(!seeder.slug_configured("never-seeded").await.unwrap());
    }
}
