//! Proxy-overhead benchmark (plan 03 task 9 / T22).
//!
//! Measures the layer-2 forwarding path against a direct connector
//! connection to the same in-process echo upstream, with matched
//! session lifecycles on both sides:
//!
//! - `direct_fresh_connect_call` / `layer2_fresh_session_call`: fresh
//!   connection per iteration (`Connector::connect` vs
//!   `UpstreamManager::session()`), one `call_tool`, close. This is the
//!   plan-03 "buat session() + call_tool" path.
//! - `direct_reused_call` / `layer2_reused_call`: one held session per
//!   side, repeated `call_tool` — the production shape (an inbound
//!   handler holds its layer-2 session for the client's whole session).
//!
//! Proxy overhead = mean(layer2) − mean(direct) within each pair;
//! accepted when the overhead mean < 2 ms (margin under the < 5 ms p99
//! spec target). Both paths share the rmcp client/server pair, so
//! transport artifacts are common-mode and cancel in the subtraction.
//! Since 2026-12-21 every listener (this bench's fixture and the
//! production binary) sets TCP_NODELAY, removing the ~40 ms
//! Nagle/delayed-ACK stall earlier recorded rows carried (their deltas
//! and paired-pass shapes stay valid). Results are recorded in the
//! repo README.
//!
//! Additionally the bench times PAIRED iterations (direct then layer-2
//! back-to-back) and reports the p50/p95/p99 of the per-pair overhead
//! distribution, failing loudly above the 5 ms p99 spec line. The mean
//! alone cannot support a p99 claim (/ship perf finding).

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use fmcp_core::crypto::Crypto;
use fmcp_mcp::auth::{InMemoryBackend, PendingAuthRegistry};
use fmcp_mcp::connect::{AuthSecrets, Connector, RelayClient};
use fmcp_mcp::fixture::spawn_echo_http;
use fmcp_mcp::fixture::test_support;
use fmcp_mcp::manager::ServerRepo;
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, Transport};
use tokio_util::sync::CancellationToken;

/// In-memory stand-in for `fmcp_store::McpServersRepo` (same shape as
/// `tests/manager.rs`): fmcp-mcp cannot depend on fmcp-store.
#[derive(Clone, Default)]
struct MemRepo {
    rec: Arc<std::sync::Mutex<Option<McpServerRecord>>>,
}

impl MemRepo {
    fn with(rec: McpServerRecord) -> Self {
        Self {
            rec: Arc::new(std::sync::Mutex::new(Some(rec))),
        }
    }
}

impl ServerRepo for MemRepo {
    async fn get(&self, id: &str) -> Result<Option<McpServerRecord>, fmcp_core::error::FmcpError> {
        Ok(self
            .rec
            .lock()
            .expect("repo lock")
            .as_ref()
            .filter(|r| r.id == id)
            .cloned())
    }

    async fn enabled(&self) -> Result<Vec<McpServerRecord>, fmcp_core::error::FmcpError> {
        Ok(self
            .rec
            .lock()
            .expect("repo lock")
            .as_ref()
            .filter(|r| r.enabled)
            .cloned()
            .into_iter()
            .collect())
    }

    async fn secrets(
        &self,
        rec: &McpServerRecord,
    ) -> Result<AuthSecrets, fmcp_core::error::FmcpError> {
        Ok(AuthSecrets {
            api_key: rec.auth_config.api_key.as_ref().map(|k| k.value.clone()),
            headers: rec.auth_config.headers.clone(),
        })
    }
}

fn record(url: String) -> McpServerRecord {
    McpServerRecord {
        id: "srv-1".into(),
        slug: "echo".into(),
        name: "Echo".into(),
        transport: Transport::StreamableHttp,
        url: Some(url),
        command: None,
        args: vec![],
        env: Default::default(),
        auth_mode: AuthMode::None,
        auth_config: AuthConfig::default(),
        enabled: true,
        created_at: "2026-12-09T00:00:00Z".into(),
        updated_at: "2026-12-09T00:00:00Z".into(),
        verified_at: None,
    }
}

fn bench_args() -> Option<serde_json::Map<String, serde_json::Value>> {
    serde_json::json!({ "text": "bench" }).as_object().cloned()
}

/// Echo upstream on its own runtime + OS thread (production shape:
/// FMCP and upstream are separate processes; avoids the bench runtime
/// starving the server under measurement).
fn spawn_server_own_runtime() -> (String, CancellationToken) {
    let ct = CancellationToken::new();
    let server_ct = ct.clone();
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("server runtime");
        rt.block_on(async move {
            let url = spawn_echo_http(server_ct, None).await;
            let _ = tx.send(url);
            std::future::pending::<()>().await
        });
    });
    (rx.recv().expect("server url"), ct)
}

