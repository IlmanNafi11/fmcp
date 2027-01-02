//! N11: the telemetry writer's batch write. One test per binary, so the
//! process-wide statement log holds this test's statements only.

use fmcp_core::events::{EndpointKind, EventLevel, EventOutcome, GatewayContext, NewEvent};
use fmcp_server::telemetry::Telemetry;
use fmcp_store::{EventsRepo, Store};

#[path = "support/query_log.rs"]
mod query_log;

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

/// N11: a full writer tick is ONE multi-row INSERT inside one transaction.
/// A row per statement meant 256 autocommit writes per flush — one WAL
/// commit each — for every burst of gateway traffic.
#[tokio::test]
async fn a_full_telemetry_batch_writes_one_insert() {
    let _serial = query_log::exclusive().await;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    let repo = std::sync::Arc::new(EventsRepo::new(store.pool().clone()));
    let telemetry = Telemetry::with_capacity(repo.clone(), 256);
    for i in 0..256 {
        telemetry.emit(event(&format!("one-insert-{i}")));
    }
    query_log::log().clear();
    telemetry.shutdown().await;
    // Drain: the last INSERT is logged when its future resolves, which can
    // trail the writer task's exit.
    query_log::log().settled_count("").await;

    assert_eq!(repo.count().await.unwrap(), 256, "every queued event lands");
    let inserts: Vec<String> = query_log::log()
        .sql()
        .into_iter()
        .filter(|q| q.contains("INSERT INTO events"))
        .collect();
    // The writer flushes whatever the queue holds per tick, so a burst may
    // land in a couple of ticks; each tick is still ONE statement carrying
    // its whole batch, never one statement per event.
    let rows: usize = inserts
        .iter()
        .map(|insert| {
            insert
                .matches("(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                .count()
        })
        .sum();
    assert_eq!(rows, 256, "every event is in exactly one INSERT tuple");
    // Before N11 this was 256 statements, one per event. The tick size
    // depends on how far the emit loop ran ahead of the writer, so the cap
    // is generous; the regression it catches is orders of magnitude away.
    assert!(
        (1..=8).contains(&inserts.len()),
        "256 events must cost a few statements, not one per event: {}",
        inserts.len()
    );
}
