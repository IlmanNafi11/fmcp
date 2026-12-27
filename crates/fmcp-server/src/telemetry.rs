//! Gateway telemetry queue (contracts §25, ADR-011).
//!
//! The inbound handler calls [`GatewaySink::emit`] on the response path:
//! emission is a non-blocking `try_send` into a bounded `mpsc` channel
//! (capacity [`QUEUE_CAPACITY`]). One writer task drains batches into
//! [`EventsRepo::append_gateway_batch`]. A full queue drops the event,
//! increments [`Telemetry::dropped`] and logs a warning; it never blocks
//! the MCP response. The writer retries a failed batch on the next tick
//! and flushes queued events on [`Telemetry::shutdown`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fmcp_core::events::{GatewaySink, NewEvent};
use fmcp_store::EventsRepo;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

/// Bounded queue capacity (contracts §25: capacity 1024).
pub const QUEUE_CAPACITY: usize = 1024;

/// Maximum events written in one `append_gateway_batch` transaction.
const BATCH_MAX: usize = 256;

/// Pause between writer retry ticks after a SQLite error.
const RETRY_DELAY: Duration = Duration::from_millis(50);

/// Attempts to flush a pending batch during shutdown before dropping it.
const SHUTDOWN_ATTEMPTS: u32 = 3;

/// Minimum spacing of the dropped-event warning. A saturated queue drops in
/// bursts (one per response); the running count carries the volume, so the
/// log line only has to appear at a readable rate.
const DROP_WARN_INTERVAL: Duration = Duration::from_secs(1);

struct WriterHandle {
    shutdown: oneshot::Sender<()>,
    join: JoinHandle<()>,
}

/// Bounded queue sink plus the single writer task that drains it.
pub struct Telemetry {
    tx: mpsc::Sender<NewEvent>,
    dropped: Arc<AtomicU64>,
    /// When the drop warning last fired; see [`DROP_WARN_INTERVAL`].
    last_drop_warn: Mutex<Option<Instant>>,
    writer: Mutex<Option<WriterHandle>>,
}

impl Telemetry {
    /// Start the queue with the production capacity and writer task.
    pub fn new(repo: Arc<EventsRepo>) -> Self {
        Self::with_capacity(repo, QUEUE_CAPACITY)
    }

    /// Start the queue with an explicit capacity and writer task.
    pub fn with_capacity(repo: Arc<EventsRepo>, capacity: usize) -> Self {
        let (telemetry, rx) = Self::channel(capacity);
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let join = tokio::spawn(writer_loop(repo, rx, shutdown_rx));
        *telemetry
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(WriterHandle {
            shutdown: shutdown_tx,
            join,
        });
        telemetry
    }

    /// A sink over a fresh bounded queue with no writer task. The caller
    /// owns the receiver and either drains it or holds it undrained to
    /// exercise the full-queue drop path.
    pub fn channel(capacity: usize) -> (Self, mpsc::Receiver<NewEvent>) {
        let (tx, rx) = mpsc::channel(capacity.max(1));
        (
            Self {
                tx,
                dropped: Arc::new(AtomicU64::new(0)),
                last_drop_warn: Mutex::new(None),
                writer: Mutex::new(None),
            },
            rx,
        )
    }

    /// Events dropped because the queue was full or the writer stopped.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Signal the writer to flush everything queued and wait for it to
    /// finish. Idempotent: a second call sees no writer handle.
    pub async fn shutdown(&self) {
        let handle = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(handle) = handle {
            let _ = handle.shutdown.send(());
            if let Err(err) = handle.join.await {
                tracing::warn!(error = %err, "gateway telemetry writer task failed");
            }
        }
    }

