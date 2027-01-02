//! Event log (plan 04 task 4 / T26, ADR-011): lifecycle + gateway rows.
//!
//! The supervisor (in `fmcp-mcp`) emits lifecycle events through the
//! [`fmcp_core::events::EventSink`] trait; authenticated gateway requests
//! emit gateway rows through the `GatewaySink` queue (`append_gateway_batch`). Both row
//! families share the `events` table (migration 0016) and the 30-day age
//! retention: pruned at boot (`prune_older_than`, called from
//! `fmcp_server::boot`) and every [`PRUNE_EVERY`] appends through this repo
//! instance. There is no row-count cap.
//!
//! Read paths (`list`, `today_summary`) follow the UTC-day window and the
//! source precedence from contracts §23/§24: `server_id` → `vmcp_id` →
//! `endpoint='union'` → `gateway`; one SQL expression is used for both the
//! filter and the facet buckets so cell and filter never disagree.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fmcp_core::error::FmcpError;
use fmcp_core::events::{EndpointKind, Event, EventLevel, EventOutcome, EventSink, NewEvent};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Days a row is kept before age pruning deletes it.
pub const RETENTION_DAYS: i64 = 30;
/// Append cadence between opportunistic age prunes.
pub const PRUNE_EVERY: u64 = 1_000;

/// One SQL expression naming a row's source bucket; the filter and every
/// source facet query use this EXACT text (precedence per contracts §23).
const SOURCE_BUCKET: &str = "CASE WHEN server_id IS NOT NULL THEN 'server:' || server_id \
     WHEN vmcp_id IS NOT NULL THEN 'vmcp:' || vmcp_id \
     WHEN endpoint = 'union' THEN 'union' \
     ELSE 'gateway' END";

/// Source filter axis value: one bucket of the `events` source precedence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventSource {
    Server(String),
    Vmcp(String),
    Union,
    Gateway,
}

impl EventSource {
    /// Bucket string as stored in the facet list and compared in SQL.
    pub fn bucket(&self) -> String {
        match self {
            EventSource::Server(id) => format!("server:{id}"),
            EventSource::Vmcp(id) => format!("vmcp:{id}"),
            EventSource::Union => "union".to_owned(),
            EventSource::Gateway => "gateway".to_owned(),
        }
    }

    /// Parse `server:<id>`, `vmcp:<id>`, `union` or `gateway`; an empty id
    /// after the colon is invalid.
    pub fn parse(raw: &str) -> Option<Self> {
        if raw == "union" {
            return Some(EventSource::Union);
        }
        if raw == "gateway" {
            return Some(EventSource::Gateway);
        }
        if let Some(id) = raw.strip_prefix("server:") {
            return (!id.is_empty()).then(|| EventSource::Server(id.to_owned()));
        }
        if let Some(id) = raw.strip_prefix("vmcp:") {
            return (!id.is_empty()).then(|| EventSource::Vmcp(id.to_owned()));
        }
        None
    }
}

/// Query for one UTC day of events (contracts §23).
#[derive(Debug, Clone)]
pub struct EventFilter {
    /// `YYYY-MM-DD` UTC day.
    pub day: String,
    /// Row cap (1..=1000; the handler clamps and rejects 0).
    pub limit: u32,
    pub level: Option<EventLevel>,
    pub source: Option<EventSource>,
    pub virtual_key_id: Option<String>,
    pub account_id: Option<String>,
}

/// Counts per level for the Level filter menu; all four keys always present.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LevelFacets {
    pub debug: i64,
    pub info: i64,
    pub warn: i64,
    pub error: i64,
}

impl LevelFacets {
    fn add(&mut self, level: EventLevel, count: i64) {
        match level {
            EventLevel::Debug => self.debug += count,
            EventLevel::Info => self.info += count,
            EventLevel::Warn => self.warn += count,
            EventLevel::Error => self.error += count,
        }
    }
}

/// One source option with its cross-filtered count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFacet {
    pub source: String,
    pub count: i64,
}

/// One virtual-key option with its frozen label snapshot and count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualKeyFacet {
    pub id: String,
    pub display_id: String,
    pub count: i64,
}

/// One account option with its frozen display label snapshot and count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountFacet {
    pub id: String,
    pub label: String,
    pub count: i64,
}

/// Cross-filtered filter-menu counts for one day (contracts §23).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventFacets {
    pub level: LevelFacets,
    pub source: Vec<SourceFacet>,
    pub virtual_key: Vec<VirtualKeyFacet>,
    pub account: Vec<AccountFacet>,
}

/// `GET /api/events` envelope: rows, totals and facets for one UTC day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventList {
    pub day: String,
    pub total: i64,
    pub filtered_total: i64,
    pub items: Vec<Event>,
    pub facets: EventFacets,
}

/// Today's gateway request metrics for the Dashboard `Requests today` card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodaySummary {
    /// Gateway rows in the day; lifecycle rows never count.
    pub total: i64,
    /// Nearest-rank p95 of `duration_ms`, rounded to the nearest integer ms;
    /// `None` when `total = 0`.
    pub p95_ms: Option<i64>,
    /// Gateway rows with `outcome = 'error'`.
    pub errors: i64,
}

/// Validate a `YYYY-MM-DD` day and return its UTC half-open window
/// `[start, end)` as RFC3339 strings comparable with `events.at`.
pub fn day_bounds(day: &str) -> Result<(String, String), FmcpError> {
    let invalid = || FmcpError::Config(format!("invalid event day: {day}"));
    if day.len() != 10 {
        return Err(invalid());
    }
    let format = time::format_description::parse("[year]-[month]-[day]")
        .map_err(|_| FmcpError::Internal("day format parse failed".into()))?;
    let parsed = time::Date::parse(day, &format).map_err(|_| invalid())?;
    let next = parsed
        .checked_add(time::Duration::days(1))
        .ok_or_else(invalid)?;
    let end = next
        .format(&format)
        .map_err(|_| FmcpError::Internal("day format render failed".into()))?;
    Ok((format!("{day}T00:00:00Z"), format!("{end}T00:00:00Z")))
}

/// UTC day of the current instant as `YYYY-MM-DD`.
pub fn current_utc_day() -> String {
    let now = OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    )
}

/// Retention cutoff: RFC3339 timestamp `RETENTION_DAYS` before now; rows
/// older than this are deleted by [`EventsRepo::prune_older_than`].
pub fn retention_cutoff_rfc3339() -> String {
    (OffsetDateTime::now_utc() - time::Duration::days(RETENTION_DAYS))
        .format(&Rfc3339)
        .unwrap_or_default()
}

/// Zero-based offset of the nearest-rank p95 (`ceil(0.95 * n) - 1`) in an
/// ascending list of `n` values, or `None` for an empty list. Stated once so
/// the in-memory helper and the SQL `LIMIT 1 OFFSET` agree.
pub fn nearest_rank(n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    Some((95 * n).div_ceil(100).max(1) - 1)
}

