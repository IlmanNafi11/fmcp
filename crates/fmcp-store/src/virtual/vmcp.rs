//! Virtual MCP composition half of [`VirtualRepo`]: the `virtual_mcps` row
//! and its `virtual_mcp_tools` rule set (created, updated and replaced
//! together with the `endpoint_slugs` claim in one transaction each).

use sqlx::SqlitePool;

use super::rules::replace_rules;

use crate::map_db_error;
use crate::r#virtual::{NewVmcp, RuleMode, TargetKind, VirtualRepo, Vmcp, VmcpToolRule};
use fmcp_core::error::FmcpError;

impl VirtualRepo {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    // --- Virtual MCP ---

    /// Create a virtual MCP. The row, its `endpoint_slugs` claim, the
    /// optional rule set and `enabled` land in one `BEGIN IMMEDIATE`
    /// transaction: a slug conflict or a failed rule write leaves no row
    /// in any of the three tables.
    pub async fn create_vmcp(
        &self,
        input: &NewVmcp,
        rules: Option<&[VmcpToolRule]>,
    ) -> Result<Vmcp, FmcpError> {
        let vmcp = Vmcp {
            id: uuid::Uuid::new_v4().to_string(),
            slug: input.slug.clone(),
            name: input.name.clone(),
            description: input.description.clone(),
            enabled: input.enabled,
            created_at: crate::now_rfc3339()?,
            updated_at: crate::now_rfc3339()?,
        };
        // Row, slug claim and rules in one transaction: a slug owned by
        // an MCP server or another virtual MCP conflicts and leaves no row.
        let id = vmcp.id.clone();
        crate::immediate_tx(self.pool(), async |tx| {
            sqlx::query(
                "INSERT INTO virtual_mcps (id, slug, name, description, enabled, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&vmcp.id)
            .bind(&vmcp.slug)
            .bind(&vmcp.name)
            .bind(&vmcp.description)
            .bind(i64::from(vmcp.enabled))
            .bind(&vmcp.created_at)
            .bind(&vmcp.updated_at)
            .execute(&mut **tx)
            .await
            .map_err(map_db_error)?;
            crate::slug_registry::claim(tx, &vmcp.slug, TargetKind::Vmcp, &id).await?;
            if let Some(rules) = rules {
                replace_rules(tx, &id, rules).await?;
            }
            Ok(())
        })
        .await?;
        Ok(vmcp)
    }

    /// Update a virtual MCP: row, slug rename and optional full rule
    /// replacement share one `BEGIN IMMEDIATE` transaction.
    pub async fn update_vmcp(
        &self,
        vmcp: &Vmcp,
        rules: Option<&[VmcpToolRule]>,
    ) -> Result<(), FmcpError> {
        let updated_at = crate::now_rfc3339()?;
        crate::immediate_tx(self.pool(), async |tx| {
            let res = sqlx::query(
                "UPDATE virtual_mcps SET slug = ?, name = ?, description = ?, enabled = ?, updated_at = ? \
                 WHERE id = ?",
            )
            .bind(&vmcp.slug)
            .bind(&vmcp.name)
            .bind(&vmcp.description)
            .bind(i64::from(vmcp.enabled))
            .bind(&updated_at)
            .bind(&vmcp.id)
            .execute(&mut **tx)
            .await
            .map_err(map_db_error)?;
            if res.rows_affected() == 0 {
                return Err(FmcpError::NotFound("virtual mcp not found".into()));
            }
            crate::slug_registry::rename(tx, &vmcp.slug, TargetKind::Vmcp, &vmcp.id).await?;
            if let Some(rules) = rules {
                replace_rules(tx, &vmcp.id, rules).await?;
            }
            Ok(())
        })
        .await
    }

    /// Flip only `enabled` on the VMCP row; slug registry, rules and key
    /// grants are never touched. Test-only helper (inbound_slug.rs).
    #[cfg(any(test, feature = "test-fixtures"))]
    pub async fn set_vmcp_enabled(&self, id: &str, enabled: bool) -> Result<(), FmcpError> {
        let updated_at = crate::now_rfc3339()?;
        let res = sqlx::query("UPDATE virtual_mcps SET enabled = ?, updated_at = ? WHERE id = ?")
            .bind(i64::from(enabled))
            .bind(&updated_at)
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
        if res.rows_affected() == 0 {
            return Err(FmcpError::NotFound("virtual mcp not found".into()));
        }
        Ok(())
    }

    pub async fn get_vmcp(&self, id: &str) -> Result<Option<Vmcp>, FmcpError> {
        sqlx::query_as(
            "SELECT id, slug, name, description, enabled, created_at, updated_at \
             FROM virtual_mcps WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(FmcpError::Database)
    }

    pub async fn get_vmcp_by_slug(&self, slug: &str) -> Result<Option<Vmcp>, FmcpError> {
        sqlx::query_as(
            "SELECT id, slug, name, description, enabled, created_at, updated_at \
             FROM virtual_mcps WHERE slug = ?",
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .map_err(FmcpError::Database)
    }

    pub async fn list_vmcps(&self) -> Result<Vec<Vmcp>, FmcpError> {
        sqlx::query_as(
            "SELECT id, slug, name, description, enabled, created_at, updated_at \
             FROM virtual_mcps ORDER BY created_at",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)
    }

    /// All VMCP rules in one query, grouped by VMCP id in insertion
    /// (rowid) order, so the list endpoint never issues an N+1.
    pub async fn list_vmcp_rules(
        &self,
    ) -> Result<std::collections::HashMap<String, Vec<VmcpToolRule>>, FmcpError> {
        let rows: Vec<(String, String, Option<String>, String, String)> = sqlx::query_as(
            "SELECT t.vmcp_id, t.server_id, \
                    COALESCE(t.account_id, (SELECT p.id FROM mcp_server_accounts p \
                        WHERE p.server_id = t.server_id AND p.is_primary = 1)), \
                    t.tool_pattern, t.mode \
             FROM virtual_mcp_tools t ORDER BY t.rowid",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        let mut out: std::collections::HashMap<String, Vec<VmcpToolRule>> =
            std::collections::HashMap::new();
        for (vmcp_id, server_id, account_id, tool_pattern, mode) in rows {
            out.entry(vmcp_id).or_default().push(VmcpToolRule {
                server_id,
                account_id,
                tool_pattern,
                mode: RuleMode::from_wire(&mode)?,
            });
        }
        Ok(out)
    }

    /// Replace the rule set of a VMCP atomically; unknown vmcp → NotFound.
    pub async fn set_vmcp_tools(
        &self,
        vmcp_id: &str,
        rules: &[VmcpToolRule],
    ) -> Result<(), FmcpError> {
        // `immediate_tx` opens BEGIN IMMEDIATE: see its doc for why a read
        // before a write risks SQLITE_BUSY_SNAPSHOT.
        crate::immediate_tx(self.pool(), async |tx| {
            let exists: Option<String> =
                sqlx::query_scalar("SELECT id FROM virtual_mcps WHERE id = ?")
                    .bind(vmcp_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(FmcpError::Database)?;
            if exists.is_none() {
                return Err(FmcpError::NotFound("virtual mcp not found".into()));
            }
            replace_rules(tx, vmcp_id, rules).await?;
            Ok(())
        })
        .await
    }

    /// Rules of one VMCP (`virtual_mcp_tools` rows) in attach order. One
    /// statement: every caller already holds the VMCP row (`get_vmcp`, or the
    /// row it just wrote), so existence is not re-read here (audit N16).
    pub async fn tools_for_vmcp(&self, vmcp_id: &str) -> Result<Vec<VmcpToolRule>, FmcpError> {
        let rows: Vec<(String, Option<String>, String, String)> = sqlx::query_as(
            "SELECT t.server_id, \
                    COALESCE(t.account_id, (SELECT p.id FROM mcp_server_accounts p \
                        WHERE p.server_id = t.server_id AND p.is_primary = 1)), \
                    t.tool_pattern, t.mode \
             FROM virtual_mcp_tools t WHERE t.vmcp_id = ? ORDER BY t.rowid",
        )
        .bind(vmcp_id)
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        rows.into_iter()
            .map(|(server_id, account_id, tool_pattern, mode)| {
                Ok(VmcpToolRule {
                    server_id,
                    account_id,
                    tool_pattern,
                    mode: RuleMode::from_wire(&mode)?,
                })
            })
            .collect()
    }

    pub async fn delete_vmcp(&self, id: &str) -> Result<(), FmcpError> {
        crate::immediate_tx(self.pool(), async |tx| {
            let res = sqlx::query("DELETE FROM virtual_mcps WHERE id = ?")
                .bind(id)
                .execute(&mut **tx)
                .await
                .map_err(map_db_error)?;
            if res.rows_affected() == 0 {
                return Err(FmcpError::NotFound("virtual mcp not found".into()));
            }
            crate::slug_registry::release(tx, TargetKind::Vmcp, id).await?;
            Ok(())
        })
        .await
    }
}
