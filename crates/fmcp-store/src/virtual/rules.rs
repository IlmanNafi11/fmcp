//! Row writers shared by the key and VMCP halves: grants
//! (`virtual_key_grants`) and rule sets (`virtual_mcp_tools`) are written
//! as one multi-row INSERT per save, on the caller's transaction.

use fmcp_core::error::FmcpError;
use sqlx::SqliteConnection;

use crate::map_db_error;
use crate::r#virtual::{Grant, VmcpToolRule};

/// Rows per multi-row INSERT. 7 columns per grant row and 5 per rule row,
/// so 4000 keeps every chunk well under SQLite's bind-variable floor (999
/// on the oldest builds) while fitting a big form save in one statement.
const ROWS_PER_INSERT: usize = 4000;

/// Insert every grant row for `key_id` on `conn` as one multi-row INSERT
/// (chunked only past [`ROWS_PER_INSERT`] rows). The caller owns the tx.
pub(super) async fn insert_grants(
    conn: &mut SqliteConnection,
    key_id: &str,
    grants: &[Grant],
) -> Result<(), FmcpError> {
    for chunk in grants.chunks(ROWS_PER_INSERT) {
        let placeholders = std::iter::repeat_n("(?, ?, ?, ?, ?, ?, ?)", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "INSERT INTO virtual_key_grants \
             (id, key_id, target_kind, target_id, server_id, tool_pattern, mode) \
             VALUES {placeholders}"
        );
        let mut query = sqlx::query(&sql);
        for grant in chunk {
            let (kind, target_id) = grant.target.to_wire();
            query = query
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(key_id)
                .bind(kind)
                .bind(target_id)
                .bind(grant.server_id.as_deref().unwrap_or(""))
                .bind(grant.tool_pattern.as_deref().unwrap_or(""))
                .bind(grant.mode_to_wire());
        }
        query.execute(&mut *conn).await.map_err(map_db_error)?;
    }
    Ok(())
}

/// Replace every grant row of `key_id` on `conn` with `grants`: one DELETE
/// plus one multi-row INSERT (never one statement per grant).
pub(super) async fn replace_grants(
    conn: &mut SqliteConnection,
    key_id: &str,
    grants: &[Grant],
) -> Result<(), FmcpError> {
    sqlx::query("DELETE FROM virtual_key_grants WHERE key_id = ?")
        .bind(key_id)
        .execute(&mut *conn)
        .await
        .map_err(FmcpError::Database)?;
    insert_grants(conn, key_id, grants).await
}

/// Replace the rule rows of `vmcp_id` inside the caller's transaction:
/// delete the old set, then insert the new one in list order (rowid =
/// attach order) as one multi-row INSERT (chunked only past
/// [`ROWS_PER_INSERT`] rows).
pub(super) async fn replace_rules(
    conn: &mut SqliteConnection,
    vmcp_id: &str,
    rules: &[VmcpToolRule],
) -> Result<(), FmcpError> {
    sqlx::query("DELETE FROM virtual_mcp_tools WHERE vmcp_id = ?")
        .bind(vmcp_id)
        .execute(&mut *conn)
        .await
        .map_err(FmcpError::Database)?;
    for chunk in rules.chunks(ROWS_PER_INSERT) {
        let placeholders = std::iter::repeat_n("(?, ?, ?, ?, ?)", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "INSERT INTO virtual_mcp_tools \
             (id, vmcp_id, server_id, tool_pattern, mode) VALUES {placeholders}"
        );
        let mut query = sqlx::query(&sql);
        for rule in chunk {
            query = query
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(vmcp_id)
                .bind(&rule.server_id)
                .bind(&rule.tool_pattern)
                .bind(rule.mode_to_wire());
        }
        query.execute(&mut *conn).await.map_err(map_db_error)?;
    }
    Ok(())
}
