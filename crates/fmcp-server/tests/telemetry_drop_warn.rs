//! M5: the telemetry drop-warning rate. One test per binary: the rate
//! limit is proven by capturing `warn!` events through a per-thread
//! subscriber, and a parallel test thread with no subscriber clamps the
//! process-wide callsite interest and silently hides the warning.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use fmcp_core::events::{EndpointKind, EventLevel, EventOutcome, GatewayContext, NewEvent};
use fmcp_server::telemetry::Telemetry;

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

/// Captures `warn!` messages from `telemetry` so the drop-warning rate
/// can be asserted.
#[derive(Clone, Default)]
struct WarnCounter(Arc<AtomicUsize>);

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