fn proxy_overhead(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("bench runtime");

    let (url, _server_ct) = spawn_server_own_runtime();
    let rec = record(url);
    let manager = test_support::upstream_manager(
        MemRepo::with(rec.clone()),
        Arc::new(Crypto::from_raw_key([7u8; 32])),
        Arc::new(test_support::oauth_flow(
            InMemoryBackend::default(),
            PendingAuthRegistry::new(),
            None,
        )),
    );
    // Direct connections share one pooled client, mirroring the
    // manager's internal pool — the difference isolates layer-2
    // bookkeeping (repo read, session registry), not TLS/client setup.
    let shared_client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("shared bench client");

    // Held sessions for the reused pair.
    let direct_ct = CancellationToken::new();
    let direct_held = runtime
        .block_on(Connector::connect_with(
            &rec,
            &AuthSecrets::default(),
            direct_ct.clone(),
            RelayClient::new(),
            Some(shared_client.clone()),
            &[],
            None,
        ))
        .expect("direct held connect");
    let _direct_ct = direct_ct;
    let layer2_held = runtime
        .block_on(manager.session("bench-held", "srv-1", RelayClient::new()))
        .expect("layer-2 held session");

    let mut group = c.benchmark_group("proxy_overhead");

    group.bench_function("direct_reused_call_tool", |b| {
        b.iter(|| {
            let out = runtime
                .block_on(direct_held.call_tool("echo", bench_args()))
                .expect("direct call_tool");
            std::hint::black_box(out);
        });
    });
    group.bench_function("layer2_reused_call_tool", |b| {
        b.iter(|| {
            let out = runtime
                .block_on(layer2_held.call_tool("echo", bench_args()))
                .expect("layer-2 call_tool");
            std::hint::black_box(out);
        });
    });
    group.bench_function("direct_fresh_connect_call", |b| {
        b.iter(|| {
            let out = runtime.block_on(async {
                let conn = Connector::connect_with(
                    &rec,
                    &AuthSecrets::default(),
                    CancellationToken::new(),
                    RelayClient::new(),
                    Some(shared_client.clone()),
                    &[],
                    None,
                )
                .await
                .expect("direct connect");
                let out = conn
                    .call_tool("echo", bench_args())
                    .await
                    .expect("direct call_tool");
                conn.close().await;
                out
            });
            std::hint::black_box(out);
        });
    });
    group.bench_function("layer2_fresh_session_call", |b| {
        b.iter(|| {
            let out = runtime.block_on(async {
                let conn = manager
                    .session("bench-in", "srv-1", RelayClient::new())
                    .await
                    .expect("layer-2 session");
                let out = conn
                    .call_tool("echo", bench_args())
                    .await
                    .expect("layer-2 call_tool");
                conn.close().await;
                out
            });
            std::hint::black_box(out);
        });
    });
    group.finish();

    // Paired-percentile pass: alternate direct/layer-2 back-to-back so
    // per-pair deltas share transport conditions; report the overhead
    // distribution and enforce the spec's p99 < 5 ms line. This RUNS
    // (not just records) because the pair subtraction is the only
    // honest p99 source available to this bench.
    {
        let pairs = 100usize;
        let mut overheads_ms: Vec<f64> = Vec::with_capacity(pairs);
        for _ in 0..pairs {
            let t0 = std::time::Instant::now();
            let direct = runtime
                .block_on(direct_held.call_tool("echo", bench_args()))
                .expect("direct paired call");
            std::hint::black_box(direct);
            let direct_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let t1 = std::time::Instant::now();
            let layer2 = runtime
                .block_on(layer2_held.call_tool("echo", bench_args()))
                .expect("layer2 paired call");
            std::hint::black_box(layer2);
            let layer2_ms = t1.elapsed().as_secs_f64() * 1000.0;
            overheads_ms.push(layer2_ms - direct_ms);
        }
        overheads_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let pct = |p: f64| {
            let idx = ((p / 100.0) * (overheads_ms.len() as f64 - 1.0)).round() as usize;
            overheads_ms[idx.min(overheads_ms.len() - 1)]
        };
        let (p50, p95, p99) = (pct(50.0), pct(95.0), pct(99.0));
        eprintln!(
            "[proxy_overhead] paired overhead_ms p50={p50:.3} p95={p95:.3} p99={p99:.3} (n={pairs})"
        );
        assert!(
            p99 < 5.0,
            "proxy overhead p99 {p99:.3} ms breaches the 5 ms spec line"
        );
    }

    runtime.block_on(async {
        layer2_held.close().await;
        direct_held.close().await;
    });
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(100)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(10));
    targets = proxy_overhead
}
criterion_main!(benches);