    /// Enqueue one event without awaiting. A full queue or stopped writer
    /// drops it and bumps [`Self::dropped`] with a warning.
    pub fn emit(&self, event: NewEvent) {
        let Err(err) = self.tx.try_send(event) else {
            return;
        };
        // A full queue and a stopped writer are the same loss to the caller;
        // both count, and both share the rate-limited warning.
        let dropped = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
        let now = Instant::now();
        let mut last = self
            .last_drop_warn
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if last.is_none_or(|at| now.duration_since(at) >= DROP_WARN_INTERVAL) {
            *last = Some(now);
            match err {
                mpsc::error::TrySendError::Full(_) => {
                    tracing::warn!(dropped, "gateway telemetry queue full; events dropped");
                }
                mpsc::error::TrySendError::Closed(_) => {
                    tracing::warn!(dropped, "gateway telemetry writer stopped; events dropped");
                }
            }
        }
    }
}

impl GatewaySink for Telemetry {
    fn emit(&self, event: NewEvent) {
        Telemetry::emit(self, event);
    }
}

/// Drain the queue in batches until shutdown or all senders drop. A failed
/// SQLite batch stays pending and is retried on the next tick; shutdown
/// drains what remains, bounded by [`SHUTDOWN_ATTEMPTS`] on write errors.
async fn writer_loop(
    repo: Arc<EventsRepo>,
    mut rx: mpsc::Receiver<NewEvent>,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut pending: Vec<NewEvent> = Vec::new();
    let mut closing = false;
    let mut shutdown_attempts: u32 = 0;
    loop {
        if pending.is_empty() && !closing {
            tokio::select! {
                biased;
                _ = &mut shutdown => { closing = true; }
                ev = rx.recv() => match ev {
                    Some(event) => pending.push(event),
                    None => { closing = true; }
                }
            }
        }
        while pending.len() < BATCH_MAX {
            match rx.try_recv() {
                Ok(event) => pending.push(event),
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    closing = true;
                    break;
                }
            }
        }
        if pending.is_empty() {
            if closing {
                break;
            }
            continue;
        }
        match repo.append_gateway_batch(&pending).await {
            Ok(_) => {
                pending.clear();
                shutdown_attempts = 0;
            }
            Err(err) => {
                if closing {
                    shutdown_attempts += 1;
                    if shutdown_attempts >= SHUTDOWN_ATTEMPTS {
                        tracing::warn!(
                            error = %err,
                            dropped = pending.len(),
                            "gateway telemetry flush failed during shutdown; dropping batch"
                        );
                        pending.clear();
                    } else {
                        tracing::warn!(
                            error = %err,
                            pending = pending.len(),
                            "gateway telemetry write failed during shutdown; retrying"
                        );
                        tokio::time::sleep(RETRY_DELAY).await;
                    }
                } else {
                    tracing::warn!(
                        error = %err,
                        pending = pending.len(),
                        "gateway telemetry write failed; retrying"
                    );
                    tokio::time::sleep(RETRY_DELAY).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fmcp_core::events::{EndpointKind, EventLevel, EventOutcome, GatewayContext, NewEvent};
    use fmcp_store::Store;
    use std::time::Instant;

    fn event(message: &str) -> NewEvent {
        let ctx = GatewayContext {
            endpoint: EndpointKind::Union,
            server_id: None,
            vmcp_id: None,
            key_id: "key-1".into(),
            key_display_id: "fmk_…4f2a".into(),
        };
        NewEvent::gateway(&ctx, EventLevel::Info, 1, EventOutcome::Ok, message)
    }

    async fn repo() -> (tempfile::TempDir, Arc<EventsRepo>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
        (dir, Arc::new(EventsRepo::new(store.pool().clone())))
    }

    #[tokio::test]
    async fn telemetry_full_queue_drops_without_blocking() {
        let (telemetry, _undrained_rx) = Telemetry::channel(1);
        let started = Instant::now();
        for i in 0..5 {
            telemetry.emit(event(&format!("e{i}")));
        }
        assert_eq!(telemetry.dropped(), 4, "one fits, four drop");
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "emission must not block: {:?}",
            started.elapsed()
        );
    }

    /// Counts the `INSERT INTO events` statements sqlx executes while armed.
    /// sqlx runs its statements on the pool's worker thread, so this has to
    /// be the process-wide subscriber; arming keeps other tests' statements
    /// out of the window.
    #[derive(Clone, Default)]
    struct QuerySpy {
        armed: Arc<std::sync::atomic::AtomicBool>,
        inserts: Arc<std::sync::atomic::AtomicUsize>,
    }

    struct StatementField<'a>(&'a mut Option<String>);

    impl tracing::field::Visit for StatementField<'_> {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            if field.name() == "db.statement" {
                *self.0 = Some(value.to_owned());
            }
        }

        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "db.statement" {
                *self.0 = Some(format!("{value:?}"));
            }
        }
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for QuerySpy {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if !self.armed.load(Ordering::Relaxed) || event.metadata().target() != "sqlx::query" {
                return;
            }
            let mut statement = None;
            event.record(&mut StatementField(&mut statement));
            if statement.is_some_and(|sql| sql.contains("INSERT INTO events")) {
                self.inserts.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Captures `warn!` messages from `telemetry` so the drop-warning rate
    /// can be asserted.
    #[derive(Clone, Default)]
    struct WarnCounter(Arc<std::sync::atomic::AtomicUsize>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for WarnCounter {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let meta = event.metadata();
            if meta.target() == "fmcp_server::telemetry" && *meta.level() == tracing::Level::WARN {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// N11: a full batch is ONE multi-row INSERT inside one transaction. One
    /// statement per event meant 256 autocommit writes per flush tick.
    #[tokio::test]
    async fn telemetry_batch_is_one_insert_for_256_events() {
        static SPY_INSTALLED: std::sync::Once = std::sync::Once::new();
        let spy = QuerySpy::default();
        SPY_INSTALLED.call_once(|| {
            let subscriber = tracing_subscriber::layer::SubscriberExt::with(
                tracing_subscriber::registry(),
                spy.clone(),
            );
            // A subscriber another test installed first would leave this
            // spy silent; no other unit test installs one.
            tracing::subscriber::set_global_default(subscriber).expect("query spy subscriber");
        });
        let (_dir, repo) = repo().await;
        let telemetry = Telemetry::with_capacity(repo.clone(), BATCH_MAX);
        for i in 0..BATCH_MAX {
            telemetry.emit(event(&format!("one-insert-{i}")));
        }
        spy.armed.store(true, Ordering::Relaxed);
        telemetry.shutdown().await;
        spy.armed.store(false, Ordering::Relaxed);
        assert_eq!(repo.count().await.unwrap(), BATCH_MAX as i64);
        assert_eq!(
            spy.inserts.load(Ordering::Relaxed),
            1,
            "{BATCH_MAX} queued events flush as one INSERT"
        );
    }

    /// M5: a saturated queue drops events continuously; the warning must
    /// report the running total at most once per second, not once per drop.
    #[tokio::test]
    async fn telemetry_drops_warn_once_per_second_and_count_every_drop() {
        let counter = WarnCounter::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            counter.clone(),
        );
        let _guard = tracing::subscriber::set_default(subscriber);
        let (telemetry, _undrained_rx) = Telemetry::channel(1);
        telemetry.emit(event("fills the queue"));
        for _ in 0..1000 {
            telemetry.emit(event("dropped"));
        }
        assert_eq!(telemetry.dropped(), 1000, "every drop is counted");
        assert_eq!(
            counter.0.load(Ordering::Relaxed),
            1,
            "1000 drops inside one second log one warning"
        );
    }

    #[tokio::test]
    async fn telemetry_writer_batches_and_flushes_on_shutdown() {
        let (_dir, repo) = repo().await;
        let telemetry = Telemetry::with_capacity(repo.clone(), 64);
        for i in 0..10 {
            telemetry.emit(event(&format!("batch-{i}")));
        }
        assert_eq!(telemetry.dropped(), 0);
        telemetry.shutdown().await;
        assert_eq!(repo.count().await.unwrap(), 10, "all queued rows flushed");
        let page = repo
            .list(&fmcp_store::events::EventFilter {
                day: fmcp_store::events::current_utc_day(),
                limit: 100,
                level: None,
                source: None,
                virtual_key_id: None,
            })
            .await
            .unwrap();
        assert!(page.items.iter().any(|e| e.message == "batch-0"));
    }
}
