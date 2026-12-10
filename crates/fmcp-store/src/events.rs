//! Event log (plan 04 task 4 / T26): append/list/filter with retention.
//!
//! The supervisor (in `fmcp-mcp`) emits lifecycle events through the
//! [`fmcp_core::events::EventSink`] trait; this repo is the production sink.
//! Retention keeps the newest [`MAX_EVENTS`] rows: pruned at boot
//! (`prune_to_cap`, called from `fmcp_server::boot`) and every
//! [`PRUNE_EVERY`] appends through this repo instance.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fmcp_core::error::FmcpError;
use fmcp_core::events::{Event, EventLevel, EventSink, NewEvent};
use sqlx::SqlitePool;

/// Retention cap: only the newest this many rows survive a prune.
pub const MAX_EVENTS: u32 = 10_000;
/// Append cadence between opportunistic prunes.
pub const PRUNE_EVERY: u64 = 1_000;

/// SQLite-backed event log. Cheap to clone (pool + shared counter), so the
/// manager sink, the `/api/events` handler, and boot pruning can share
/// one instance — the append counter must be shared for the cadence prune
/// to actually fire every [`PRUNE_EVERY`] appends process-wide.
#[derive(Debug, Clone)]
pub struct EventsRepo {
    pool: SqlitePool,
    appends: Arc<AtomicU64>,
}

