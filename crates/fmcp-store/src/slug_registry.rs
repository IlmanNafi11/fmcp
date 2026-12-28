//! Single authority for public endpoint slugs (`endpoint_slugs`).
//!
//! A slug names at most one MCP server or one virtual MCP, so
//! `/mcp/{slug}` can never be ambiguous between the two tables. The
//! registry is written only from this module and only inside the same
//! SQLite transaction as the owning row (`mcp_servers` / `virtual_mcps`);
//! handlers never touch the table themselves.
//!
//! `mcp_servers.slug` and `virtual_mcps.slug` remain the display value.
//! They are denormalized copies; this table decides ownership and
//! uniqueness.

use sqlx::{SqliteConnection, SqlitePool};

use fmcp_core::error::FmcpError;

/// Route segments the legacy SSE mounts own; no target may take them.
pub const RESERVED_SLUGS: [&str; 2] = ["sse", "messages"];

/// True when `slug` collides with a mounted inbound route segment.
pub fn is_reserved_slug(slug: &str) -> bool {
    RESERVED_SLUGS.contains(&slug)
}

/// Which table a slug points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Server,
    Vmcp,
}

impl TargetKind {
    pub fn to_wire(self) -> &'static str {
        match self {
            TargetKind::Server => "server",
            TargetKind::Vmcp => "vmcp",
        }
    }

    fn from_wire(wire: &str) -> Result<Self, FmcpError> {
        match wire {
            "server" => Ok(TargetKind::Server),
            "vmcp" => Ok(TargetKind::Vmcp),
            other => Err(FmcpError::Storage(format!(
                "unknown endpoint slug target kind: {other}"
            ))),
        }
    }
}

/// A resolved registry row: the target that owns a slug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlugTarget {
    pub kind: TargetKind,
    pub id: String,
}

/// Read side of the registry. The write side runs inside the owning
/// repo's transaction through the free functions below.
pub struct SlugRegistryRepo {
    pool: SqlitePool,
}

impl SlugRegistryRepo {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// The target owning `slug`, if any.
    pub async fn resolve_slug(&self, slug: &str) -> Result<Option<SlugTarget>, FmcpError> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT target_kind, target_id FROM endpoint_slugs WHERE slug = ?")
                .bind(slug)
                .fetch_optional(&self.pool)
                .await
                .map_err(FmcpError::Database)?;
        row.map(|(kind, id)| {
            Ok(SlugTarget {
                kind: TargetKind::from_wire(&kind)?,
                id,
            })
        })
        .transpose()
    }

    /// True when any target owns `slug` (catalog `configured` flag).
    pub async fn is_claimed(&self, slug: &str) -> Result<bool, FmcpError> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM endpoint_slugs WHERE slug = ?)")
            .bind(slug)
            .fetch_one(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    /// Every claimed slug in one statement, for readers that check many
    /// slugs at once (catalog `configured` flags; audit N4).
    pub async fn claimed_slugs(&self) -> Result<std::collections::HashSet<String>, FmcpError> {
        let slugs: Vec<String> = sqlx::query_scalar("SELECT slug FROM endpoint_slugs")
            .fetch_all(&self.pool)
            .await
            .map_err(FmcpError::Database)?;
        Ok(slugs.into_iter().collect())
    }
}

/// Claim `slug` for `target` inside the caller's transaction. A slug held
/// by any other target (server or virtual MCP) is a [`FmcpError::Conflict`]
/// and rolls the whole transaction back.
pub(crate) async fn claim(
    conn: &mut SqliteConnection,
    slug: &str,
    kind: TargetKind,
    target_id: &str,
) -> Result<(), FmcpError> {
    if is_reserved_slug(slug) {
        return Err(FmcpError::Storage(format!(
            "reserved endpoint slug: {slug}"
        )));
    }
    sqlx::query(
        "INSERT INTO endpoint_slugs (slug, target_kind, target_id, created_at) \
         VALUES (?, ?, ?, ?)",
    )
    .bind(slug)
    .bind(kind.to_wire())
    .bind(target_id)
    .bind(crate::now_rfc3339()?)
    .execute(&mut *conn)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.is_unique_violation() => {
            FmcpError::Conflict(format!("slug already registered: {slug}"))
        }
        _ => FmcpError::Database(e),
    })?;
    Ok(())
}

/// Release whatever slug `target` holds (no-op when it holds none).
pub(crate) async fn release(
    conn: &mut SqliteConnection,
    kind: TargetKind,
    target_id: &str,
) -> Result<(), FmcpError> {
    sqlx::query("DELETE FROM endpoint_slugs WHERE target_kind = ? AND target_id = ?")
        .bind(kind.to_wire())
        .bind(target_id)
        .execute(&mut *conn)
        .await
        .map_err(FmcpError::Database)?;
    Ok(())
}

/// Point `target` at `slug`, dropping its previous slug. Both statements
/// share the caller's transaction, so a collision restores the old slug.
pub(crate) async fn rename(
    conn: &mut SqliteConnection,
    slug: &str,
    kind: TargetKind,
    target_id: &str,
) -> Result<(), FmcpError> {
    release(conn, kind, target_id).await?;
    claim(conn, slug, kind, target_id).await
}

#[cfg(test)]
mod endpoint_slugs {
    use std::sync::Arc;

