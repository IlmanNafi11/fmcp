# Performance ledger

Baseline numbers live in `README.md` (Benchmarks); this file records the
verdicts, including reverted attempts, so dead ideas do not return.

| Date | Idea | Baseline → result | Verdict | Why |
|------|------|-------------------|---------|-----|
| 2026-12-21 | `TCP_NODELAY` on every axum listener (`main.rs`, fixtures, benches) | inbound tool call 42.1 → 0.50 ms mean (p99 47.9 → 7.8 ms at 10 clients); `proxy_overhead` paired p99 −39.5 ms (sign meaningless, both sides stalled) → 0.11–2.20 ms | kept | Limiter was server-side Nagle + peer delayed ACK: `axum::serve` on a raw `TcpListener` never sets `TCP_NODELAY` (only its convenience constructors do; `ListenerExt::tap_io` is the seam). reqwest (layer-2 client) already defaulted to `nodelay = true`, so only inbound responses stalled. |

## Guard

The `proxy_overhead` paired pass runs on every bench invocation and fails
loudly above the 5 ms p99 spec line; the bench stays manual-only
(`.github/workflows/bench.yml`, `workflow_dispatch`) per `CONSTRAINTS.md`
— criterion numbers are runner-noise-sensitive, so the guard runs when a
perf question is open, not per CI build.

## Measurement notes

- Before/after measured at HEAD-style release benches, alternating rounds
  (before ×3: 2026-12-21 morning, load average 0.87–1.02; after ×4), so
  warmup and drift favoured neither side.
- Pre-fix rows in README carry the ~40 ms stall; their paired/delta shapes
  remain valid. Post-fix rows quote absolute numbers directly.
- `inbound_e2e` before numbers were re-measured at HEAD the same day
  (42.0–43.2 ms across groups), matching the 2026-12-14 recorded rows;
  the fix, not drift, produced the after numbers.
