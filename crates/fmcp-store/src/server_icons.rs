//! Optional server icon: a validated square SVG/PNG/ICO up to 64 KB stored
//! inline on its `mcp_servers` row (`icon_mime`, `icon_sha256`, `icon_bytes`,
//! `icon_size`).
//!
//! Bytes never ride on [`fmcp_mcp::types::McpServerRecord`] or in list JSON:
//! [`McpServersRepo`](crate::McpServersRepo) keeps them out of its `COLUMNS`,
//! and only this module reads the BLOB. Format, square shape and SVG safety
//! are validated by the handler before the write; this module enforces what
//! the schema enforces — all four columns together, `<= 65536` bytes.

use std::collections::BTreeMap;

use fmcp_core::error::FmcpError;
use sqlx::{SqliteConnection, SqlitePool};

/// Upper bound for one icon (design: 64 KB).
pub const MAX_ICON_BYTES: usize = 65536;

/// A validated icon ready to be written with its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerIcon {
    pub mime: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

/// What a create/update wants to do with the stored icon.
#[derive(Debug, Clone, Copy)]
pub enum IconChange<'a> {
    /// Leave the stored icon untouched (update with no `icon` field).
    Keep,
    /// Remove the stored icon (`"icon": null`).
    Clear,
    /// Replace/insert the icon.
    Set(&'a ServerIcon),
}

/// Icon identity without the payload (list rows, cache-busting URL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconMeta {
    pub mime: String,
    pub sha256: String,
    pub size: i64,
}

/// Read side for the icon payload and its metadata.
pub struct ServerIconRepo {
    pool: SqlitePool,
}

impl ServerIconRepo {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// The stored icon for `id`, or `None` when the server has none (or does
    /// not exist). Callers must be inside the admin router: bytes never leave
    /// an authenticated response.
    pub async fn get(&self, id: &str) -> Result<Option<ServerIcon>, FmcpError> {
        let row: Option<(String, String, Vec<u8>)> = sqlx::query_as(
            "SELECT icon_mime, icon_sha256, icon_bytes FROM mcp_servers \
             WHERE id = ? AND icon_bytes IS NOT NULL",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        Ok(row.map(|(mime, sha256, bytes)| ServerIcon {
            mime,
            sha256,
            bytes,
        }))
    }

    /// Icon metadata for every server that has one, keyed by server id. One
    /// small query per list call; never touches `icon_bytes`.
    pub async fn meta_all(&self) -> Result<BTreeMap<String, IconMeta>, FmcpError> {
        let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
            "SELECT id, icon_mime, icon_sha256, icon_size FROM mcp_servers \
             WHERE icon_bytes IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        Ok(rows
            .into_iter()
            .map(|(id, mime, sha256, size)| (id, IconMeta { mime, sha256, size }))
            .collect())
    }
}

/// Write `change` for `id` inside the caller's transaction. Kept `pub(crate)`
/// so the icon always moves together with the record write that owns it.
pub(crate) async fn write(
    conn: &mut SqliteConnection,
    id: &str,
    change: IconChange<'_>,
) -> Result<(), FmcpError> {
    match change {
        IconChange::Keep => Ok(()),
        IconChange::Clear => {
            sqlx::query(
                "UPDATE mcp_servers SET icon_mime = NULL, icon_sha256 = NULL, \
                 icon_bytes = NULL, icon_size = NULL WHERE id = ?",
            )
            .bind(id)
            .execute(&mut *conn)
            .await
            .map_err(FmcpError::Database)?;
            Ok(())
        }
        IconChange::Set(icon) => {
            // The handler validated format/shape; the bound is a schema
            // guarantee, so a regression is caught here rather than stored.
            if icon.bytes.is_empty() || icon.bytes.len() > MAX_ICON_BYTES {
                return Err(FmcpError::Storage(format!(
                    "icon size {} outside 1..={MAX_ICON_BYTES}",
                    icon.bytes.len()
                )));
            }
            sqlx::query(
                "UPDATE mcp_servers SET icon_mime = ?, icon_sha256 = ?, \
                 icon_bytes = ?, icon_size = ? WHERE id = ?",
            )
            .bind(&icon.mime)
            .bind(&icon.sha256)
            .bind(&icon.bytes)
            .bind(icon.bytes.len() as i64)
            .bind(id)
            .execute(&mut *conn)
            .await
            .map_err(FmcpError::Database)?;
            Ok(())
        }
    }
}
