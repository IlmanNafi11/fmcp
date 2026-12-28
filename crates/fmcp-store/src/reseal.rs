//! The boot re-seal write half, shared by the two repos that hold sealed
//! secrets (upstream records and OAuth credentials).
//!
//! Both passes decrypt under the legacy empty context and rewrite under the
//! row context; the decryption happens before this call so a bad row fails
//! the pass before any write. What remains is one `UPDATE` per changed row
//! on the caller's transaction — one loop, one place, whatever the table.

use fmcp_core::error::FmcpError;
use sqlx::SqliteConnection;

/// Run `update_sql` (its value placeholders, then the row id) once per
/// resealed row on the caller's transaction; returns how many rows it wrote.
/// `None` binds SQL NULL, which the `COALESCE(?, column)` statements leave as
/// "unchanged".
pub(crate) async fn reseal_and_update(
    conn: &mut SqliteConnection,
    update_sql: &str,
    updates: &[(String, Vec<Option<String>>)],
) -> Result<u64, FmcpError> {
    for (id, values) in updates {
        let mut query = sqlx::query(update_sql);
        for value in values {
            query = query.bind(value);
        }
        query
            .bind(id)
            .execute(&mut *conn)
            .await
            .map_err(FmcpError::Database)?;
    }
    Ok(u64::try_from(updates.len()).unwrap_or(u64::MAX))
}