/// Nearest-rank p95: sort ascending, take the 1-based element at
/// `ceil(0.95 * n)`. `None` for an empty list.
pub fn nearest_rank_p95(durations: &mut [i64]) -> Option<i64> {
    let offset = nearest_rank(durations.len())?;
    durations.sort_unstable();
    Some(durations[offset])
}

fn event_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<Event, FmcpError> {
    let level: String = row.try_get("level").map_err(FmcpError::Database)?;
    let kind: String = row.try_get("kind").map_err(FmcpError::Database)?;
    let endpoint: Option<String> = row.try_get("endpoint").map_err(FmcpError::Database)?;
    let outcome: Option<String> = row.try_get("outcome").map_err(FmcpError::Database)?;
    Ok(Event {
        id: row.try_get("id").map_err(FmcpError::Database)?,
        at: row.try_get("at").map_err(FmcpError::Database)?,
        level: level
            .parse()
            .map_err(|_| FmcpError::Storage(format!("event row has unknown level: {level}")))?,
        kind: kind
            .parse()
            .map_err(|_| FmcpError::Storage(format!("event row has unknown kind: {kind}")))?,
        server_id: row.try_get("server_id").map_err(FmcpError::Database)?,
        vmcp_id: row.try_get("vmcp_id").map_err(FmcpError::Database)?,
        account_id: row.try_get("account_id").map_err(FmcpError::Database)?,
        account_label: row.try_get("account_label").map_err(FmcpError::Database)?,
        endpoint: endpoint
            .map(|e| {
                e.parse::<EndpointKind>()
                    .map_err(|_| FmcpError::Storage(format!("event row has unknown endpoint: {e}")))
            })
            .transpose()?,
        virtual_key_id: row.try_get("virtual_key_id").map_err(FmcpError::Database)?,
        virtual_key_display_id: row
            .try_get("virtual_key_display_id")
            .map_err(FmcpError::Database)?,
        duration_ms: row.try_get("duration_ms").map_err(FmcpError::Database)?,
        outcome: outcome
            .map(|o| {
                o.parse::<EventOutcome>()
                    .map_err(|_| FmcpError::Storage(format!("event row has unknown outcome: {o}")))
            })
            .transpose()?,
        message: row.try_get("message").map_err(FmcpError::Database)?,
        detail: row.try_get("detail").map_err(FmcpError::Database)?,
    })
}

const INSERT_EVENT_SQL: &str = "INSERT INTO events \
    (at, level, kind, server_id, vmcp_id, account_id, account_label, endpoint, \
     virtual_key_id, virtual_key_display_id, duration_ms, outcome, message, detail) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";

