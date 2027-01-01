//! Row writers shared by the key and VMCP halves: grants
//! (`virtual_key_grants`) and rule sets (`virtual_mcp_tools`) are written
//! as one multi-row INSERT per save, on the caller's transaction.

use std::collections::HashMap;

use fmcp_core::error::FmcpError;
use sqlx::SqliteConnection;

use crate::map_db_error;
use crate::r#virtual::{Grant, GrantTarget, VmcpToolRule};

/// Rows per multi-row INSERT. 8 columns per grant row and 6 per rule row,
/// so 4000 keeps every chunk well under SQLite's bind-variable floor (999
/// on the oldest builds) while fitting a big form save in one statement.
const ROWS_PER_INSERT: usize = 4000;

/// Account lookups used while writing and reading account-scoped rows:
/// primary account per server and server per account.
#[derive(Default)]
pub(super) struct AccountMaps {
    pub primary_by_server: HashMap<String, String>,
    pub server_by_account: HashMap<String, String>,
}

pub(super) async fn load_account_maps(
    conn: &mut SqliteConnection,
) -> Result<AccountMaps, FmcpError> {
    let accounts: Vec<(String, String, i64)> =
        sqlx::query_as("SELECT id, server_id, is_primary FROM mcp_server_accounts")
            .fetch_all(&mut *conn)
            .await
            .map_err(FmcpError::Database)?;
    let mut maps = AccountMaps::default();
    for (id, server_id, is_primary) in accounts {
        if is_primary != 0 {
            maps.primary_by_server.insert(server_id.clone(), id.clone());
        }
        maps.server_by_account.insert(id, server_id);
    }
    Ok(maps)
}

/// Insert every grant row for `key_id` on `conn` as one multi-row INSERT
/// (chunked only past [`ROWS_PER_INSERT`] rows). The caller owns the tx.
pub(super) async fn insert_grants(
    conn: &mut SqliteConnection,
    key_id: &str,
    grants: &[Grant],
) -> Result<(), FmcpError> {
    let accounts = load_account_maps(conn).await?;
    for chunk in grants.chunks(ROWS_PER_INSERT) {
        let placeholders = std::iter::repeat_n("(?, ?, ?, ?, ?, ?, ?, ?)", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "INSERT INTO virtual_key_grants \
             (id, key_id, target_kind, target_id, server_id, account_id, tool_pattern, mode) \
             VALUES {placeholders}"
        );
        let mut query = sqlx::query(&sql);
        for grant in chunk {
            let (kind, target_id) = grant.target.to_wire();
            let account_id = match grant.account_id.as_deref().filter(|id| !id.is_empty()) {
                Some(id) => Some(id.to_owned()),
                None => match &grant.target {
                    GrantTarget::Server(id) => accounts.primary_by_server.get(id).cloned(),
                    GrantTarget::Vmcp(_) => grant
                        .server_id
                        .as_deref()
                        .filter(|id| !id.is_empty())
                        .and_then(|id| accounts.primary_by_server.get(id).cloned()),
                },
            };
            query = query
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(key_id)
                .bind(kind)
                .bind(target_id)
                .bind(grant.server_id.as_deref().unwrap_or(""))
                .bind(account_id)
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
    let accounts = load_account_maps(conn).await?;
    for chunk in rules.chunks(ROWS_PER_INSERT) {
        let placeholders = std::iter::repeat_n("(?, ?, ?, ?, ?, ?)", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "INSERT INTO virtual_mcp_tools \
             (id, vmcp_id, server_id, account_id, tool_pattern, mode) VALUES {placeholders}"
        );
        let mut query = sqlx::query(&sql);
        for rule in chunk {
            let (server_id, account_id) = match rule.account_id.as_deref() {
                Some(account_id) => (
                    accounts
                        .server_by_account
                        .get(account_id)
                        .cloned()
                        .unwrap_or_else(|| rule.server_id.clone()),
                    Some(account_id.to_owned()),
                ),
                None => (
                    rule.server_id.clone(),
                    accounts.primary_by_server.get(&rule.server_id).cloned(),
                ),
            };
            query = query
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(vmcp_id)
                .bind(server_id)
                .bind(account_id)
                .bind(&rule.tool_pattern)
                .bind(rule.mode_to_wire());
        }
        query.execute(&mut *conn).await.map_err(map_db_error)?;
    }
    Ok(())
}