    use fmcp_core::crypto::Crypto;
    use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};

    use super::*;
    use crate::r#virtual::NewVmcp;
    use crate::{McpServersRepo, Store, VirtualRepo};

    fn server_record(id: &str, slug: &str) -> McpServerRecord {
        McpServerRecord {
            id: id.into(),
            slug: slug.into(),
            name: "Echo".into(),
            transport: Transport::StreamableHttp,
            url: Some("https://example.invalid/mcp".into()),
            command: None,
            args: vec![],
            env: Default::default(),
            auth_mode: AuthMode::None,
            auth_config: AuthConfig::default(),
            enabled: false,
            created_at: "2026-12-09T00:00:00Z".into(),
            updated_at: "2026-12-09T00:00:00Z".into(),
            verified_at: None,
        }
    }

    struct Fx {
        _dir: tempfile::TempDir,
        store: Store,
        repo: McpServersRepo,
        registry: SlugRegistryRepo,
    }

    async fn open() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("test.db")).await.unwrap();
        let repo = McpServersRepo::new(
            store.pool().clone(),
            Arc::new(Crypto::from_raw_key([7u8; 32])),
        );
        let registry = SlugRegistryRepo::new(store.pool().clone());
        Fx {
            _dir: dir,
            store,
            repo,
            registry,
        }
    }

    #[test]
    fn reserved_slugs_are_route_segments() {
        assert!(is_reserved_slug("sse"));
        assert!(is_reserved_slug("messages"));
        assert!(!is_reserved_slug("canva"));
    }

    #[tokio::test]
    async fn insert_claims_and_delete_releases() {
        let fx = open().await;
        fx.repo
            .insert(&server_record("srv-1", "canva"))
            .await
            .unwrap();
        assert_eq!(
            fx.registry.resolve_slug("canva").await.unwrap(),
            Some(SlugTarget {
                kind: TargetKind::Server,
                id: "srv-1".into()
            })
        );
        fx.repo.delete("srv-1").await.unwrap();
        assert_eq!(fx.registry.resolve_slug("canva").await.unwrap(), None);
    }

    #[tokio::test]
    async fn duplicate_slug_across_tables_conflicts_and_writes_nothing() {
        let fx = open().await;
        fx.repo
            .insert(&server_record("srv-1", "canva"))
            .await
            .unwrap();
        let virt = VirtualRepo::new(fx.store.pool().clone());

        let err = virt
            .create_vmcp(
                &NewVmcp {
                    slug: "canva".into(),
                    name: "Canva".into(),
                    description: None,
                    enabled: true,
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FmcpError::Conflict(_)), "got {err:?}");
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM virtual_mcps")
            .fetch_one(fx.store.pool())
            .await
            .unwrap();
        assert_eq!(rows, 0, "a failed claim must leave no row behind");
    }

    #[tokio::test]
    async fn reserved_slug_is_refused_for_both_kinds() {
        let fx = open().await;
        let err = fx
            .repo
            .insert(&server_record("srv-1", "sse"))
            .await
            .unwrap_err();
        assert!(matches!(err, FmcpError::Storage(_)), "got {err:?}");
        let virt = VirtualRepo::new(fx.store.pool().clone());
        let err = virt
            .create_vmcp(
                &NewVmcp {
                    slug: "messages".into(),
                    name: "Messages".into(),
                    description: None,
                    enabled: true,
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, FmcpError::Storage(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn rename_moves_the_slug_and_frees_the_old_one() {
        let fx = open().await;
        fx.repo
            .insert(&server_record("srv-1", "canva"))
            .await
            .unwrap();
        let mut renamed = server_record("srv-1", "canva-two");
        renamed.updated_at = "2026-12-23T00:00:00Z".into();
        fx.repo.update(&renamed).await.unwrap();

        assert_eq!(fx.registry.resolve_slug("canva").await.unwrap(), None);
        assert_eq!(
            fx.registry.resolve_slug("canva-two").await.unwrap(),
            Some(SlugTarget {
                kind: TargetKind::Server,
                id: "srv-1".into()
            })
        );
    }

    #[tokio::test]
    async fn rename_onto_a_taken_slug_keeps_both_old_slugs() {
        let fx = open().await;
        fx.repo
            .insert(&server_record("srv-1", "canva"))
            .await
            .unwrap();
        fx.repo
            .insert(&server_record("srv-2", "notion"))
            .await
            .unwrap();

        let mut clash = server_record("srv-2", "canva");
        clash.updated_at = "2026-12-23T00:00:00Z".into();
        let err = fx.repo.update(&clash).await.unwrap_err();
        assert!(matches!(err, FmcpError::Conflict(_)), "got {err:?}");

        assert_eq!(
            fx.registry.resolve_slug("notion").await.unwrap(),
            Some(SlugTarget {
                kind: TargetKind::Server,
                id: "srv-2".into()
            }),
            "a failed rename keeps the previous slug"
        );
        assert_eq!(
            fx.registry.resolve_slug("canva").await.unwrap(),
            Some(SlugTarget {
                kind: TargetKind::Server,
                id: "srv-1".into()
            }),
            "a failed rename never steals the other slug"
        );
    }

    #[tokio::test]
    async fn vmcp_rename_and_delete_release_their_slug() {
        let fx = open().await;
        let virt = VirtualRepo::new(fx.store.pool().clone());
        let mut vmcp = virt
            .create_vmcp(
                &NewVmcp {
                    slug: "design".into(),
                    name: "Design".into(),
                    description: None,
                    enabled: true,
                },
                None,
            )
            .await
            .unwrap();
        vmcp.slug = "design-two".into();
        virt.update_vmcp(&vmcp, None).await.unwrap();
        assert_eq!(fx.registry.resolve_slug("design").await.unwrap(), None);
        assert_eq!(
            fx.registry.resolve_slug("design-two").await.unwrap(),
            Some(SlugTarget {
                kind: TargetKind::Vmcp,
                id: vmcp.id.clone()
            })
        );
        virt.delete_vmcp(&vmcp.id).await.unwrap();
        assert_eq!(fx.registry.resolve_slug("design-two").await.unwrap(), None);
    }
}