/// SQLite-backed event log. Cheap to clone (pool + shared counter), so the
/// manager sink, the telemetry writer, the `/api/events` handler, and boot
/// pruning can share one instance — the append counter must be shared for
/// the cadence prune to actually fire every [`PRUNE_EVERY`] appends
/// process-wide.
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

    async fn maybe_prune(&self) {
        if self.appends.fetch_add(1, Ordering::Relaxed) + 1 >= PRUNE_EVERY {
            self.appends.store(0, Ordering::Relaxed);
            // Best-effort: a failed prune must never fail the append that
            // triggered it; boot pruning retries.
            if let Err(e) = self.prune_older_than(&retention_cutoff_rfc3339()).await {
                tracing::warn!(error = %e, "event log prune failed");
            }
        }
    }

    /// Insert one event, stamping `at` now; returns the stored row.
    /// Prunes rows older than the retention window every [`PRUNE_EVERY`]
    /// appends.
    pub async fn append(&self, event: &NewEvent) -> Result<Event, FmcpError> {
        let at = crate::now_rfc3339()?;
        let id = sqlx::query(INSERT_EVENT_SQL)
            .bind(&at)
            .bind(event.level.as_str())
            .bind(event.kind.as_str())
            .bind(&event.server_id)
            .bind(&event.vmcp_id)
            .bind(&event.account_id)
            .bind(&event.account_label)
            .bind(event.endpoint.map(|e| e.as_str()))
            .bind(&event.virtual_key_id)
            .bind(&event.virtual_key_display_id)
            .bind(event.duration_ms)
            .bind(event.outcome.map(|o| o.as_str()))
            .bind(&event.message)
            .bind(&event.detail)
            .execute(&self.pool)
            .await
            .map(|r| r.last_insert_rowid())
            .map_err(FmcpError::Database)?;
        self.maybe_prune().await;
        Ok(Event {
            id,
            at,
            level: event.level,
            kind: event.kind,
            server_id: event.server_id.clone(),
            vmcp_id: event.vmcp_id.clone(),
            account_id: event.account_id.clone(),
            account_label: event.account_label.clone(),
            endpoint: event.endpoint,
            virtual_key_id: event.virtual_key_id.clone(),
            virtual_key_display_id: event.virtual_key_display_id.clone(),
            duration_ms: event.duration_ms,
            outcome: event.outcome,
            message: event.message.clone(),
            detail: event.detail.clone(),
        })
    }

    /// Insert a batch of gateway rows in one transaction; returns the
    /// number of rows written. Rows share one timestamp (the batch tick).
    pub async fn append_gateway_batch(&self, events: &[NewEvent]) -> Result<usize, FmcpError> {
        if events.is_empty() {
            return Ok(0);
        }
        let at = crate::now_rfc3339()?;
        // One statement for the whole tick: a row per `sqlx::query` meant one
        // autocommit write (and one WAL frame batch) per gateway event.
        // Fourteen bound columns per row keeps a full batch far under SQLite's
        // 32 766 bind-variable limit.
        let mut sql = String::with_capacity(INSERT_EVENT_SQL.len() + events.len() * 32);
        sql.push_str(
            "INSERT INTO events \
             (at, level, kind, server_id, vmcp_id, account_id, account_label, endpoint, \
              virtual_key_id, virtual_key_display_id, duration_ms, outcome, message, detail) VALUES ",
        );
        for (i, _) in events.iter().enumerate() {
            if i > 0 {
                sql.push(',');
            }
            sql.push_str("(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)");
        }
        crate::immediate_tx(self.pool(), async |tx| {
            let mut query = sqlx::query(&sql);
            for event in events {
                query = query
                    .bind(&at)
                    .bind(event.level.as_str())
                    .bind(event.kind.as_str())
                    .bind(&event.server_id)
                    .bind(&event.vmcp_id)
                    .bind(&event.account_id)
                    .bind(&event.account_label)
                    .bind(event.endpoint.map(|e| e.as_str()))
                    .bind(&event.virtual_key_id)
                    .bind(&event.virtual_key_display_id)
                    .bind(event.duration_ms)
                    .bind(event.outcome.map(|o| o.as_str()))
                    .bind(&event.message)
                    .bind(&event.detail);
            }
            query
                .execute(&mut **tx)
                .await
                .map_err(FmcpError::Database)?;
            Ok(())
        })
        .await?;
        let written = events.len();
        self.appends.fetch_add(written as u64, Ordering::Relaxed);
        if self.appends.load(Ordering::Relaxed) >= PRUNE_EVERY {
            self.appends.store(0, Ordering::Relaxed);
            if let Err(e) = self.prune_older_than(&retention_cutoff_rfc3339()).await {
                tracing::warn!(error = %e, "event log prune failed");
            }
        }
        Ok(written)
    }

    /// One UTC day of events: newest-first items, exact totals and
    /// cross-filtered facet counts (contracts §23). All queries run in one
    /// transaction so totals and facets share a snapshot.
    pub async fn list(&self, filter: &EventFilter) -> Result<EventList, FmcpError> {
        let (start, end) = day_bounds(&filter.day)?;
        let level = filter.level.map(|l| l.as_str());
        let source = filter.source.as_ref().map(EventSource::bucket);
        let key = filter.virtual_key_id.as_deref();
        let account = filter.account_id.as_deref();
        crate::read_tx(self.pool(), async |tx| {
            let items_sql = format!(
                "SELECT id, at, level, kind, server_id, vmcp_id, account_id, account_label, \
                        endpoint, virtual_key_id, virtual_key_display_id, duration_ms, outcome, \
                        message, detail \
                 FROM events \
                 WHERE at >= ?1 AND at < ?2 \
                   AND (?3 IS NULL OR level = ?3) \
                   AND (?4 IS NULL OR ({SOURCE_BUCKET}) = ?4) \
                   AND (?5 IS NULL OR virtual_key_id = ?5) \
                   AND (?6 IS NULL OR account_id = ?6) \
                 ORDER BY at DESC, id DESC LIMIT ?7"
            );
            let items = sqlx::query(&items_sql)
                .bind(&start)
                .bind(&end)
                .bind(level)
                .bind(source.as_deref())
                .bind(key)
                .bind(account)
                .bind(i64::from(filter.limit))
                .fetch_all(&mut **tx)
                .await
                .map_err(FmcpError::Database)?
                .iter()
                .map(event_from_row)
                .collect::<Result<Vec<_>, _>>()?;

            let counts_sql = format!(
                "SELECT COUNT(*) AS total, \
                        COALESCE(SUM(CASE WHEN (?3 IS NULL OR level = ?3) \
                                           AND (?4 IS NULL OR ({SOURCE_BUCKET}) = ?4) \
                                           AND (?5 IS NULL OR virtual_key_id = ?5) \
                                           AND (?6 IS NULL OR account_id = ?6) \
                                          THEN 1 ELSE 0 END), 0) AS filtered \
                 FROM events WHERE at >= ?1 AND at < ?2"
            );
            let counts = sqlx::query(&counts_sql)
                .bind(&start)
                .bind(&end)
                .bind(level)
                .bind(source.as_deref())
                .bind(key)
                .bind(account)
                .fetch_one(&mut **tx)
                .await
                .map_err(FmcpError::Database)?;
            let total: i64 = counts.try_get("total").map_err(FmcpError::Database)?;
            let filtered_total: i64 = counts.try_get("filtered").map_err(FmcpError::Database)?;

            // Level facet: ignores the level filter, respects source + key + account.
            let level_sql = format!(
                "SELECT level, COUNT(*) AS count FROM events \
                 WHERE at >= ?1 AND at < ?2 \
                   AND (?3 IS NULL OR ({SOURCE_BUCKET}) = ?3) \
                   AND (?4 IS NULL OR virtual_key_id = ?4) \
                   AND (?5 IS NULL OR account_id = ?5) \
                 GROUP BY level"
            );
            let mut levels = LevelFacets::default();
            for row in sqlx::query(&level_sql)
                .bind(&start)
                .bind(&end)
                .bind(source.as_deref())
                .bind(key)
                .bind(account)
                .fetch_all(&mut **tx)
                .await
                .map_err(FmcpError::Database)?
            {
                let level_text: String = row.try_get("level").map_err(FmcpError::Database)?;
                let level: EventLevel = level_text.parse().map_err(|_| {
                    FmcpError::Storage(format!("event row has unknown level: {level_text}"))
                })?;
                let count: i64 = row.try_get("count").map_err(FmcpError::Database)?;
                levels.add(level, count);
            }

            // Source facet: options are every source present in the day; counts
            // ignore the source filter but respect level + key + account.
            let source_options_sql = format!(
                "SELECT DISTINCT ({SOURCE_BUCKET}) AS source FROM events \
                 WHERE at >= ?1 AND at < ?2"
            );
            let source_counts_sql = format!(
                "SELECT ({SOURCE_BUCKET}) AS source, COUNT(*) AS count FROM events \
                 WHERE at >= ?1 AND at < ?2 \
                   AND (?3 IS NULL OR level = ?3) \
                   AND (?4 IS NULL OR virtual_key_id = ?4) \
                   AND (?5 IS NULL OR account_id = ?5) \
                 GROUP BY ({SOURCE_BUCKET})"
            );
            let mut source_buckets: BTreeMap<String, i64> = BTreeMap::new();
            for row in sqlx::query(&source_options_sql)
                .bind(&start)
                .bind(&end)
                .fetch_all(&mut **tx)
                .await
                .map_err(FmcpError::Database)?
            {
                let bucket: String = row.try_get("source").map_err(FmcpError::Database)?;
                source_buckets.insert(bucket, 0);
            }
            for row in sqlx::query(&source_counts_sql)
                .bind(&start)
                .bind(&end)
                .bind(level)
                .bind(key)
                .bind(account)
                .fetch_all(&mut **tx)
                .await
                .map_err(FmcpError::Database)?
            {
                let bucket: String = row.try_get("source").map_err(FmcpError::Database)?;
                let count: i64 = row.try_get("count").map_err(FmcpError::Database)?;
                source_buckets.insert(bucket, count);
            }
            let source_facets: Vec<SourceFacet> = source_buckets
                .into_iter()
                .map(|(source, count)| SourceFacet { source, count })
                .collect();

            // Virtual-key facet: options are every key id present in the day
            // with the newest row's display snapshot; counts ignore the key
            // filter but respect level + source + account.
            let key_options_sql = "SELECT virtual_key_id, virtual_key_display_id FROM events \
                 WHERE id IN (SELECT MAX(id) FROM events \
                              WHERE at >= ?1 AND at < ?2 AND virtual_key_id IS NOT NULL \
                              GROUP BY virtual_key_id)";
            let key_counts_sql = format!(
                "SELECT virtual_key_id, COUNT(*) AS count FROM events \
                 WHERE at >= ?1 AND at < ?2 AND virtual_key_id IS NOT NULL \
                   AND (?3 IS NULL OR level = ?3) \
                   AND (?4 IS NULL OR ({SOURCE_BUCKET}) = ?4) \
                   AND (?5 IS NULL OR account_id = ?5) \
                 GROUP BY virtual_key_id"
            );
            // One row per key: `id IN (MAX(id) GROUP BY key)` picks the newest
            // row per key without reading the day's other keyed rows.
            let mut key_labels: BTreeMap<String, String> = BTreeMap::new();
            for row in sqlx::query(key_options_sql)
                .bind(&start)
                .bind(&end)
                .fetch_all(&mut **tx)
                .await
                .map_err(FmcpError::Database)?
            {
                let id: String = row.try_get("virtual_key_id").map_err(FmcpError::Database)?;
                let label: Option<String> = row
                    .try_get("virtual_key_display_id")
                    .map_err(FmcpError::Database)?;
                if let Some(label) = label {
                    key_labels.insert(id, label);
                }
            }
            let mut key_counts: BTreeMap<String, i64> = BTreeMap::new();
            for row in sqlx::query(&key_counts_sql)
                .bind(&start)
                .bind(&end)
                .bind(level)
                .bind(source.as_deref())
                .bind(account)
                .fetch_all(&mut **tx)
                .await
                .map_err(FmcpError::Database)?
            {
                let id: String = row.try_get("virtual_key_id").map_err(FmcpError::Database)?;
                let count: i64 = row.try_get("count").map_err(FmcpError::Database)?;
                key_counts.insert(id, count);
            }
            let virtual_keys: Vec<VirtualKeyFacet> = key_labels
                .into_iter()
                .map(|(id, display_id)| {
                    let count = key_counts.get(&id).copied().unwrap_or(0);
                    VirtualKeyFacet {
                        id,
                        display_id,
                        count,
                    }
                })
                .collect();

            // Account facet: options are every account id present in the day
            // with the newest row's frozen label snapshot; counts ignore the
            // account filter but respect level + source + key.
            let account_options_sql = "SELECT account_id, account_label FROM events \
                 WHERE id IN (SELECT MAX(id) FROM events \
                              WHERE at >= ?1 AND at < ?2 AND account_id IS NOT NULL \
                              GROUP BY account_id)";
            let account_counts_sql = format!(
                "SELECT account_id, COUNT(*) AS count FROM events \
                 WHERE at >= ?1 AND at < ?2 AND account_id IS NOT NULL \
                   AND (?3 IS NULL OR level = ?3) \
                   AND (?4 IS NULL OR ({SOURCE_BUCKET}) = ?4) \
                   AND (?5 IS NULL OR virtual_key_id = ?5) \
                 GROUP BY account_id"
            );
            let mut account_labels: BTreeMap<String, String> = BTreeMap::new();
            for row in sqlx::query(account_options_sql)
                .bind(&start)
                .bind(&end)
                .fetch_all(&mut **tx)
                .await
                .map_err(FmcpError::Database)?
            {
                let id: String = row.try_get("account_id").map_err(FmcpError::Database)?;
                let label: Option<String> =
                    row.try_get("account_label").map_err(FmcpError::Database)?;
                if let Some(label) = label {
                    account_labels.insert(id, label);
                }
            }
            let mut account_counts: BTreeMap<String, i64> = BTreeMap::new();
            for row in sqlx::query(&account_counts_sql)
                .bind(&start)
                .bind(&end)
                .bind(level)
                .bind(source.as_deref())
                .bind(key)
                .fetch_all(&mut **tx)
                .await
                .map_err(FmcpError::Database)?
            {
                let id: String = row.try_get("account_id").map_err(FmcpError::Database)?;
                let count: i64 = row.try_get("count").map_err(FmcpError::Database)?;
                account_counts.insert(id, count);
            }
            let accounts: Vec<AccountFacet> = account_labels
                .into_iter()
                .map(|(id, label)| {
                    let count = account_counts.get(&id).copied().unwrap_or(0);
                    AccountFacet { id, label, count }
                })
                .collect();

            Ok(EventList {
                day: filter.day.clone(),
                total,
                filtered_total,
                items,
                facets: EventFacets {
                    level: levels,
                    source: source_facets,
                    virtual_key: virtual_keys,
                    account: accounts,
                },
            })
        })
        .await
    }

    /// Gateway request metrics for one UTC day (contracts §24). Lifecycle
    /// rows are excluded; p95 is nearest-rank over the day's durations.
    /// Both counters and the rank come from SQL, so a busy day costs two
    /// scalars instead of one row buffer per gateway request.
    pub async fn today_summary(&self, day: &str) -> Result<TodaySummary, FmcpError> {
        let (start, end) = day_bounds(day)?;
        let counts = sqlx::query(
            "SELECT COUNT(*) AS total, \
                    COALESCE(SUM(outcome = 'error'), 0) AS errors, \
                    COUNT(duration_ms) AS timed \
             FROM events WHERE kind = 'gateway' AND at >= ?1 AND at < ?2",
        )
        .bind(&start)
        .bind(&end)
        .fetch_one(&self.pool)
        .await
        .map_err(FmcpError::Database)?;
        let total: i64 = counts.try_get("total").map_err(FmcpError::Database)?;
        let errors: i64 = counts.try_get("errors").map_err(FmcpError::Database)?;
        let timed: i64 = counts.try_get("timed").map_err(FmcpError::Database)?;
        let rank = nearest_rank(usize::try_from(timed).unwrap_or(usize::MAX));
        let p95_ms = match rank {
            Some(offset) => sqlx::query_scalar::<_, i64>(
                "SELECT duration_ms FROM events \
                 WHERE kind = 'gateway' AND at >= ?1 AND at < ?2 \
                   AND duration_ms IS NOT NULL \
                 ORDER BY duration_ms ASC LIMIT 1 OFFSET ?3",
            )
            .bind(&start)
            .bind(&end)
            .bind(i64::try_from(offset).unwrap_or(i64::MAX))
            .fetch_optional(&self.pool)
            .await
            .map_err(FmcpError::Database)?,
            None => None,
        };
        Ok(TodaySummary {
            total,
            p95_ms,
            errors,
        })
    }

    /// Total rows currently stored.
    pub async fn count(&self) -> Result<i64, FmcpError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(&self.pool)
            .await
            .map_err(FmcpError::Database)
    }

    /// Delete every row with `at < cutoff` (RFC3339 UTC string); returns the
    /// number of rows removed. Age retention has no row-count cap.
    pub async fn prune_older_than(&self, cutoff: &str) -> Result<u64, FmcpError> {
        let result = sqlx::query("DELETE FROM events WHERE at < ?")
            .bind(cutoff)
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
    use fmcp_core::events::{EventKind, EventLevel, EventOutcome, GatewayContext, NewEvent};

    use super::*;

    async fn open_repo() -> (tempfile::TempDir, EventsRepo) {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open(&dir.path().join("test.db"))
            .await
            .unwrap();
        (dir, EventsRepo::new(store.pool().clone()))
    }

    fn ev(level: EventLevel, server: Option<&str>, message: &str) -> NewEvent {
        NewEvent::lifecycle(level, server.map(str::to_owned), message.to_owned(), None)
    }

    /// Seed one row with explicit columns (tests control `at` directly).
    struct Seed<'a> {
        at: &'a str,
        level: &'a str,
        kind: &'a str,
        server: Option<&'a str>,
        vmcp: Option<&'a str>,
        account: Option<(&'a str, &'a str)>,
        endpoint: Option<&'a str>,
        key: Option<(&'a str, &'a str)>,
        duration: Option<i64>,
        outcome: Option<&'a str>,
        message: &'a str,
    }

    impl<'a> Seed<'a> {
        fn lifecycle(
            at: &'a str,
            level: &'a str,
            server: Option<&'a str>,
            message: &'a str,
        ) -> Self {
            Self {
                at,
                level,
                kind: "lifecycle",
                server,
                vmcp: None,
                account: None,
                endpoint: None,
                key: None,
                duration: None,
                outcome: None,
                message,
            }
        }

        fn gateway(
            at: &'a str,
            level: &'a str,
            key: (&'a str, &'a str),
            duration: i64,
            outcome: &'a str,
            message: &'a str,
        ) -> Self {
            Self {
                at,
                level,
                kind: "gateway",
                server: None,
                vmcp: None,
                account: None,
                endpoint: None,
                key: Some(key),
                duration: Some(duration),
                outcome: Some(outcome),
                message,
            }
        }

        fn server(mut self, id: &'a str) -> Self {
            self.server = Some(id);
            self
        }

        fn vmcp(mut self, id: &'a str) -> Self {
            self.vmcp = Some(id);
            self
        }

        fn account(mut self, id: &'a str, label: &'a str) -> Self {
            self.account = Some((id, label));
            self
        }

        fn endpoint(mut self, endpoint: &'a str) -> Self {
            self.endpoint = Some(endpoint);
            self
        }
    }

    async fn seed(repo: &EventsRepo, row: Seed<'_>) {
        sqlx::query(
            "INSERT INTO events (at, level, kind, server_id, vmcp_id, account_id, \
             account_label, endpoint, virtual_key_id, virtual_key_display_id, duration_ms, \
             outcome, message) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(row.at)
        .bind(row.level)
        .bind(row.kind)
        .bind(row.server)
        .bind(row.vmcp)
        .bind(row.account.map(|a| a.0))
        .bind(row.account.map(|a| a.1))
        .bind(row.endpoint)
        .bind(row.key.map(|k| k.0))
        .bind(row.key.map(|k| k.1))
        .bind(row.duration)
        .bind(row.outcome)
        .bind(row.message)
        .execute(repo.pool())
        .await
        .unwrap();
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
        assert_eq!(first.kind, EventKind::Lifecycle);
        assert!(first.endpoint.is_none());
        assert!(first.virtual_key_id.is_none());
        let list = repo
            .list(&EventFilter {
                day: current_utc_day(),
                limit: 100,
                level: None,
                source: None,
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        let messages: Vec<&str> = list.items.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(messages, ["two", "one"], "newest first");
        assert_eq!(list.items[1].server_id.as_deref(), Some("srv-a"));
        assert_eq!(list.total, 2);
        assert_eq!(list.filtered_total, 2);
        assert!(list.items.iter().all(|e| e.kind == EventKind::Lifecycle));
        assert!(list.items.iter().all(|e| e.outcome.is_none()));
        let limited = repo
            .list(&EventFilter {
                day: current_utc_day(),
                limit: 1,
                level: None,
                source: None,
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(limited.items.len(), 1);
        assert_eq!(limited.items[0].message, "two");
        assert_eq!(limited.filtered_total, 2, "filtered_total ignores limit");
    }

    #[tokio::test]
    async fn gateway_rows_roundtrip_all_fields() {
        let (_d, repo) = open_repo().await;
        let ctx = GatewayContext {
            endpoint: EndpointKind::Vmcp,
            server_id: Some("srv-canva".into()),
            vmcp_id: Some("vmcp-design".into()),
            key_id: "key-1".into(),
            key_display_id: "fmk_…4f2a".into(),
        };
        let mut event = NewEvent::gateway(
            &ctx,
            EventLevel::Info,
            312,
            EventOutcome::Error,
            "tools/call failed: upstream unavailable",
        );
        event.account_id = Some("acct-canva-work".into());
        event.account_label = Some("Canva work".into());
        repo.append_gateway_batch(std::slice::from_ref(&event))
            .await
            .unwrap();
        let list = repo
            .list(&EventFilter {
                day: current_utc_day(),
                limit: 100,
                level: None,
                source: None,
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(list.items.len(), 1);
        let row = &list.items[0];
        assert_eq!(row.kind, EventKind::Gateway);
        assert_eq!(row.level, EventLevel::Info);
        assert_eq!(row.server_id.as_deref(), Some("srv-canva"));
        assert_eq!(row.vmcp_id.as_deref(), Some("vmcp-design"));
        assert_eq!(row.account_id.as_deref(), Some("acct-canva-work"));
        assert_eq!(row.account_label.as_deref(), Some("Canva work"));
        assert_eq!(row.endpoint, Some(EndpointKind::Vmcp));
        assert_eq!(row.virtual_key_id.as_deref(), Some("key-1"));
        assert_eq!(row.virtual_key_display_id.as_deref(), Some("fmk_…4f2a"));
        assert_eq!(row.duration_ms, Some(312));
        assert_eq!(row.outcome, Some(EventOutcome::Error));
        assert_eq!(row.message, "tools/call failed: upstream unavailable");
        assert_eq!(row.detail, None);

        let lifecycle = repo
            .append(&ev(EventLevel::Info, None, "connected"))
            .await
            .unwrap();
        let json = serde_json::to_value(&lifecycle).unwrap();
        assert_eq!(json["kind"], "lifecycle");
        for field in [
            "vmcp_id",
            "account_id",
            "account_label",
            "endpoint",
            "virtual_key_id",
            "virtual_key_display_id",
            "duration_ms",
            "outcome",
        ] {
            assert_eq!(json[field], serde_json::Value::Null, "{field} must be null");
        }
    }

    #[tokio::test]
    async fn list_envelope_facets_and_filters() {
        let (_d, repo) = open_repo().await;
        // Day = 2026-12-25. Mix: 2 keys, 3 servers, 1 vmcp, 1 union, 1 gateway,
        // one lifecycle row, plus a row on the previous and next day.
        let day = "2026-12-25";
        let at = |h: u32| format!("2026-12-25T{h:02}:00:00Z");
        seed(
            &repo,
            Seed::gateway(&at(1), "info", ("key-1", "fmk_…aaaa"), 10, "ok", "canva-1")
                .server("srv-canva")
                .endpoint("vmcp"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(&at(2), "info", ("key-1", "fmk_…aaaa"), 20, "ok", "canva-2")
                .server("srv-canva")
                .endpoint("vmcp"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(
                &at(3),
                "warn",
                ("key-2", "fmk_…bbbb"),
                30,
                "error",
                "notion-warn",
            )
            .server("srv-notion")
            .endpoint("vmcp"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(
                &at(4),
                "error",
                ("key-1", "fmk_…aaaa"),
                40,
                "error",
                "design-error",
            )
            .vmcp("vmcp-design")
            .endpoint("vmcp"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(
                &at(5),
                "debug",
                ("key-2", "fmk_…bbbb"),
                5,
                "ok",
                "union-debug",
            )
            .endpoint("union"),
        )
        .await;
        seed(
            &repo,
            Seed::lifecycle(&at(6), "info", Some("srv-linear"), "linear-lifecycle"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(
                &at(7),
                "error",
                ("key-1", "fmk_…cccc"),
                50,
                "error",
                "canva-newest",
            )
            .server("srv-canva")
            .endpoint("vmcp"),
        )
        .await;
        // Yesterday and tomorrow must stay out of the window.
        seed(
            &repo,
            Seed::gateway(
                "2026-12-24T23:59:59Z",
                "info",
                ("key-1", "fmk_…aaaa"),
                1,
                "ok",
                "yesterday",
            )
            .server("srv-canva")
            .endpoint("vmcp"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(
                "2026-12-26T00:00:00Z",
                "info",
                ("key-1", "fmk_…aaaa"),
                1,
                "ok",
                "tomorrow",
            )
            .server("srv-canva")
            .endpoint("vmcp"),
        )
        .await;

        let all = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: None,
                source: None,
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(all.day, day);
        assert_eq!(all.total, 7);
        assert_eq!(all.filtered_total, 7);
        assert_eq!(all.items.len(), 7);
        assert_eq!(all.items[0].message, "canva-newest", "newest first");
        assert_eq!(all.items[6].message, "canva-1");
        assert_eq!(all.facets.level.debug, 1);
        assert_eq!(all.facets.level.info, 3);
        assert_eq!(all.facets.level.warn, 1);
        assert_eq!(all.facets.level.error, 2);
        let sources: Vec<(&str, i64)> = all
            .facets
            .source
            .iter()
            .map(|f| (f.source.as_str(), f.count))
            .collect();
        assert_eq!(
            sources,
            vec![
                ("server:srv-canva", 3),
                ("server:srv-linear", 1),
                ("server:srv-notion", 1),
                ("union", 1),
                ("vmcp:vmcp-design", 1),
            ]
        );
        let keys: Vec<(&str, &str, i64)> = all
            .facets
            .virtual_key
            .iter()
            .map(|f| (f.id.as_str(), f.display_id.as_str(), f.count))
            .collect();
        assert_eq!(
            keys,
            vec![("key-1", "fmk_…cccc", 4), ("key-2", "fmk_…bbbb", 2),],
            "newest row's snapshot for the key id; lifecycle rows without a key are not options"
        );

        // level=error: two rows; level facet ignores the level filter, source
        // and key facets respect it.
        let errors = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: Some(EventLevel::Error),
                source: None,
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(errors.filtered_total, 2);
        assert_eq!(errors.total, 7);
        assert_eq!(
            errors
                .items
                .iter()
                .map(|e| e.message.as_str())
                .collect::<Vec<_>>(),
            vec!["canva-newest", "design-error"]
        );
        assert_eq!(
            errors.facets.level.error, 2,
            "level facet ignores level filter"
        );
        assert_eq!(errors.facets.level.info, 3);
        let error_sources: Vec<(&str, i64)> = errors
            .facets
            .source
            .iter()
            .map(|f| (f.source.as_str(), f.count))
            .collect();
        assert_eq!(
            error_sources,
            vec![
                ("server:srv-canva", 1),
                ("server:srv-linear", 0),
                ("server:srv-notion", 0),
                ("union", 0),
                ("vmcp:vmcp-design", 1),
            ],
            "options stay listed at 0 when level leaves none"
        );
        assert_eq!(
            errors
                .facets
                .virtual_key
                .iter()
                .map(|f| (f.id.as_str(), f.count))
                .collect::<Vec<_>>(),
            vec![("key-1", 2), ("key-2", 0)]
        );

        // source=server:srv-canva + level=error + key key-1: filtered to 1 row;
        // cross-filter rules per contract.
        let cross = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: Some(EventLevel::Error),
                source: Some(EventSource::Server("srv-canva".into())),
                virtual_key_id: Some("key-1".into()),
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(cross.filtered_total, 1);
        assert_eq!(cross.items[0].message, "canva-newest");
        assert_eq!(
            cross.facets.level.error, 1,
            "level ignores level, respects source+key"
        );
        assert_eq!(cross.facets.level.info, 2);
        let key_facets: Vec<(&str, i64)> = cross
            .facets
            .virtual_key
            .iter()
            .map(|f| (f.id.as_str(), f.count))
            .collect();
        // key facet ignores key filter, respects level+source: key-1 has 1
        // error on srv-canva; key-2 has none on error+srv-canva.
        assert_eq!(key_facets, vec![("key-1", 1), ("key-2", 0)]);

        // union and gateway buckets filter correctly.
        let union = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: None,
                source: Some(EventSource::Union),
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(union.filtered_total, 1);
        assert_eq!(union.items[0].message, "union-debug");
        let vmcp = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: None,
                source: Some(EventSource::Vmcp("vmcp-design".into())),
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(vmcp.filtered_total, 1);
        let gateway = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: None,
                source: Some(EventSource::Gateway),
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(
            gateway.filtered_total, 0,
            "no keyless gateway rows in this day"
        );

        // A key filter with no matching rows keeps options at 0.
        let none = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: None,
                source: Some(EventSource::Union),
                virtual_key_id: Some("key-1".into()),
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(none.filtered_total, 0);
        let level_sum = none.facets.level.debug
            + none.facets.level.info
            + none.facets.level.warn
            + none.facets.level.error;
        assert_eq!(level_sum, 0, "sum equals filtered_total on the level axis");
    }

    #[tokio::test]
    async fn account_identity_filter_and_facets_keep_frozen_labels() {
        let (_d, repo) = open_repo().await;
        let day = "2026-12-25";
        seed(
            &repo,
            Seed::gateway(
                "2026-12-25T01:00:00Z",
                "info",
                ("key-1", "fmk_…aaaa"),
                10,
                "ok",
                "first",
            )
            .server("srv-canva")
            .account("acct-a", "Canva old")
            .endpoint("server"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(
                "2026-12-25T02:00:00Z",
                "info",
                ("key-1", "fmk_…aaaa"),
                20,
                "ok",
                "second",
            )
            .server("srv-canva")
            .account("acct-a", "Canva work")
            .endpoint("server"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(
                "2026-12-25T03:00:00Z",
                "error",
                ("key-2", "fmk_…bbbb"),
                30,
                "error",
                "personal",
            )
            .server("srv-notion")
            .account("acct-b", "Canva personal")
            .endpoint("vmcp"),
        )
        .await;
        seed(
            &repo,
            Seed::lifecycle(
                "2026-12-25T04:00:00Z",
                "info",
                Some("srv-linear"),
                "lifecycle",
            ),
        )
        .await;

        let all = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: None,
                source: None,
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(all.total, 4);
        assert_eq!(all.filtered_total, 4);
        let newest = &all.items[0];
        assert_eq!(newest.kind, EventKind::Lifecycle);
        assert!(newest.account_id.is_none());
        assert!(newest.account_label.is_none());
        let canva = all
            .items
            .iter()
            .find(|e| e.message == "second")
            .expect("second row");
        assert_eq!(canva.account_id.as_deref(), Some("acct-a"));
        assert_eq!(canva.account_label.as_deref(), Some("Canva work"));
        let facets: Vec<(&str, &str, i64)> = all
            .facets
            .account
            .iter()
            .map(|f| (f.id.as_str(), f.label.as_str(), f.count))
            .collect();
        assert_eq!(
            facets,
            vec![("acct-a", "Canva work", 2), ("acct-b", "Canva personal", 1),],
            "newest row's frozen label per account; lifecycle rows are not options"
        );

        let filtered = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: None,
                source: None,
                virtual_key_id: None,
                account_id: Some("acct-a".into()),
            })
            .await
            .unwrap();
        assert_eq!(filtered.filtered_total, 2);
        assert_eq!(
            filtered
                .items
                .iter()
                .map(|e| e.message.as_str())
                .collect::<Vec<_>>(),
            vec!["second", "first"]
        );
        assert_eq!(filtered.facets.level.info, 2);
        assert_eq!(filtered.facets.level.error, 0);
        let account_counts: Vec<(&str, i64)> = filtered
            .facets
            .account
            .iter()
            .map(|f| (f.id.as_str(), f.count))
            .collect();
        assert_eq!(
            account_counts,
            vec![("acct-a", 2), ("acct-b", 1)],
            "account facet ignores the account filter"
        );

        let cross = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: Some(EventLevel::Error),
                source: None,
                virtual_key_id: None,
                account_id: Some("acct-a".into()),
            })
            .await
            .unwrap();
        assert_eq!(cross.filtered_total, 0);
        let cross_accounts: Vec<(&str, i64)> = cross
            .facets
            .account
            .iter()
            .map(|f| (f.id.as_str(), f.count))
            .collect();
        assert_eq!(
            cross_accounts,
            vec![("acct-a", 0), ("acct-b", 1)],
            "account facet respects level but not the account filter"
        );

        let missing = repo
            .list(&EventFilter {
                day: day.into(),
                limit: 100,
                level: None,
                source: None,
                virtual_key_id: None,
                account_id: Some("acct-missing".into()),
            })
            .await
            .unwrap();
        assert_eq!(missing.filtered_total, 0);
        assert_eq!(missing.facets.account.len(), 2);
    }

    #[tokio::test]
    async fn list_with_no_rows_is_zero_envelope() {
        let (_d, repo) = open_repo().await;
        let empty = repo
            .list(&EventFilter {
                day: "2026-12-25".into(),
                limit: 100,
                level: None,
                source: None,
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(empty.total, 0);
        assert_eq!(empty.filtered_total, 0);
        assert!(empty.items.is_empty());
        assert!(empty.facets.source.is_empty());
        assert!(empty.facets.virtual_key.is_empty());
        assert!(empty.facets.account.is_empty());
        assert_eq!(
            empty.facets.level,
            LevelFacets {
                debug: 0,
                info: 0,
                warn: 0,
                error: 0
            }
        );
    }

    #[tokio::test]
    async fn day_bounds_validate_and_span_utc_day() {
        assert_eq!(
            day_bounds("2026-12-25").unwrap(),
            (
                "2026-12-25T00:00:00Z".to_owned(),
                "2026-12-26T00:00:00Z".to_owned()
            )
        );
        assert_eq!(
            day_bounds("2026-12-31").unwrap(),
            (
                "2026-12-31T00:00:00Z".to_owned(),
                "2027-01-01T00:00:00Z".to_owned()
            )
        );
        for bad in [
            "2026-13-01",
            "2026-02-30",
            "25-12-2026",
            "2026-1-2",
            "",
            "2026-12-25T00:00:00Z",
        ] {
            assert!(day_bounds(bad).is_err(), "must reject {bad}");
        }
    }

    #[test]
    fn nearest_rank_p95_hand_lists() {
        assert_eq!(nearest_rank_p95(&mut []), None);
        assert_eq!(nearest_rank_p95(&mut [42]), Some(42));
        assert_eq!(nearest_rank_p95(&mut [10, 20, 30, 40]), Some(40));
        let mut ten: Vec<i64> = (1..=10).collect();
        assert_eq!(nearest_rank_p95(&mut ten), Some(10), "ceil(0.95*10)=10");
        let mut twenty: Vec<i64> = (1..=20).collect();
        assert_eq!(nearest_rank_p95(&mut twenty), Some(19), "ceil(0.95*20)=19");
        let mut unsorted = vec![50, 10, 40, 20, 30];
        assert_eq!(
            nearest_rank_p95(&mut unsorted),
            Some(50),
            "sorts before ranking"
        );
    }

    #[tokio::test]
    async fn today_summary_excludes_lifecycle_and_other_days() {
        let (_d, repo) = open_repo().await;
        // Empty day: zeros and null p95.
        let empty = repo.today_summary("2026-12-25").await.unwrap();
        assert_eq!(
            empty,
            TodaySummary {
                total: 0,
                p95_ms: None,
                errors: 0
            }
        );

        let day = "2026-12-25";
        // 20 gateway rows with durations 1..=20 (nearest-rank p95 = 19) and
        // 2 errors; plus a lifecycle row and a yesterday + tomorrow row.
        for i in 1..=20 {
            let at = format!("2026-12-25T{:02}:{:02}:00Z", i / 2, (i % 60));
            let outcome = if i <= 2 { "error" } else { "ok" };
            seed(
                &repo,
                Seed::gateway(&at, "info", ("k", "fmk_…dddd"), i, outcome, "m")
                    .server("srv-a")
                    .endpoint("server"),
            )
            .await;
        }
        seed(
            &repo,
            Seed::lifecycle("2026-12-25T12:00:00Z", "info", Some("srv-a"), "lifecycle"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(
                "2026-12-24T12:00:00Z",
                "error",
                ("k", "fmk_…dddd"),
                999,
                "error",
                "yesterday",
            )
            .server("srv-a")
            .endpoint("server"),
        )
        .await;
        seed(
            &repo,
            Seed::gateway(
                "2026-12-26T00:00:00Z",
                "error",
                ("k", "fmk_…dddd"),
                999,
                "error",
                "tomorrow",
            )
            .server("srv-a")
            .endpoint("server"),
        )
        .await;

        let summary = repo.today_summary(day).await.unwrap();
        assert_eq!(summary.total, 20, "lifecycle and other days excluded");
        assert_eq!(summary.errors, 2);
        assert_eq!(summary.p95_ms, Some(19));
    }

    #[tokio::test]
    async fn prune_older_than_deletes_only_the_old_row_among_18k() {
        let (_d, repo) = open_repo().await;
        let mut tx = repo.pool().begin().await.unwrap();
        for i in 0..18_000 {
            sqlx::query(
                "INSERT INTO events (at, level, kind, server_id, endpoint, virtual_key_id, \
                 virtual_key_display_id, duration_ms, outcome, message) \
                 VALUES ('2026-12-25T12:00:00Z', 'info', 'gateway', 'srv-a', 'server', \
                 'k', 'fmk_…dddd', 10, 'ok', ?)",
            )
            .bind(format!("same-day-{i}"))
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
        seed(
            &repo,
            Seed::lifecycle("2026-11-24T00:00:00Z", "info", None, "old"),
        )
        .await;
        assert_eq!(repo.count().await.unwrap(), 18_001);

        // now = 2026-12-25; cutoff = now - 30d, so the 31-day-old row goes
        // and every same-day row survives (no row-count cap).
        let removed = repo
            .prune_older_than(&retention_cutoff_rfc3339_for_tests(30))
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert_eq!(repo.count().await.unwrap(), 18_000);
        let old: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE message = 'old'")
            .fetch_one(repo.pool())
            .await
            .unwrap();
        assert_eq!(old, 0);
    }

    /// Fixed-clock cutoff helper so the prune test does not depend on the
    /// wall clock: 2026-12-25T12:00:00Z minus `days`.
    fn retention_cutoff_rfc3339_for_tests(days: i64) -> String {
        let now = time::PrimitiveDateTime::parse(
            "2026-12-25T12:00:00Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap()
        .assume_utc();
        (now - time::Duration::days(days))
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    }

    #[tokio::test]
    async fn migration_0016_preserves_rows_ids_and_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("pre-0016.db");
        let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}?mode=rwc", db.display()))
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../migrations/0008_event_log.sql"))
            .execute(&pool)
            .await
            .unwrap();
        for (id, at, level, server, message) in [
            (3, "2026-12-01T00:00:00Z", "info", Some("srv-a"), "first"),
            (7, "2026-12-02T00:00:00Z", "warn", None, "second"),
            (11, "2026-12-03T00:00:00Z", "error", Some("srv-b"), "third"),
        ] {
            sqlx::query(
                "INSERT INTO events (id, at, level, server_id, message, detail) \
                 VALUES (?, ?, ?, ?, ?, NULL)",
            )
            .bind(id)
            .bind(at)
            .bind(level)
            .bind(server)
            .bind(message)
            .execute(&pool)
            .await
            .unwrap();
        }
        sqlx::raw_sql(include_str!("../migrations/0016_event_telemetry.sql"))
            .execute(&pool)
            .await
            .unwrap();

        type LegacyRow = (i64, String, String, Option<String>, Option<String>);
        let rows: Vec<LegacyRow> =
            sqlx::query_as("SELECT id, level, kind, server_id, endpoint FROM events ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(rows.len(), 3, "every legacy row copied");
        assert_eq!(
            rows.iter().map(|r| r.0).collect::<Vec<_>>(),
            vec![3, 7, 11],
            "ids preserved"
        );
        assert!(rows.iter().all(|r| r.2 == "lifecycle"));
        assert!(rows.iter().all(|r| r.4.is_none()));
        assert_eq!(rows[0].3.as_deref(), Some("srv-a"));
        let seq: i64 = sqlx::query_scalar("SELECT seq FROM sqlite_sequence WHERE name = 'events'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            seq, 11,
            "sqlite_sequence stays at max(id) so ids never repeat"
        );

        // A new insert after migration continues past the old max id and
        // defaults to lifecycle.
        let new_id = sqlx::query(
            "INSERT INTO events (at, level, message) \
             VALUES ('2026-12-04T00:00:00Z', 'debug', 'after')",
        )
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();
        assert_eq!(new_id, 12);
        let kind: String = sqlx::query_scalar("SELECT kind FROM events WHERE id = 12")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(kind, "lifecycle", "kind defaults to lifecycle");

        // The rebuilt CHECK accepts debug and rejects unknown levels.
        let bad_level = sqlx::query(
            "INSERT INTO events (at, level, message) VALUES ('2026-12-04T00:00:00Z', 'trace', 'x')",
        )
        .execute(&pool)
        .await;
        assert!(bad_level.is_err(), "level CHECK rejects trace");
        let bad_kind = sqlx::query(
            "INSERT INTO events (at, level, kind, message) \
             VALUES ('2026-12-04T00:00:00Z', 'info', 'metrics', 'x')",
        )
        .execute(&pool)
        .await;
        assert!(bad_kind.is_err(), "kind CHECK rejects metrics");
        let bad_outcome = sqlx::query(
            "INSERT INTO events (at, level, kind, outcome, message) \
             VALUES ('2026-12-04T00:00:00Z', 'info', 'gateway', 'partial', 'x')",
        )
        .execute(&pool)
        .await;
        assert!(bad_outcome.is_err(), "outcome CHECK rejects partial");
        let bad_duration = sqlx::query(
            "INSERT INTO events (at, level, kind, duration_ms, message) \
             VALUES ('2026-12-04T00:00:00Z', 'info', 'gateway', -1, 'x')",
        )
        .execute(&pool)
        .await;
        assert!(bad_duration.is_err(), "duration CHECK rejects negative");
    }

    #[tokio::test]
    async fn old_named_column_select_and_insert_still_work() {
        let (_d, repo) = open_repo().await;
        // Old binary's named-column INSERT (pre-0016 columns only).
        sqlx::query(
            "INSERT INTO events (at, level, server_id, message, detail) \
             VALUES ('2026-12-25T00:00:00Z', 'info', 'srv-old', 'old-binary', NULL)",
        )
        .execute(repo.pool())
        .await
        .unwrap();
        // Old binary's named-column SELECT.
        type OldSelectRow = (i64, String, String, Option<String>, String, Option<String>);
        let rows: Vec<OldSelectRow> = sqlx::query_as(
            "SELECT id, at, level, server_id, message, detail FROM events \
             ORDER BY at DESC, id DESC LIMIT 10",
        )
        .fetch_all(repo.pool())
        .await
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].4, "old-binary");
        assert_eq!(rows[0].2, "info");
        // The new binary reads the same row as a lifecycle row with nulls.
        let list = repo
            .list(&EventFilter {
                day: "2026-12-25".into(),
                limit: 100,
                level: None,
                source: None,
                virtual_key_id: None,
                account_id: None,
            })
            .await
            .unwrap();
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].kind, EventKind::Lifecycle);
        assert_eq!(list.items[0].server_id.as_deref(), Some("srv-old"));
        assert!(list.items[0].outcome.is_none());
    }

    #[tokio::test]
    async fn source_parse_rejects_malformed_values() {
        assert_eq!(
            EventSource::parse("server:srv-1").unwrap().bucket(),
            "server:srv-1"
        );
        assert_eq!(
            EventSource::parse("vmcp:vmcp-1").unwrap().bucket(),
            "vmcp:vmcp-1"
        );
        assert_eq!(EventSource::parse("union").unwrap().bucket(), "union");
        assert_eq!(EventSource::parse("gateway").unwrap().bucket(), "gateway");
        for bad in ["server:", "vmcp:", "srv-1", "", "server", "UNION", "key:1"] {
            assert!(EventSource::parse(bad).is_none(), "must reject {bad}");
        }
    }
}
