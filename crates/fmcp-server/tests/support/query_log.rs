//! Shared `sqlx::query` counter for the route tests that assert a bounded
//! number of statements (audit N2/N3: the polled reads must not query per
//! row).
//!
//! sqlx emits its query event on the pool's worker thread, so a thread-local
//! subscriber never sees it: the subscriber has to be the process-wide one,
//! and every test that shares the binary must hold [`serial`] so only the
//! counting test's own statements reach [`log`].
//!
//! `pub` everywhere so each including test binary reads as many helpers as it
//! uses without a dead-code warning.

use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::Duration;

/// One logged statement: its SQL and how many rows it returned.
pub type LoggedQuery = (String, u64);

/// Every `sqlx::query` statement text this test process executes.
#[derive(Clone, Default)]
pub struct QueryLog(Arc<Mutex<Vec<LoggedQuery>>>);

static QUERY_LOG: LazyLock<QueryLog> = LazyLock::new(QueryLog::default);
static QUERY_LOG_INSTALLED: Once = Once::new();
static TEST_LOCK: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(Default::default);

/// Serialises this binary's tests so only the counting test's own queries
/// reach the process-wide log.
pub async fn serial() -> tokio::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().await
}

/// Installs the counting subscriber once and returns a guard that keeps this
/// test's queries as the only ones in the log.
pub async fn exclusive() -> tokio::sync::MutexGuard<'static, ()> {
    let guard = serial().await;
    QUERY_LOG_INSTALLED.call_once(|| {
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            QUERY_LOG.clone(),
        );
        tracing::subscriber::set_global_default(subscriber).expect("query log subscriber");
    });
    guard
}

/// The process-wide log installed by [`exclusive`].
pub fn log() -> &'static QueryLog {
    &QUERY_LOG
}

impl QueryLog {
    /// Never panics on a poisoned mutex: this runs on sqlx's worker thread,
    /// where a panic would take the connection pool down with it.
    pub fn entries(&self) -> std::sync::MutexGuard<'_, Vec<LoggedQuery>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn clear(&self) {
        self.entries().clear();
    }

    pub fn sql(&self) -> Vec<String> {
        self.entries().iter().map(|(sql, _)| sql.clone()).collect()
    }

    pub fn count_containing(&self, needle: &str) -> usize {
        self.entries()
            .iter()
            .filter(|(sql, _)| sql.contains(needle))
            .count()
    }

    /// Statement count once the pool's worker threads have logged everything
    /// the finished request ran. sqlx logs when the statement finishes, on the
    /// worker thread, so a query's event can trail its result by a moment.
    pub async fn settled_count(&self, needle: &str) -> usize {
        let mut last = self.count_containing(needle);
        let mut stable = 0;
        while stable < 20 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let now = self.count_containing(needle);
            if now == last {
                stable += 1;
            } else {
                stable = 0;
                last = now;
            }
        }
        last
    }
}

struct FieldCapture<'a> {
    statement: &'a mut Option<String>,
    summary: &'a mut Option<String>,
    rows: &'a mut u64,
}

impl tracing::field::Visit for FieldCapture<'_> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "db.statement" => *self.statement = Some(value.to_owned()),
            "summary" => *self.summary = Some(value.to_owned()),
            _ => {}
        }
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "rows_returned" {
            *self.rows = value;
        }
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        if field.name() == "rows_returned" {
            *self.rows = u64::try_from(value).unwrap_or(0);
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let rendered = format!("{value:?}");
        match field.name() {
            "db.statement" => *self.statement = Some(rendered),
            "summary" => *self.summary = Some(rendered),
            _ => {}
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for QueryLog {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        let mut statement = None;
        let mut summary = None;
        let mut rows = 0;
        event.record(&mut FieldCapture {
            statement: &mut statement,
            summary: &mut summary,
            rows: &mut rows,
        });
        let sql = statement
            .filter(|s| !s.is_empty())
            .or(summary)
            .unwrap_or_default();
        self.entries().push((sql, rows));
    }
}
