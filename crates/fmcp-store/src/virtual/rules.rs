//! Grant-row writers shared by key create, edit and rotate; each one
//! runs on the caller's transaction.

use fmcp_core::error::FmcpError;
use sqlx::SqliteConnection;

use crate::r#virtual::{Grant, map_db_error};

/// Insert one grant row for `key_id` on `conn` (the caller owns the tx).
pub(super) async fn insert_grant(
    conn: &mut SqliteConnection,
    key_id: &str,
    grant: &Grant,
) -> Result<(), FmcpError> {
    let (kind, target_id) = grant.target.to_wire();
    sqlx::query(
        "INSERT INTO virtual_key_grants \
         (id, key_id, target_kind, target_id, server_id, tool_pattern, mode) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(key_id)
    .bind(kind)
    .bind(target_id)
    .bind(grant.server_id.as_deref().unwrap_or(""))
    .bind(grant.tool_pattern.as_deref().unwrap_or(""))
    .bind(grant.mode_to_wire())
    .execute(&mut *conn)
    .await
    .map_err(map_db_error)?;
    Ok(())
}

/// Replace every grant row of `key_id` on `conn` with `grants`.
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
    for grant in grants {
        insert_grant(conn, key_id, grant).await?;
    }
    Ok(())
}
