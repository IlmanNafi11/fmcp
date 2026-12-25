# 11. Record gateway requests as event rows with a frozen virtual-key snapshot and 30-day age retention

- Status: accepted
- Date: 2026-12-25
- Deciders: @IlmanNafi11 (project owner)
- Related: [contracts.md](../contracts.md) §23, §24, §25; [data.md](../data.md) → Events; Straye `specs/logs.md`, `specs/dashboard.md`; `crates/fmcp-core/src/events.rs`, `crates/fmcp-store/src/events.rs`, `crates/fmcp-mcp/src/inbound/handler.rs`

## Context

The Logs page must show a masked virtual key per row and the Dashboard must show `Requests today` with `p95` and error rate, both computed from persisted data. Today `events` only holds supervisor lifecycle rows (`info|warn|error`, optional `server_id`, message, detail); it has no key attribution, no duration, no outcome, no `debug` level, and retention keeps only the newest 10,000 rows regardless of age. Straye's Logs copy promises "Logs are kept for 30 days, then dropped." The owner answered `telemetry: gateway_events_and_metrics` — add gateway request events at `/mcp` and `/mcp/<slug>` and keep lifecycle events, with both screens reading the same persisted rows — and `key_identity: snapshot_id_and_label` — store the key id plus the `display_id` label frozen at emit time so revoked or deleted keys keep their mask. `fmcp-mcp` cannot depend on `fmcp-store`; events cross that boundary through `fmcp_core::events::EventSink`.

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| Extend `events` with gateway rows, key snapshot, duration/outcome/debug; bounded queue writer; 30-day age prune (chosen) | Rebuild `events` in migration `0016`; `fmcp-mcp` emits per MCP request via `EventSink`; `mount.rs` supplies key/endpoint context and emits post-auth 403; Dashboard aggregates today's rows | Table rebuild migration; ~20k rows/day volume; queue can drop under pressure | Queue drops make `Requests today` a lower bound; p95 over raw rows costs a sort bounded by one day | Yes with a down migration; data loss only for debug/gateway rows on downgrade |
| Separate `gateway_metrics` aggregate table, keep `events` lifecycle-only | Per-minute rollups for Dashboard; Logs key column only on lifecycle events that carry a key | New writer + rollup schema; Logs still lacks request rows | Dashboard and Logs would not read the same persisted data (contradicts owner answer); p95 from rollups is approximate; two retention policies | Yes |
| In-memory counters for Dashboard, sampled logs | Keep counters in the server process; sample Logs rows | Smallest schema change | Counters reset on restart; Logs and Dashboard disagree; sampling hides errors; contradict owner answer | Yes |
| HTTP middleware-only capture of route + status | Measure the request in `mount.rs` without handler knowledge | No handler change | Cannot name the tool, distinguish excluded from unlisted, or attribute the upstream server; counting SSE GETs would inflate requests; contradicts owner answer's `message`/`target` fields | Yes |

## Decision

`events` becomes the single persisted source for both screens. Migration `0016_event_telemetry.sql` rebuilds it with `kind` (`lifecycle|gateway`), `level` including `debug`, `vmcp_id`, `endpoint`, `virtual_key_id`, `virtual_key_display_id`, `duration_ms` and `outcome`; existing rows copy as `lifecycle` with null telemetry fields. Gateway rows are emitted once per authenticated MCP request (`initialize`, `tools/list`, `tools/call`) by `fmcp-mcp`'s inbound handler, using the `GatewayContext` (key id, `display_id`, endpoint kind, target ids) that `mount.rs` stamps from the authenticated key; a post-auth `403 forbidden` is emitted by `mount.rs`; `401` and host rejections emit none. Events go through a bounded `try_send` queue (capacity 1024) drained by one writer task in `fmcp-server`; a full queue drops the row with a counter and warning, and the request path never awaits the writer. `EventSink` keeps its single `append` method with constructors on `NewEvent`; `AuthenticatedKey` gains `display_id` (a non-secret UUID-derived label). Retention becomes age-based: rows older than 30 days are deleted at boot and on a cadence, and the 10,000-row cap is removed. `GET /api/events` (§23) returns one UTC day's rows, totals and cross-filtered facet counts; `GET /api/dashboard/summary` (§24) computes the four cards from the same repos.

## Consequences

- Easier: the Logs VIRTUAL KEY column, the Server/Virtual key filter menus and the Dashboard `Requests today`/`p95`/error-rate all read one table with one retention rule; lifecycle events stay untouched; `fmcp-mcp` remains free of `fmcp-store`; the SPA performs no metric aggregation.
- Harder: the migration is a table rebuild with id/sequence preservation, not an additive `ALTER`; at 20k requests/day the table grows ~16 MB/day before pruning and `p95` sorts one day of durations, so the day+kind index is required; queue drops are accepted as a lower bound and must be observable (counter + warning log); debug rows from a new binary cannot be read by a pre-0016 binary, so rollback drops them; the bound between `mount.rs` and `fmcp-mcp` grows (`GatewayContext` extension + telemetry sink on inbound deps).
- Forbidden: a second metrics table or in-memory counter as an authority for Dashboard numbers; storing any token, hash or token tail on an event; emitting from both middleware and handler for the same authenticated request; blocking the MCP response on the event writer; a row-count retention cap; seeding events for the empty state.
- Check: store tests assert the rebuilt CHECK, `sqlite_sequence` preservation, gateway/lifecycle invariant, snapshot survival after rotate/revoke/delete, 30-day prune on an 18k-row same-day fixture, and nearest-rank p95 against hand-computed lists; route tests assert exactly one row per authenticated request, zero on 401, one on post-auth 403, and that a full queue/stalled writer never delays the response; handler tests assert the §23 envelope/facets and §24 DTO agree with the list endpoints; `plan.md` lists the proof commands.

## Rejected options

- **Separate `gateway_metrics` store**: violates the owner's "same persisted data" answer and splits retention and p95 semantics across two systems.
- **In-memory counters with sampled logs**: numbers reset on restart, disagree with Logs and hide error rows.
- **HTTP middleware-only capture**: cannot produce tool names, excluded-vs-unlisted messages or upstream attribution, and inflates request counts with transport lifecycle GETs.