impl EventsRepo {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            appends: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Pool handle for tests.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Insert one event, stamping `at` now; returns the stored row.
    /// Prunes to [`MAX_EVENTS`] every [`PRUNE_EVERY`] appends.
    pub async fn append(&self, event: &NewEvent) -> Result<Event, FmcpError> {
        let at = crate::now_rfc3339()?;
        let id = sqlx::query(
            "INSERT INTO events (at, level, server_id, message, detail) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&at)
        .bind(event.level.as_str())
        .bind(&event.server_id)
        .bind(&event.message)
        .bind(&event.detail)
        .execute(&self.pool)
        .await
        .map(|r| r.last_insert_rowid())
        .map_err(FmcpError::Database)?;
        if self.appends.fetch_add(1, Ordering::Relaxed) + 1 >= PRUNE_EVERY {
            self.appends.store(0, Ordering::Relaxed);
            // Best-effort: a failed prune must never fail the append that
            // triggered it; boot pruning retries.
            if let Err(e) = self.prune_to_cap().await {
                tracing::warn!(error = %e, "event log prune failed");
            }
        }
        Ok(Event {
            id,
            at,
            level: event.level,
            server_id: event.server_id.clone(),
            message: event.message.clone(),
            detail: event.detail.clone(),
        })
    }

    /// Newest-first list with optional server/level filters.
    pub async fn list(
        &self,
        limit: u32,
        server_id: Option<&str>,
        level: Option<EventLevel>,
    ) -> Result<Vec<Event>, FmcpError> {
        let rows = sqlx::query(
            "SELECT id, at, level, server_id, message, detail FROM events \
             WHERE (?1 IS NULL OR server_id = ?1) \
               AND (?2 IS NULL OR level = ?2) \
             ORDER BY at DESC, id DESC LIMIT ?3",
        )
        .bind(server_id)
        .bind(level.map(|l| l.as_str()))
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        rows.into_iter()
            .map(|row| {
                use sqlx::Row;
                Ok(Event {
                    id: row.try_get("id").map_err(FmcpError::Database)?,
                    at: row.try_get("at").map_err(FmcpError::Database)?,
                    level: row
                        .try_get::<String, _>("level")
                        .map_err(FmcpError::Database)?
                        .parse()
                        .map_err(|_| FmcpError::Storage("event row has unknown level".into()))?,
                    server_id: row.try_get("server_id").map_err(FmcpError::Database)?,
                    message: row.try_get("message").map_err(FmcpError::Database)?,
                    detail: row.try_get("detail").map_err(FmcpError::Database)?,
                })
            })
            .collect()
    }

    /// Total rows currently stored.
    pub async fn count(&self) -> Result<i64, FmcpError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    /// Delete every row older than the newest [`MAX_EVENTS`]; returns the
    /// number of rows removed. Id monotonicity makes the boundary exact.
    pub async fn prune_to_cap(&self) -> Result<u64, FmcpError> {
        let result = sqlx::query(
            "DELETE FROM events WHERE id NOT IN \
             (SELECT id FROM events ORDER BY id DESC LIMIT ?)",
        )
        .bind(i64::from(MAX_EVENTS))
        .execute(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        Ok(result.rows_affected())
    }
}

impl EventSink for EventsRepo {
    fn append(
        &self,
        event: NewEvent,
    ) -> Pin<Box<dyn Future<Output = Result<(), FmcpError>> + Send + '_>> {
        Box::pin(async move {
            self.append(&event).await?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use fmcp_core::events::{EventLevel, NewEvent};

    use super::*;

    async fn open_repo() -> (tempfile::TempDir, EventsRepo) {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open(&dir.path().join("test.db"))
            .await
            .unwrap();
        (dir, EventsRepo::new(store.pool().clone()))
    }

    fn ev(level: EventLevel, server: Option<&str>, message: &str) -> NewEvent {
        NewEvent {
            level,
            server_id: server.map(str::to_owned),
            message: message.to_owned(),
            detail: None,
        }
    }

    #[tokio::test]
    async fn append_and_list_newest_first() {
        let (_d, repo) = open_repo().await;
        let first = repo
            .append(&ev(EventLevel::Info, Some("srv-a"), "one"))
            .await
            .unwrap();
        repo.append(&ev(EventLevel::Warn, Some("srv-b"), "two"))
            .await
            .unwrap();
        assert!(first.id > 0);
        assert!(!first.at.is_empty(), "append stamps `at`");
        let rows = repo.list(100, None, None).await.unwrap();
        let messages: Vec<&str> = rows.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(messages, ["two", "one"], "newest first");
        assert_eq!(rows[1].server_id.as_deref(), Some("srv-a"));
    }

    #[tokio::test]
    async fn list_filters_by_server_and_level() {
        let (_d, repo) = open_repo().await;
        repo.append(&ev(EventLevel::Info, Some("srv-a"), "a-info"))
            .await
            .unwrap();
        repo.append(&ev(EventLevel::Warn, Some("srv-a"), "a-warn"))
            .await
            .unwrap();
        repo.append(&ev(EventLevel::Error, Some("srv-b"), "b-error"))
            .await
            .unwrap();
        repo.append(&ev(EventLevel::Info, None, "global"))
            .await
            .unwrap();

        let by_server = repo.list(100, Some("srv-a"), None).await.unwrap();
        assert_eq!(by_server.len(), 2);
        assert!(
            by_server
                .iter()
                .all(|e| e.server_id.as_deref() == Some("srv-a"))
        );

        let by_level = repo.list(100, None, Some(EventLevel::Info)).await.unwrap();
        let msgs: Vec<&str> = by_level.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(msgs, ["global", "a-info"]);

        let both = repo
            .list(100, Some("srv-a"), Some(EventLevel::Warn))
            .await
            .unwrap();
        assert_eq!(both.len(), 1);
        assert_eq!(both[0].message, "a-warn");

        let limited = repo.list(2, None, None).await.unwrap();
        assert_eq!(limited.len(), 2);
        assert_eq!(limited[0].message, "global");
    }

    #[tokio::test]
    async fn level_serializes_lowercase() {
        let (_d, repo) = open_repo().await;
        let e = repo.append(&ev(EventLevel::Warn, None, "m")).await.unwrap();
        let json = serde_json::to_value(&e).unwrap();
        assert_eq!(json["level"], "warn");
        assert_eq!(json["server_id"], serde_json::Value::Null);
        assert_eq!(json["detail"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn prune_keeps_newest_max_events() {
        let (_d, repo) = open_repo().await;
        // Bulk-insert MAX_EVENTS + 5 rows directly (bypasses the append
        // counter), then run the boot-time prune.
        let extra = MAX_EVENTS as usize + 5;
        for i in 0..extra {
            repo.append(&ev(EventLevel::Info, None, &format!("m{i}")))
                .await
                .unwrap();
        }
        // The append counter prunes every PRUNE_EVERY appends, so the table
        // may already be at the cap; pruning again must be a no-op then.
        repo.prune_to_cap().await.unwrap();
        assert_eq!(repo.count().await.unwrap(), MAX_EVENTS as i64);
        let rows = repo.list(1, None, None).await.unwrap();
        assert_eq!(
            rows[0].message,
            format!("m{}", extra - 1),
            "newest survives"
        );
        let all = repo.list(MAX_EVENTS + 1, None, None).await.unwrap();
        assert_eq!(
            all.last().unwrap().message,
            format!("m{}", extra - MAX_EVENTS as usize),
            "oldest surviving row is the one at the cap boundary"
        );
    }
}
