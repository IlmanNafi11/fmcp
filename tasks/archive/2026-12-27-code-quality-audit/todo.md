# Todo: Close every finding of the 2026-12-27 code-quality audit

Source of truth: `docs/audits/2026-12-27-code-quality-audit.md` (69 findings at `c1ae98a`).
Plan: `tasks/plan.md`. Previous pass archived at `tasks/archive/2026-12-25-logs-dashboard-page/`.

Rules: `CONSTRAINTS.md` not weakened; no suppression/stub comments; rmcp only in `fmcp-mcp`; one commit per unit with its `decisions.tsv` rows; a red check stops the next unit.

## Checkpoint log

Each checkpoint: `bash scripts/verify.sh` (or `SKIP_SEMGREP=1` rerun on unchanged lint config, recorded) plus `cargo test --workspace` and `cd ui && npm test && npm run test:components`. A failure is repaired in the unit that introduced it before the next unit starts.

## Phase 0: Gate credibility and the reset defect

- [x] U0: Dead upstream classifies as `Unavailable`; the three fixtures are deterministic

  **Audit:** O4

  **Does:** records K1 in `docs/architecture/constraints.md`, makes `map_init_error`/`classify_http_status` require an observed 401/403 before `AuthRequired`, proves the closed-port classification (a connect against a dropped port whose number contains `401` must classify `Unavailable`, `crates/fmcp-mcp/src/connect.rs:1140`), and replaces cancel-mid-flight in the three fixtures with accept-then-close listeners (`fixture::Gate`) re-run 100× in-test as stop/connect/resume cycles (`dead_upstream_is_unavailable_across_100_stops`, `crates/fmcp-mcp/tests/manager.rs:487`; `crates/fmcp-server/tests/events_routes.rs:1032`). Plan note: the original K1 wording (a 100× loop over `connect_with_oauth` against a closed port) shipped as the single closed-port connect plus the 100× gate cycle, because after the fixture rework a closed port no longer models the race the unit was proving.

  **Done when:** the closed-port connect classifies `Unavailable` (`connect.rs:1140`); `telemetry_upstream_failure_is_error_with_stable_category_only` observes `upstream unavailable`; both `manager.rs` tests reach `Reconnecting` without the re-auth status; `dead_upstream_is_unavailable_across_100_stops` never sees a non-`Unavailable` across its 100 cycles; `for i in $(seq 10); do cargo test --workspace; done` exits zero.

  **Proof:** `for i in $(seq 10); do cargo test --workspace || exit 1; done; echo "o4: 10/10 green"`

  **Touches:** `crates/fmcp-mcp/src/connect.rs`, `crates/fmcp-mcp/tests/manager.rs`, `crates/fmcp-server/tests/events_routes.rs`, `docs/architecture/constraints.md`

  **Depends on:** —

  **Result:** classification is evidence-only (`connect.rs` maps `AuthRequired` from an observed 401/403, downcast status or the transport's auth variant), and the three fixtures no longer cancel a listener mid-flight. `fixture::Gate`/`serve_gated_at` serve an already-bound listener, `stop()` cancels live connections and accept-then-closes new ones, `resume()` serves again on the same port; `GatedEcho` wraps it. `manager.rs` `ToggleUpstream`, the virtual_keys preview fixture and the telemetry drive all use it. `dead_upstream_is_unavailable_across_100_stops` runs stop/connect/resume 100 times in one binary and requires `Unavailable` every iteration; `status_transitions_connect_and_reconnect` and `tools_served_from_cache_while_down` now assert `Reconnecting` rather than tolerating it. `cargo test -p fmcp-mcp --test manager -- --test-threads=1` 38/38; `cargo test --workspace` 10 consecutive runs, each logged (proof below).

- [x] U1: `consume_reset_token` writes first; one `immediate_tx` helper

  **Audit:** C5, C6

  **Does:** rewrites `consume_reset_token` write-first (`UPDATE … WHERE token_hash = ? AND used_at IS NULL AND expires_at > ?`, then read the admin id, then the three follow-up writes), adds `Store::immediate_tx` (K5) and moves every `begin_with("BEGIN IMMEDIATE")` / `.begin()` site in `fmcp-store` onto it; moves the six sequential `consume_reset_token` tests under the single transaction path.

  **Done when:** the reset path issues no `SELECT` before its first `UPDATE`; a concurrent-writer test (writer commits between two `consume` calls on one token) returns `None` for the loser and `Some` for the winner with the password changed once; `rg -n 'begin_with\(|\.begin\(\)' crates/fmcp-store/src` finds no production site outside `immediate_tx`; all `fmcp-store` tests pass.

  **Proof:** `cargo test -p fmcp-store && rg -n 'begin_with\(|\.begin\(\)' crates/fmcp-store/src | grep -v immediate_tx | grep -v '#\[cfg(test)\]' | wc -l` = 0

  **Touches:** `crates/fmcp-store/src/reset_tokens.rs`, `crates/fmcp-store/src/lib.rs`, `crates/fmcp-store/src/events.rs`, `crates/fmcp-store/src/{mcp_servers,virtual,virtual_keys}.rs`

  **Depends on:** U0

**Checkpoint:** `bash scripts/verify.sh` green (first full gate on a credible instrument).

## Phase 1: Store cost on polled endpoints

- [x] U2: `today_summary` aggregates; key facet takes the newest row per key

  **Audit:** H3, M6

  **Does:** replaces the full-day `fetch_all` in `today_summary` with `COUNT(*)`/`SUM(outcome = 'error')` plus one `ORDER BY duration_ms LIMIT 1 OFFSET ?` (rank from the count), and the key-facet query with `WHERE id IN (SELECT MAX(id) … GROUP BY virtual_key_id)`; extends `tests/dashboard_routes.rs` to count `sqlx::query` spans (target `sqlx::query`) per request for both endpoints.

  **Done when:** `GET /api/dashboard/summary` issues ≤ 2 `sqlx::query` spans over `events`; `GET /api/events` issues exactly 1 for key labels; the summary DTO on a seeded fixture is byte-identical to the pre-change DTO for the same rows (count, errors, nearest-rank p95, null on empty day); `fmcp-store` and `fmcp-server` suites pass.

  **Proof:** `cargo test -p fmcp-store events && cargo test -p fmcp-server --test dashboard_routes --test events_routes`

  **Touches:** `crates/fmcp-store/src/events.rs`, `crates/fmcp-server/tests/dashboard_routes.rs`

  **Depends on:** U1

- [x] U3: One batched VMCP list path for both polled endpoints; `list_vmcp_rules` live

  **Audit:** N1, N2, N3, N16, D7

  **Does:** `breakdown` takes `&HashMap<String, McpServerRecord>`; `tools_for_vmcp` takes rules the caller holds (no existence `SELECT`); `virtual_mcp::list` and `dashboard::summary` load `list_vmcps()` + `list_vmcp_rules()` (indexed by id) + one server `list()` map and pass them down; `view`/`view_detail`/`create`/`update`/`set_tools` reuse the same map load.

  **Done when:** `GET /api/virtual-mcp` and `GET /api/dashboard/summary` each issue a constant number of `sqlx::query` spans for 20 VMCPs × 5 members (counts asserted in `tests/virtual_mcp_routes.rs` and `tests/dashboard_routes.rs`); response JSON is unchanged on the same fixture; `rg -n 'list_vmcp_rules' crates` finds production callers.

  **Proof:** `cargo test -p fmcp-server --test virtual_mcp_routes --test dashboard_routes && rg -n 'list_vmcp_rules' crates/fmcp-server/src`

  **Touches:** `crates/fmcp-server/src/handlers/virtual_mcp.rs`, `crates/fmcp-server/src/handlers/dashboard.rs`, `crates/fmcp-store/src/virtual.rs`, `crates/fmcp-server/tests/virtual_mcp_routes.rs`, `crates/fmcp-server/tests/dashboard_routes.rs`

  **Depends on:** U2

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U4: Catalog `configured` from one claimed-slug set

  **Audit:** N4, N15

  **Does:** adds `SlugRegistryRepo::claimed_slugs() -> HashSet<String>` (one `SELECT slug`); `catalog::list` builds the set once and marks entries by lookup.

  **Done when:** `GET /api/catalog` issues one `sqlx::query` span; `catalog_routes`/`catalog_shape` pass with the same `configured` flags for every claimed/unclaimed fixture.

  **Proof:** `cargo test -p fmcp-server --test catalog_routes --test catalog_shape`

  **Touches:** `crates/fmcp-store/src/slug_registry.rs`, `crates/fmcp-server/src/handlers/catalog.rs`

  **Depends on:** U3

- [x] U5: Key view resolves targets from two maps, index instead of `find`

  **Audit:** N5

  **Does:** `virtual_keys::view` pre-loads one `McpServersRepo::list()` and one `list_vmcps()` into maps and resolves grants/targets from them; the grant loop indexes targets through a `HashMap<&str, usize>` instead of `Vec::iter_mut().find`.

  **Done when:** `GET /api/virtual-keys/{id}/view` issues a constant number of `sqlx::query` spans for N servers and M VMCPs (asserted); response JSON unchanged on the existing `virtual_keys_routes` fixture.

  **Proof:** `cargo test -p fmcp-server --test virtual_keys_routes`

  **Touches:** `crates/fmcp-server/src/handlers/virtual_keys.rs`

  **Depends on:** U4

**Checkpoint:** `bash scripts/verify.sh`.

## Phase 2: Store writes and boot

- [x] U6: `ServerRepo::get_many`; supervisors spawn from the record the caller holds

  **Audit:** N6, N7

  **Does:** adds `ServerRepo::get_many(&[String])` (one `IN (...)` query, default implementation over `get` so test fakes compile) used by `visible_for`'s slow path; adds `spawn_supervisor_with(rec, secrets, ct)` and makes `start_all`/`apply_change` pass the record (and secrets) they already read, removing the second `repo.get`.

  **Done when:** a union key over N servers issues one `get_many` per cold `tools/list`; `start_all` over N enabled servers issues exactly 1 query for records and N for secrets; the `fmcp-mcp` manager/inbound suites pass.

  **Proof:** `cargo test -p fmcp-mcp --test manager --test inbound_http && cargo test -p fmcp-mcp`

  **Touches:** `crates/fmcp-mcp/src/manager.rs`, `crates/fmcp-mcp/src/inbound/handler.rs`, `crates/fmcp-store/src/mcp_servers.rs`, `crates/fmcp-server/src/state.rs`

  **Depends on:** U3

- [x] U7: `virtual/` module split (vmcp, keys, rules)

  **Audit:** N12

  **Does:** moves `crates/fmcp-store/src/virtual.rs` into `crates/fmcp-store/src/virtual/{mod,vmcp,keys,rules}.rs` with `pub use` re-exports so every `fmcp_store::r#virtual::*` path still resolves; no logic change.

  **Done when:** `wc -l` shows no `virtual/*.rs` over 1200 lines; no call site outside `fmcp-store` changed (`git diff --stat` touches only the moved files and the two re-export lines); `fmcp-store` + `fmcp-server` suites pass.

  **Proof:** `cargo test -p fmcp-store && cargo test -p fmcp-server --test virtual_keys_routes --test virtual_mcp_routes && wc -l crates/fmcp-store/src/virtual/*.rs`

  **Touches:** `crates/fmcp-store/src/virtual.rs` (moved), `crates/fmcp-store/src/virtual/{mod,vmcp,keys,rules}.rs`

  **Depends on:** U6

- [x] U8: Grants and rules written as one multi-row statement

  **Audit:** N13

  **Does:** `set_grants`, `create_key_with_grants`, `rotate_key` insert all grants in one multi-row `INSERT … VALUES (…),(…)` (chunked at 4000 rows); `set_vmcp_tools`/`update_vmcp` do the same for `virtual_mcp_tools`; the `DELETE` stays.

  **Done when:** a 50-grant save issues 2 statements (DELETE + INSERT) inside one transaction (asserted with a statement counter); the same grants are readable afterwards; existing grant/rule tests pass.

  **Proof:** `cargo test -p fmcp-store && cargo test -p fmcp-server --test virtual_keys_routes --test virtual_mcp_routes`

  **Touches:** `crates/fmcp-store/src/virtual_keys.rs`, `crates/fmcp-store/src/virtual/rules.rs`

  **Depends on:** U7

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U9: Boot reseal in one `BEGIN IMMEDIATE` transaction

  **Audit:** N14

  **Does:** wraps `McpServersRepo` reseal and `OauthCredentialsRepo` reseal each in one `immediate_tx` through a shared `reseal_and_update(conn, updates)` helper.

  **Done when:** a boot reseal over N legacy rows commits once (statement/commit counter asserted); no ciphertext change on already-current rows; `fmcp-server/tests/boot.rs` and the store suites pass.

  **Proof:** `cargo test -p fmcp-store && cargo test -p fmcp-server --test boot`

  **Touches:** `crates/fmcp-store/src/mcp_servers.rs`, `crates/fmcp-store/src/oauth_credentials.rs`

  **Depends on:** U8

- [x] U10: Telemetry: one multi-row insert per batch; drops warn once per second

  **Audit:** N11, M5

  **Does:** `EventsRepo::append_gateway_batch` builds one `INSERT … VALUES (…),(…)` of `events.len()` rows (N11); `Telemetry::emit` warns at most once per second with the running dropped count via a last-warn stamp, folding the `Closed` arm into the same counter (M5).

  **Done when:** a 256-event batch issues one `sqlx::query` span (asserted with the query-span counter); 1000 drops inside one second produce exactly 1 `warn!` (asserted via a captured subscriber) and `dropped() == 1000`; the existing full-queue and shutdown-flush tests pass.

  **Proof:** `cargo test -p fmcp-store events && cargo test -p fmcp-server telemetry`

  **Touches:** `crates/fmcp-store/src/events.rs`, `crates/fmcp-server/src/telemetry.rs`

  **Depends on:** U9

**Checkpoint:** `bash scripts/verify.sh`.

## Phase 3: Supervisor and inbound lifecycle (sequential chain)

- [x] U11: Streamable session close deregisters its layer-2 sessions

  **Audit:** H1

  **Does:** adds the K3 seam (`fmcp` feature `test-fixtures` → `fmcp-server/test-fixtures` → admin route `GET /api/debug/upstreams`: layer-2 sessions per server, `clients` size, stdio-home existence); makes the streamable reaper (`handlers/mount.rs` `reaper_for`) also call `state.upstreams.deregister_session(&session_id)` after unbinding the owner.

  **Done when:** the drive `connect a streamable session → call a tool → DELETE the session` shows the server's layer-2 session count back to 0 on `GET /api/debug/upstreams`; the default build has no `/api/debug/upstreams` route (route test compiled under the feature asserts it is absent without it); `fmcp-mcp` suites pass.

  **Proof:** `.verify/drive/mcp-sessions.mjs` (new) exits 0 in `bash .verify/lib/smoke.sh`; `cargo test -p fmcp-server --test guard_routes`

  **Touches:** `crates/fmcp/Cargo.toml`, `crates/fmcp-server/Cargo.toml`, `crates/fmcp-server/src/handlers/mount.rs`, `.verify/drive/mcp-sessions.mjs`, `.verify/lib/smoke.sh`

  **Depends on:** U10

- [x] U12: `purge_server` covers `clients`; SSE watcher ends with its session

  **Audit:** M1, M2

  **Does:** one `purge_server(id)` removing `view_stamps`, `snapshots`, `tool_versions`, `clients` (M1), called from `teardown`; the SSE serve task retains the watcher's `JoinHandle` and aborts it after `close()` (M2).

  **Done when:** `DELETE /api/mcp-servers/{id}` for an api_key server leaves `clients` size at its prior value on `GET /api/debug/upstreams`; an SSE session ended server-side (server removed) leaves no live task — the session count from `SessionsActive` returns to 0 within 2 s and the watcher task is gone (asserted in `crates/fmcp-mcp/tests/inbound_http.rs`).

  **Proof:** `cargo test -p fmcp-mcp --test inbound_http && .verify/drive/mcp-sessions.mjs`

  **Touches:** `crates/fmcp-mcp/src/manager.rs`, `crates/fmcp-mcp/src/inbound/sse.rs`, `crates/fmcp-mcp/tests/inbound_http.rs`

  **Depends on:** U11

  **Result:** `purge_server(id)` now covers the four per-server caches and is the only purge on `teardown`; the duplicate removes in `apply_change` are gone. The SSE serve task keeps the watcher's `JoinHandle` and aborts it after `close()`, so the last sender drops and the body terminates. No production path ends an SSE session server-side, so the trigger is a `test-fixtures` seam, `SseInbound::end_session` (removes the row, the same purge a process-side lifecycle performs). Proof: `cargo test -p fmcp-mcp --features test-fixtures` -> 236 + 77 + 34 + 11 + 9 + 5 + 1 pass, `guard_routes` 13, `inbound_mount` 7; drive `mcp-sessions.mjs` 14/14 ok against a real instance. Both checks were seen failing first (`removed_server_purges_its_pooled_client`, `sse_session_ended_server_side_leaves_nothing_behind` -> body stayed open), and the drive was seen failing on its M1 assertion with `purge_server` disabled (`prior 0, after delete 1`).

- [x] U13: `teardown` goes through `quiesce_bounded`

  **Audit:** H2

  **Does:** `teardown` calls `quiesce_bounded(server_id, QUIESCE_BOUND)` then purges; the duplicate remove/cancel block is deleted.

  **Done when:** a never-acking supervisor that ignores `ct` is aborted at the bound when its server is disabled or removed (a variant of `quiesce_aborts_a_never_acking_supervisor_at_the_bound` covers `teardown`); the supervisor task count returns to the pre-change value after `Change::Disabled` (asserted with a task counter or the `last_seen` watchdog's exit).

  **Proof:** `cargo test -p fmcp-mcp --test manager`

  **Touches:** `crates/fmcp-mcp/src/manager.rs`

  **Depends on:** U12

  **Result:** `teardown` now runs `quiesce_bounded` (cancel, wait the bound, abort, close sessions) then `purge_server`; the duplicate remove/cancel block is gone. The bound is `QUIESCE_BOUND` unless the `test-fixtures` seam `set_teardown_bound` injects one, so the test does not wait 5 s. The test observes the abort through the task's `abort_handle().is_finished()`, not just the handle map: `Change::Disabled` aborts a supervisor that ignores its token at the bound (took 100 ms, task finished) and the old cancel-and-walk-away body fails it in 62 µs. `teardown` stays synchronous from the admin DELETE's view when the supervisor exits promptly; the drive's two real DELETEs pass. Proof: `cargo test -p fmcp-mcp --features test-fixtures` -> 237 + 77 + 34 + 11 + 9 + 5 + 1, `fmcp-server` all 20 binaries green, clippy clean with and without `test-fixtures`, drive 14/14.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U14: Progress token forgotten through the sink that registered it; dead map deleted

  **Audit:** M3, D6

  **Does:** `call_tool` binds the `RelaySink` it registered with and forgets the token through that handle in a `Drop` guard (M3); deletes `SessionRelayInner.progress_tokens`, its two methods and their call sites (D6).

  **Done when:** a `tools/call` whose session disappears mid-call leaves the sink's progress-token set empty (asserted by reading the set through the test seam after a forced session teardown); `rg -n 'progress_tokens' crates/fmcp-mcp/src` finds only the `RelaySink` set.

  **Proof:** `cargo test -p fmcp-mcp --test relay && cargo test -p fmcp-mcp`

  **Touches:** `crates/fmcp-mcp/src/inbound/handler.rs`, `crates/fmcp-mcp/src/connect.rs`

  **Depends on:** U13

  **Result:** `call_tool` binds the `RelaySink` it registered with inside a `ProgressTokenGuard` (`handler.rs`), whose `Drop` forgets the token through that same handle — so success, error, a dropped/cancelled future, and a session torn down mid-call (old post-call `session_for` lookup returned `None`) all clean up. `SessionRelayInner.progress_tokens`, `note_progress_token`, `forget_progress_token` and both call sites are deleted; `rg -n 'progress_tokens' crates/fmcp-mcp/src` now hits only `RelaySink`. Test seam `RelaySink::registered_progress_tokens` + `SessionRelay::debug_layer2_sink` (behind `test-fixtures`). New relay test `torn_down_session_forgets_progress_token_through_its_sink` holds a `sample_wait` call with a progress token in flight, calls `handler.close()` mid-call, reads the sink count and asserts 0 — it fails on the old body (token stayed 1). Proof: `cargo test -p fmcp-mcp --test relay` 6 passed, `cargo test -p fmcp-mcp` 375 passed, clippy/fmt clean.

- [x] U15: `stdio-homes/<id>` removed when a server is removed

  **Audit:** M4

  **Does:** on `Change::Removed`, `remove_dir_all(runtime.per_server_home(&id))` with the same symlink-refusing sweep the runtime cache uses.

  **Done when:** after create → spawn → `DELETE /api/mcp-servers/{id}`, `GET /api/debug/upstreams` reports no `stdio-homes/<id>` and the path is gone on disk; a symlinked entry under the home is refused (store/manager test).

  **Proof:** `cargo test -p fmcp-mcp --test manager && .verify/drive/mcp-sessions.mjs`

  **Touches:** `crates/fmcp-mcp/src/manager.rs`, `crates/fmcp-mcp/src/connect/runtime/mod.rs`

  **Depends on:** U14

  **Result:** `Change::Removed` (and only it — a disabled server keeps its home so re-enabling reuses the caches) calls `RuntimeService::remove_server_home` off the async worker via `spawn_blocking`. The removal is the symlink-refusing sweep the cache uses: the home must be a plain directory (a symlinked home is refused with a warning and left in place), and `remove_home_tree` classifies every descendant with `file_type()` so a planted link is unlinked, never entered. Manager test `removed_server_reclaims_its_stdio_home_without_following_links` plants the home where `managed_env` would (`per_server_home`), adds a link to an outside dir, asserts Disabled keeps the home, then Removed deletes it and leaves the outside file untouched — red before the fix, green after. The `mcp-sessions` drive now plants `<DATA_DIR>/stdio-homes/<id>`, sees `stdio_home: true` through the debug seam, DELETEs the server and asserts the path is gone on disk and the row is out of the seam. `DATA_DIR` is passed from `smoke.sh`.

## Phase 4: Archive extraction and the UI sweep

- [x] U16: Archive extraction canonicalizes once and validates zip entries once

  **Audit:** N8, N9

  **Does:** canonicalizes the extraction destination once per archive and passes it into `check_write_target`/`check_write_parent` (N8); carries `(name, is_symlink, body, size, mode)` from zip pass 1 so pass 2 never reopens for validation (N9).

  **Done when:** `cargo test -p fmcp-mcp connect::runtime::fetch` passes with a test that counts `std::fs::canonicalize` calls per entry (≤2) and `read_zip_symlink_body` calls per symlink (1); the traversal and symlink-escape tests keep failing closed.

  **Proof:** `cargo test -p fmcp-mcp connect::runtime::fetch`

  **Touches:** `crates/fmcp-mcp/src/connect/runtime/fetch.rs`

  **Depends on:** U10

  **Result:** `extract_archive` canonicalizes the dest once and passes it into `extract_tar`/`extract_zip`; `check_write_target_resolved`/`check_write_parent_resolved` take that root, and the duplicate parent resolve `check_write_target` used to repeat after the parent walk is gone (one verdict per entry). `check_link_target_canonical` is folded into `check_link_target_resolved`, so a symlink entry no longer re-canonicalizes the root. Zip pass 1 now carries a `ZipEntry { name, is_dir, is_symlink, body, size, mode }`, so the write pass never reopens an entry to re-read its link body or re-run `check_link_target`. Two test seams count the work per test thread: `canonicalize` (the one realpath wrapper) and `read_zip_symlink_body`. Measured 8 walks for a 2-entry zip and 6 for a 2-entry tar (was ~12/entry); `zip_symlink_body_is_read_once` pins one read per symlink. Both counting tests go red when the duplicate resolve is reintroduced (12 > 8). Traversal, chain-escape and symlink-parent tests unchanged and green.

- [x] U17: Dead UI surface deleted with its divergent status map

  **Audit:** D1, DR4

  **Does:** deletes `ToolPicker.tsx` (+ `ToolPicker.test.tsx`, removed from `test:components`), `ServerStatusBadge.tsx`, `ui/table.tsx`, `ui/card.tsx`, `useVmcpPreview`, `useSetVmcpTools`, `rulesToGroups`, `groupsToVmcpInputs`, `buildConnectSnippets`/`ConnectSnippet`/`ConfigLanguage`, `LOG_LEVEL_LABELS`/`LOG_LEVEL_STYLES`, `badgeVariant`/`statusLabel` (DR4) with their tests; keeps `EmptyState` for U19; records K4 in CHANGELOG.

  **Done when:** `rg -l '<each name>' ui/src --glob '!*.test.*'` returns nothing; `cd ui && npm test && npm run test:components && npm run typecheck && npm run typecheck:test` passes; no skipped tests.

  **Proof:** `cd ui && npm test && npm run test:components && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/components/{ToolPicker,EmptyState,ui/table,ui/card}.tsx`, `ui/src/pages/views/ServerStatusBadge.tsx`, `ui/src/api/{virtual,servers}.ts`, `ui/src/lib/connect.ts`, `ui/src/pages/views/logs/LogLevelBadge.tsx`, `ui/package.json`

  **Depends on:** U10

  **Result:** Deleted `ToolPicker.tsx` + `ToolPicker.test.tsx` (and its `test:components` entry), `ServerStatusBadge.tsx`, `ui/table.tsx`, `ui/card.tsx`, `useVmcpPreview`/`useSetVmcpTools`/`rulesToGroups`/`groupsToVmcpInputs`/`buildConnectSnippets`/`ConnectSnippet`/`ConfigLanguage`, `LOG_LEVEL_LABELS`/`LOG_LEVEL_STYLES`, and the duplicate `badgeVariant`/`statusLabel`/`BadgeVariant` map in `servers.ts`. The preview/rule types only those hooks reached (`PreviewTool`, `PreviewResponse`, `VmcpGroup`, `pushPattern`) went with them; `EmptyState` is kept for U19. Test cases for the deleted symbols were removed from `interactions.test.tsx`, `connect.test.ts`, `servers.test.ts` and `virtual.test.ts`. The K4 endpoint decision (the two `/api/virtual-mcp/:id/{preview-tools,tools}` routes stay, their unused UI hooks go) is recorded in CHANGELOG. All 11 named symbols return nothing from the non-test `rg` sweep; UI unit tests 74/74, component tests 154/154, both typechecks clean, no skipped tests.

- [x] U18: VMCP form dialog queries tools once per server

  **Audit:** N10

  **Does:** `VirtualMcpFormDialog` queries `useServerTools` once per attached server and passes `tools` into `AttachedServerRow` and `AttachedServerGroup`; the second hook call and the `onKnownTools` round trip are deleted.

  **Done when:** a dialog with N attached servers holds N, not 2N, subscriptions on the `mcp-server-tools` cache entries (asserted with `getObserversCount` per server in `virtual-mcp-form.test.tsx`) and issues one `/tools` request per server; the counts and chips render as before.

  **Proof:** `cd ui && bun test src/pages/virtual-mcp-form.test.tsx && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/views/virtual-mcp/VirtualMcpFormDialog.tsx`, `ui/src/pages/virtual-mcp-form.test.tsx`

  **Depends on:** U10

  **Result:** The plan's observable ("N not 2N `/tools` requests") does not hold as written: the pre-change code already issued N requests, because react-query deduplicates concurrent fetches for one key, so a fetch counter passes before and after. The defect is the duplicate subscription: each attached server had one observer from `AttachedServerRow` and another from `AttachedServerGroup`, and both refetch when a snapshot goes stale. The new test reads `getObserversCount()` per `["mcp-server-tools", <id>]` entry off the page's `QueryClient` and failed first with `[2, 2]`. The dialog now runs one `useQueries` over `values.attached`; `serverToolsQuery(id)` in `api/servers.ts` carries the key and fetch, and `useServerTools` spreads it and keeps its `enabled` flag, so the two share one cache entry. The row takes a `count` prop and the group takes the loaded `entry`, `knownTools` is derived from the snapshots, and `reportKnownTools`, its state and its effect are gone. A removed server drops its observer as the attach list shrinks. Proof: `bun test src/pages/virtual-mcp-form.test.tsx` 8/8; `npm test` 74; `test:components` 155; `typecheck` and `typecheck:test` clean; `bash scripts/verify.sh` all stages passed, including the smoke drives `24-vmcp-reattach.png` and `25-vmcp-group-expanded.png`.

- [x] U19: `EmptyState`/`PageHeader`/`SearchField` live; pages use them

  **Audit:** C4, O1

  **Does:** extends `EmptyState` (icon slot, 390px variant) and adds `PageHeader`/`SearchField`; converts `ServerList`, `VirtualMcpList`, `VirtualKeysList`, `LogsList`, Dashboard search input to them with existing class strings preserved.

  **Done when:** the three pages' 1440×900 and 390×844 screenshots are pixel-identical to the pre-change run except where the audit calls a fix (`ui/table` rows keep the same class names); the existing page tests pass unchanged.

  **Proof:** `.verify/drive/{servers,logs,dashboard}-geometry.mjs` under `bash .verify/lib/smoke.sh` with before/after screenshot diff in `.verify/evidence/audit-u19/`

  **Touches:** `ui/src/components/EmptyState.tsx`, new `ui/src/components/{PageHeader,SearchField}.tsx`, `ui/src/pages/views/{servers/ServerList,virtual-mcp/VirtualMcpList,virtual-keys/VirtualKeysList,logs/LogsList}.tsx`

  **Depends on:** U17

  **Result:** `EmptyState` carries the 64px tile, hint slot, 20/8/24/16 spacers and the 390px anatomy (plus the centred margins layout Servers and Virtual MCP use); the Logs, Servers, Virtual MCP and Virtual Keys empty states are moved onto it. `PageHeader` draws the five console top bars with each page's root and title class verbatim. `SearchField` owns the icon and glass input for the five page headers and the catalog dialog, with per-page leading preserved (`leadingClassName`). Each slice was captured at 1440×900 and 390×844 and diffed pixel-for-pixel against its predecessor (evidence `.verify/evidence/audit-u19/`): 0 changed pixels on every shared state; the two class-token-set changes are additions on the element that now carries the primitive's layout classes (Logs hint gained `flex items-center gap-1.5`, Virtual MCP tile gained `text-faint`) and both are pixel-identical; the Dashboard body diff is the ephemeral instance port in the Connect panel, header region 0 changed px. The capture and diff helpers are committed (`.verify/helpers/u19-capture.mjs`, `.verify/helpers/u19-diff.py`) and the six historical pair diffs plus a replay against the current tree are persisted in `.verify/evidence/audit-u19/diff.txt` (replay matches `after-slice5` apart from the port). Existing page tests pass unchanged.

- [x] U20: `FetchError::is_transient`, `resolve_command_scoped`, `ensure_runtime` gone

  **Audit:** D2, D3, O3

  **Does:** deletes `FetchError::is_transient` (D2), `RuntimeService::resolve_command_scoped` (D3), and the test-only `ensure_runtime` shortcut (O3) after moving its 30+ test call sites to `ensure_runtime_scoped_ct`/`resolve_command_scoped_ct`; `mod.rs` classifies with its exhaustive `match` as the only classifier.

  **Done when:** `cargo clippy --workspace --all-targets --all-features -- -D warnings` is clean; `rg -n 'fn ensure_runtime\b|fn resolve_command_scoped\b|FetchError::is_transient' crates` returns nothing; the `fmcp-mcp` suite passes.

  **Proof:** `cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test -p fmcp-mcp`

  **Touches:** `crates/fmcp-mcp/src/connect/runtime/{mod,fetch}.rs`

  **Depends on:** U19

  **Result:** `FetchError::is_transient` and `RuntimeService::resolve_command_scoped` are deleted (slice 1, 700cbf4); `ensure_runtime` and the test-only `ensure_runtime_scoped` wrapper are deleted (slice 2) after moving all 33 call sites to `ensure_runtime_scoped_ct`, and the three comments naming `ensure_runtime` now name the live entry point. `rg -n 'fn ensure_runtime\b|fn resolve_command_scoped\b|FetchError::is_transient' crates` returns nothing; `cargo clippy -p fmcp-mcp --all-targets -- -D warnings` clean; `cargo test -p fmcp-mcp` pass (239+77+11+1+9+35+6).

**Checkpoint:** `bash scripts/verify.sh`.

## Phase 5: Dead code and public surface

- [x] U21: `RelayHandle` inbound-peer half gone

  **Audit:** D4

  **Does:** deletes `set_inbound_peer`, `inbound()`, `create_message`, `create_elicitation`, `list_roots` and the `inbound: Arc<Mutex<Option<Peer>>>` field; `tests/connect.rs:297-336` (the "client does not support sampling" assertion) goes with them, keeping `notify_progress`/`notify_cancelled`/`cancel`.

  **Done when:** `rg -n 'set_inbound_peer|fn create_message|fn list_roots' crates` returns nothing; `cargo test -p fmcp-mcp` passes.

  **Proof:** `cargo test -p fmcp-mcp`

  **Touches:** `crates/fmcp-mcp/src/connect.rs`

  **Depends on:** U20

  **Result:** `set_inbound_peer`, `inbound()`, `create_message`, `create_elicitation`, `list_roots` and the `inbound: Arc<Mutex<Option<Peer<RoleServer>>>>` field are gone from `RelayHandle`; the handle keeps `relay_client`, `notify_progress`, `notify_cancelled`, `cancel`. `relay_handle_surface_exists` in `tests/connect.rs` went with them (the inbound-free error it pinned is no longer reachable; sampling/elicitation/roots are answered by `RelayClient` through the installed delegate and are covered in `tests/relay.rs`). `rg -n 'set_inbound_peer|fn create_message|fn list_roots' crates` now matches only the live `ClientHandler` impl on `RelayClient` (`connect.rs:576,606`) and the test fake in `tests/relay.rs:271,312`, so the done-when grep is narrower than the words: the `RelayHandle` methods are gone. clippy + fmt clean; `cargo test -p fmcp-mcp` pass.

- [x] U22: `InboundDeps` dead fields gone

  **Audit:** D5

  **Does:** deletes `InboundDeps.{grants,vmcp_rules,slug}` and their clones/fills (`sse.rs:159-160`, `mount.rs` literals) and `with_noop_sink` (D5).

  **Done when:** `rg -n 'deps\.grants|deps\.vmcp_rules|with_noop_sink' crates` returns nothing; `cargo test -p fmcp-mcp --test inbound_http` passes.

  **Proof:** `cargo test -p fmcp-mcp --test inbound_http`

  **Touches:** `crates/fmcp-mcp/src/inbound/mod.rs`, `crates/fmcp-mcp/src/inbound/sse.rs`, `crates/fmcp-server/src/handlers/mount.rs`

  **Depends on:** U21

  **Result:** `InboundDeps` now carries only `upstreams`, `scope`, `sessions_active`, `gateway_sink`; the three dead fields (`grants`, `vmcp_rules`, `slug`), their clone lines, the `sse.rs` fills, the `mount.rs` literal and `with_noop_sink` are gone. Every other literal (handler tests, `tests/inbound_http.rs`, `tests/relay.rs`, both benches) was updated. `rg -n 'deps\.grants|deps\.vmcp_rules|with_noop_sink' crates` returns nothing; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test -p fmcp-mcp --test inbound_http` (9) and `--test relay` (6) pass.

- [x] U23: `mcp_errormap` facade gone; the test points at the real function

  **Audit:** D8

  **Does:** deletes `crates/fmcp-server/src/handlers/mcp_errormap.rs` and its `handlers.rs` entry; `tests/mcp_error_abstraction.rs:19` imports `fmcp_mcp::inbound::errormap::client_rpc_error`; the scan of `fmcp-server/src/**` stays.

  **Done when:** `rg -n 'mcp_errormap' crates` returns nothing; `cargo test -p fmcp-server --test mcp_error_abstraction` passes.

  **Proof:** `cargo test -p fmcp-server --test mcp_error_abstraction`

  **Touches:** `crates/fmcp-server/src/handlers/mcp_errormap.rs`, `crates/fmcp-server/src/handlers.rs`, `crates/fmcp-server/tests/mcp_error_abstraction.rs`

  **Depends on:** U22

  **Result:** `crates/fmcp-server/src/handlers/mcp_errormap.rs` deleted and `pub mod mcp_errormap;` removed from `handlers.rs`; `tests/mcp_error_abstraction.rs` imports `fmcp_mcp::inbound::errormap::client_rpc_error` directly (matching the other crate tests; `fmcp-mcp` is already a dev-dependency). The source scan still covers `fmcp-mcp/src/inbound/**` and `fmcp-server/src/**`. `rg -n 'mcp_errormap' crates` returns nothing; `cargo test -p fmcp-server --test mcp_error_abstraction` 6/6; `cargo clippy -p fmcp-server --all-targets -- -D warnings` clean.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U24: `is_limited` test-only; `SessionsActive` behind `test-fixtures`

  **Audit:** D9, D10

  **Does:** moves `OAuthAttemptThrottle::is_limited` under `#[cfg(test)]` or asserts through `begin_attempt` (D9); gates the `SessionsActive` atomic and its RMW sites behind `fmcp-server/test-fixtures` so the release binary carries no counter, and keeps `crates/fmcp-mcp/tests/inbound_http.rs` passing by enabling the feature in the dev-dependency (D10).

  **Done when:** the release build's `SessionsActive` code is absent (`cargo build -p fmcp --release` + `nm`/`strings` shows no symbol, or a compile-time assertion); `cargo test -p fmcp-mcp --test inbound_http` passes with the feature on; the oauth tests pass.

  **Proof:** `cargo test -p fmcp-server --test oauth_routes && cargo test -p fmcp-mcp --test inbound_http`

  **Touches:** `crates/fmcp-server/src/handlers/mcp_servers/oauth.rs`, `crates/fmcp-server/src/{lib,state}.rs`, `crates/fmcp-mcp/src/inbound/{mod,handler,sse}.rs`

  **Depends on:** U23

  **Result:** `is_limited` is now `#[cfg(test)]` in `crates/fmcp-server/src/handlers/mcp_servers/oauth.rs` (all 9 uses are in the file's own test module). `SessionsActive` is a new `fmcp-mcp` type: a counter (`Arc<AtomicUsize>`) only with `test-fixtures`, a zero-sized placeholder otherwise, proven by a compile-time assertion. `InboundDeps.sessions_active`, `SseInboundDeps.sessions_active` and `SessionRelay::new`'s counter parameter use it; `mark_active`, `mark_inactive`, the `marked` flag, the `SessionRelayInner.sessions_active` field and their three call sites are `#[cfg(feature = "test-fixtures")]`. `inbound_router` builds its own counter and `new_sessions_active` is gone; `tests/inbound_http.rs` uses `SessionsActive::new()` and `.load()`. The cfg lives only in `fmcp-mcp` because `cargo test --workspace` enables `fmcp-mcp/test-fixtures` through dev-dependencies while `fmcp-server`'s own feature stays off. `cargo clippy --workspace --all-targets -- -D warnings` and `cargo clippy -p fmcp --release -- -D warnings` are clean; `cargo test -p fmcp-mcp --test inbound_http` 9/9, `cargo test -p fmcp-server --test oauth_routes` 30/30, `cargo test -p fmcp-mcp --lib inbound` 12/12.

- [x] U25: `AppState.oauth_flow` one accessor

  **Audit:** D11

  **Does:** makes the field private and keeps `oauth_flow()`, updating every field access (D11).

  **Done when:** `rg -n '\.oauth_flow\b' crates` finds no `state.oauth_flow` field use; `cargo test -p fmcp-server` passes.

  **Proof:** `cargo test -p fmcp-server`

  **Touches:** `crates/fmcp-server/src/state.rs` + its 22 call sites

  **Depends on:** U24

  **Result:** `AppState.oauth_flow` is a private field; the public accessor `oauth_flow()` is the only path. No caller accessed the field directly, so no call site changed. `rg -n 'state\.oauth_flow\b[^(]' crates` returns nothing; `cargo clippy -p fmcp-server --all-targets -- -D warnings` clean; `cargo test -p fmcp-server` pass.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U26: `app_meta` table and accessors dropped

  **Audit:** D12

  **Does:** moves the two test callers to their fixtures, deletes `get_meta`/`set_meta` and adds migration `0017_drop_app_meta.sql` dropping the table (D12).

  **Done when:** `rg -n 'app_meta|get_meta|set_meta' crates --type rust` returns nothing outside the migration; a DB created by 0001–0016 and migrated to 0017 has no `app_meta` table and keeps every other table's rows (migration test).

  **Proof:** `cargo test -p fmcp-store`

  **Touches:** `crates/fmcp-store/src/lib.rs`, `crates/fmcp-store/src/virtual.rs`, `crates/fmcp-store/migrations/0017_drop_app_meta.sql`

  **Depends on:** U25

  **Result:** `Store::get_meta`/`set_meta` deleted; `meta_roundtrip` deleted with them; the concurrency test now hammers `insert_admin` and asserts `count_admins() == 160`; the `set_grants` concurrent-writer test now writes `events` rows instead of `app_meta`. Migration `0017_drop_app_meta.sql` drops the table. `migration_0017_drops_app_meta_and_keeps_every_other_row` applies 0001-0016 through a filtered `Migrator`, seeds rows in `app_meta`, `admin_users`, `sessions`, `virtual_keys` and `events`, then boots `Store::open` and asserts only `app_meta` left the table list and every seeded row survived. `rg -n 'app_meta|get_meta|set_meta' crates --type rust` matches only that test; `cargo test -p fmcp-store` 87/87; `cargo clippy -p fmcp-store --all-targets -- -D warnings` clean.

- [x] U27: Test-only store APIs gated; `redacted_all`/`Store::now_rfc3339`/wrapper gone

  **Audit:** D13, DR2

  **Does:** moves `insert_reset_token`, `reset_token_expiry`, `resend_cooldown_until`, `list_admins`, `delete_key`, `set_vmcp_enabled` under `#[cfg(test)]`/`test-support`; deletes `redacted_all`, `Store::now_rfc3339` (D13, DR2) and the dead `impl Store` wrapper, calling `fmcp_core::datetime::now_rfc3339` at the remaining sites.

  **Done when:** `rg -n 'redacted_all|Store::now_rfc3339' crates --type rust` returns nothing; `cargo clippy --workspace --all-targets -- -D warnings` clean; the store suite passes.

  **Proof:** `cargo clippy --workspace --all-targets -- -D warnings && cargo test -p fmcp-store`

  **Touches:** `crates/fmcp-store/src/{reset_tokens,lib,mcp_servers,virtual_keys}.rs`, `crates/fmcp-store/src/virtual/vmcp.rs`

  **Depends on:** U26

  **Result:** `insert_reset_token`, `Store::reset_token_expiry`, `Store::resend_cooldown_until`, `Store::list_admins`, `VirtualRepo::delete_key` and their shared `add_duration_rfc3339` helper are `#[cfg(test)]`; `VirtualRepo::set_vmcp_enabled` is `#[cfg(any(test, feature = "test-fixtures"))]` with a new `test-fixtures` feature on `fmcp-store` enabled only by `fmcp-server`'s dev-dependencies (the repo's `test-fixtures` convention; no `test-support` feature exists). `McpServersRepo::redacted_all`, `Store::now_rfc3339`, the `virtual/mod.rs` `now_rfc3339` wrapper, the `manager.rs` wrapper and the `handlers/mcp_servers.rs` wrapper are gone; every remaining site calls `fmcp_core::datetime::now_rfc3339` directly and `fmcp-store`'s `crate::now_rfc3339` stays the single fallible wrapper. `rg -n 'redacted_all|Store::now_rfc3339' crates --type rust` returns nothing; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test -p fmcp-store` 87/87; `cargo test -p fmcp-server --test inbound_slug` 5/5; `cargo test -p fmcp-mcp --test manager` 35/35.

- [x] U28: `AuthSummary.auth_mode` gone; `enabled()` filters in SQL

  **Audit:** D14, D15

  **Does:** drops `AuthSummary.auth_mode` (field, initializer, `ui/src/api/servers.ts` type) (D14); adds `list_where(enabled_only)` with `WHERE enabled = 1` and makes `enabled()` use it (D15).

  **Done when:** `rg -n 'auth\.auth_mode' crates ui/src` returns 0; a boot over D disabled servers issues one query and no decrypts for them (asserted by a decrypt counter); `cargo test -p fmcp-mcp --test manager` and the servers UI typecheck pass.

  **Proof:** `cargo test -p fmcp-store && cargo test -p fmcp-mcp --test manager && (cd ui && npm run typecheck)`

  **Touches:** `crates/fmcp-store/src/mcp_servers.rs`, `crates/fmcp-mcp/src/manager.rs`, `ui/src/api/servers.ts`

  **Depends on:** U27

  **Result:** `AuthSummary.auth_mode` is gone from the struct, `redacted()` and `ui/src/api/servers.ts` (plus 8 test fixtures). `McpServersRepo::list_where(enabled_only)` is the single SELECT and `ServerRepo::enabled` uses it; `ServerRepo::enabled`'s trait doc states the invariant. The decrypt counter is a `#[cfg(any(test, feature = "test-fixtures"))]` field on `Crypto` (`decrypt_count()`), enabled for fmcp-mcp tests by its dev-dependency. Store test: 4 disabled + 1 enabled → `enabled()` returns 1 record after 2 decrypts (was 10); `list()` still decrypts 12. Manager test: boot over 5 disabled + 1 enabled issues 1 `FROM mcp_servers` query containing `WHERE enabled = 1` and 2 decrypts (was 12). `bash scripts/verify.sh` all stages passed (run 20261227T213224Z).

**Checkpoint:** `bash scripts/verify.sh` + `cd ui && npm test`.

## Phase 6: Duplication sweep

- [x] U29: One `map_db_error` in `fmcp-store`

  **Audit:** DR1

  **Does:** deletes the two shadowing copies in `mcp_servers.rs` and `virtual.rs`, routing call sites to `crate::map_db_error` (DR1).

  **Done when:** `rg -c 'fn map_db_error' crates/fmcp-store/src` = 1; `cargo test -p fmcp-store` passes.

  **Proof:** `cargo test -p fmcp-store`

  **Touches:** `crates/fmcp-store/src/mcp_servers.rs`, `crates/fmcp-store/src/virtual/vmcp.rs`

  **Depends on:** U28

  **Result:** `mcp_servers.rs` and `virtual/mod.rs` copies deleted; `mcp_servers.rs`, `virtual/keys.rs`, `virtual/rules.rs` and `virtual/vmcp.rs` import `crate::map_db_error`. `rg -c 'fn map_db_error' crates/fmcp-store/src` = 1 (`lib.rs`); `cargo clippy -p fmcp-store --all-targets -- -D warnings` clean; `cargo test -p fmcp-store` 88/88.

- [x] U30: Handler error helpers live once

  **Audit:** DR3

  **Does:** one `pub(crate) fn validation`/`forbidden` in `api_error.rs`, one `not_found` in a handler util, `AppState::virtual_repo()` beside `mcp_servers_repo()`; five modules stop defining their own (DR3).

  **Done when:** `rg -n 'fn validation\(' crates/fmcp-server/src` = 1; `rg -n 'fn not_found\(' crates/fmcp-server/src` = 1; the wire message is unchanged (route tests).

  **Proof:** `cargo test -p fmcp-server`

  **Touches:** `crates/fmcp-server/src/api_error.rs`, `crates/fmcp-server/src/state.rs`, `crates/fmcp-server/src/handlers/{mcp_servers,password_reset,virtual_keys,virtual_mcp,mount}.rs`

  **Depends on:** U29

  **Result:** `api_error.rs` now owns `validation`, `forbidden` and `not_found`; `AppState::virtual_repo()` sits beside `mcp_servers_repo()`. The copies in `mcp_servers.rs`, `mcp_servers/oauth.rs`, `password_reset.rs`, `virtual_keys.rs`, `virtual_mcp.rs` and `mount.rs` are deleted (same bodies, same wire strings), and their call sites use `state.mcp_servers_repo()` / `state.virtual_repo()`. `rg -c 'fn validation\(' crates/fmcp-server/src` = 1, `fn not_found\(` = 1, `fn forbidden\(` = 1; `cargo clippy -p fmcp-server --all-targets -- -D warnings` clean; `cargo test -p fmcp-server` all binaries pass.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U31: One inbound middleware tail for both mounts

  **Audit:** DR5

  **Does:** extracts `finish_inbound(req, authenticated, scope, ctx, next, &owners)` covering the three extension inserts, `next.run` and the owner-bind tail; `union_middleware` and `slug_middleware` call it after their own checks (DR5).

  **Done when:** `crates/fmcp-server/tests/inbound_mount.rs` + `inbound_slug.rs` pass; `rg -n 'owners.bind' crates/fmcp-server/src/handlers/mount.rs` = 1.

  **Proof:** `cargo test -p fmcp-server --test inbound_mount --test inbound_slug`

  **Touches:** `crates/fmcp-server/src/handlers/mount.rs`

  **Depends on:** U30

  **Result:** `finish_inbound` in `mount.rs` owns the `SessionOwnerKey`/scope/`GatewayContext` inserts, `next.run` and the `mcp-session-id` → `owners.bind` tail; `union_middleware` and `slug_middleware` keep only their own checks and call it. `owners.bind` appears once; clippy `-p fmcp-server --all-targets -- -D warnings` clean; `inbound_mount` 7/7 and `inbound_slug` 5/5; phase 6 checkpoint `bash scripts/verify.sh` passed all stages.

- [x] U32: One slug validator with the reserved check

  **Audit:** DR6

  **Does:** one shared `validate_slug` (rule + reserved) called from `mcp_servers` create/update and `virtual_mcp` (DR6).

  **Done when:** a reserved slug is rejected by server create/update with the same 400 message the VMCP path uses (route test); `rg -n 'must be \[a-z0-9-\]\{1,40\}, no double hyphen' crates/fmcp-server/src` = 1.

  **Proof:** `cargo test -p fmcp-server --test mcp_servers_routes --test virtual_mcp_routes`

  **Touches:** `crates/fmcp-server/src/handlers/mcp_servers.rs`, `crates/fmcp-server/src/handlers/virtual_mcp.rs`

  **Depends on:** U31

  **Result:** `validate_slug` lives in `api_error.rs` (syntax rule + `fmcp_store::is_reserved_slug`); `mcp_servers` create/update and both `virtual_mcp` sites call it, so server create/update now reject `sse`/`messages` with the VMCP path's `validation error: slug: reserved endpoint segment` (new route test `reserved_slug_is_rejected_by_server_create_and_update`). The message literal appears once; clippy `-p fmcp-server --all-targets -- -D warnings` clean; `mcp_servers_routes` 30/30; `virtual_mcp_routes` 10/10.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U33: One `effective_status` fallback

  **Audit:** DR7

  **Does:** one `fn effective_status(state, rec) -> ServerStatus` used by the six fallback sites (DR7).

  **Done when:** `rg -n 'ServerStatus::Connecting' crates/fmcp-server/src/handlers` = 1 (inside the helper); the servers and dashboard route tests pass.

  **Proof:** `cargo test -p fmcp-server --test mcp_servers_routes --test dashboard_routes`

  **Touches:** `crates/fmcp-server/src/handlers/mcp_servers.rs`, `crates/fmcp-server/src/handlers/dashboard.rs`

  **Depends on:** U32

  **Result:** `effective_status(state, rec)` in `mcp_servers.rs` is the one definition of the live-status / enabled→Connecting / disabled→Disabled fallback; the list, get, create, update, disconnect and dashboard summary sites call it (and `test_connection`'s poll fallback, where `rec.enabled` is checked true). Create now reports `disabled` for a disabled server instead of always `connecting`. `rg 'ServerStatus::Connecting' crates/fmcp-server/src/handlers` = 1 (inside the helper); clippy `-p fmcp-server --all-targets -- -D warnings` clean; `mcp_servers_routes` 30/30; `dashboard_routes` 5/5; `bash scripts/verify.sh` all stages passed after U32.

- [x] U34: `serve` opens state through `open_state`

  **Audit:** DR8

  **Does:** `crates/fmcp/src/main.rs` `serve` calls `open_state(&cfg)` (DR8).

  **Done when:** `crates/fmcp/tests/cli.rs` + `acceptance_v1.rs` pass; `rg -n 'AppStateBuilder' crates/fmcp/src/main.rs` = 1.

  **Proof:** `cargo test -p fmcp`

  **Touches:** `crates/fmcp/src/main.rs`

  **Depends on:** U33

  **Result:** `serve` now loads config and calls `open_state(&cfg)`, the same `Crypto::resolve` → `create_dir_all` → `Store::open` → `AppStateBuilder` chain `fmcp admin create` uses; the duplicated builder in `serve` is gone and `open_state` names the builder by full path. `rg -c 'AppStateBuilder' crates/fmcp/src/main.rs` = 1; clippy `-p fmcp --all-targets -- -D warnings` clean; `cargo test -p fmcp` all binaries pass (`cli` 4/4, `acceptance_v1` 8/8).

- [x] U35: One CAS loop for both OAuth2 writes

  **Audit:** DR12

  **Does:** extracts `cas_oauth2(server_id, oauth, merge: impl Fn(&mut OAuth2Auth, Option<&OAuth2Auth>) -> Result<(), UpstreamError>)`; `save_oauth2`/`replace_oauth2` become closures (DR12).

  **Done when:** `rg -n 'for _ in 0..SAVE_OAUTH2_MAX_ATTEMPTS' crates/fmcp-store/src` = 1; the oauth credential tests pass; the drift is resolved in favour of the correct error constructor.

  **Proof:** `cargo test -p fmcp-store && cargo test -p fmcp-server --test oauth_routes`

  **Touches:** `crates/fmcp-store/src/mcp_servers.rs`

  **Depends on:** U34

  **Result:** `McpServersRepo::cas_oauth2(server_id, oauth, merge)` holds the SELECT, ciphertext capture, `row_to_record`, seal and CAS `UPDATE`; `save_oauth2` preserves a non-empty manual client while `replace_oauth2` requires the stored `client_id` to match `expected_client_id`. Both callers use `client_config_conflict()` for a refused merge (the correct constructor, resolving the audit's drift note). `rg -c 'for _ in 0..SAVE_OAUTH2_MAX_ATTEMPTS' crates/fmcp-store/src/mcp_servers.rs` = 1; clippy `-p fmcp-store -p fmcp-server --all-targets -- -D warnings` clean; `cargo test -p fmcp-store` 88/88; `oauth_routes` 30/30; `bash scripts/verify.sh` all stages passed.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U36: One sealed-row helper

  **Audit:** DR13

  **Does:** `fn sealed_row(&self, rec) -> Result<(String, String, String), FmcpError>` used by insert, update and both CAS paths (DR13).

  **Done when:** `rg -c 'args serialization failed' crates/fmcp-store/src/mcp_servers.rs` = 1; the store and route suites pass.

  **Proof:** `cargo test -p fmcp-store && cargo test -p fmcp-server --test mcp_servers_routes`

  **Touches:** `crates/fmcp-store/src/mcp_servers.rs`

  **Depends on:** U35

  **Result:** `McpServersRepo::sealed_row(rec)` owns the auth ciphertext, env ciphertext and args JSON; `insert_with_icon`, `update` and `cas_oauth2` call it (the CAS path takes `auth_enc` from it). `rg -c 'args serialization failed' crates/fmcp-store/src/mcp_servers.rs` = 1; clippy `-p fmcp-store -p fmcp-server --all-targets -- -D warnings` clean; `cargo test -p fmcp-store` 88/88; `mcp_servers_routes` 30/30.

- [x] U37: Two generic wire converters

  **Audit:** DR14

  **Does:** `fn to_wire<T: Serialize>` / `fn from_wire<T: DeserializeOwned>` with four one-line wrappers (DR14).

  **Done when:** `rg -n 'serde_json::from_value|serde_json::to_value' crates/fmcp-store/src/mcp_servers.rs` returns only the two helpers; the store suite passes.

  **Proof:** `cargo test -p fmcp-store`

  **Touches:** `crates/fmcp-store/src/mcp_servers.rs`

  **Depends on:** U36

  **Result:** `from_wire<T: DeserializeOwned>` and `to_wire<T: Serialize>` in `mcp_servers.rs`; `wire_to_transport`, `wire_to_auth_mode`, `transport_to_wire`, `auth_mode_to_wire` are one-line wrappers passing the enum label. `rg -n 'serde_json::from_value|serde_json::to_value'` hits only the two helpers in production code (plus one pre-existing test); clippy `-p fmcp-store -p fmcp-server --all-targets -- -D warnings` clean; `cargo test -p fmcp-store` 88/88.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U38: One reset-token insert; expiry math owned by `fmcp-auth`

  **Audit:** DR15

  **Does:** one `insert_token(conn, token)` for both paths; deletes `add_duration_rfc3339` and the three `impl Store` helpers; `fmcp-auth` owns `base + delta` arithmetic (DR15).

  **Done when:** `rg -c 'INSERT INTO password_reset_tokens' crates/fmcp-store/src/reset_tokens.rs` = 1; `rg -n 'add_duration_rfc3339' crates` returns nothing; the reset route tests and the store suite pass.

  **Proof:** `cargo test -p fmcp-store && cargo test -p fmcp-server --test password_reset_routes && cargo test -p fmcp-auth`

  **Touches:** `crates/fmcp-store/src/reset_tokens.rs`, `crates/fmcp-auth/src/reset.rs`

  **Depends on:** U37

  **Result:** `insert_reset_token_row` was already the one INSERT for both paths (replace and the test-only insert). The dead `add_duration_rfc3339` and the three `impl Store` test-only timestamp helpers (`reset_token_expiry`, `resend_cooldown_until`, and the wrapper block) are deleted; the store's timestamp math no longer exists. The arithmetic assertions moved to `fmcp-auth`'s `expiry_helpers_add_the_fixed_durations` test (asserting `reset_expiry` → +30 min and `cooldown_until` → +45 s). `rg -c 'INSERT INTO password_reset_tokens' crates/fmcp-store/src/reset_tokens.rs` = 1; `rg 'add_duration_rfc3339' crates` empty; clippy `-p fmcp-store -p fmcp-auth -p fmcp-server --all-targets -- -D warnings` clean; `cargo test -p fmcp-store` 88/88; `cargo test -p fmcp-auth` 31/31; `password_reset_routes` 7/7.

- [x] U39: `wire_enum!` emits both directions from one list

  **Audit:** DR16

  **Does:** adds `wire_enum!` to `fmcp-core` and rewrites `EventLevel`, `EventKind`, `EndpointKind`, `EventOutcome` to it (DR16).

  **Done when:** the four enums' `as_str`/`FromStr`/serde names all come from the macro (`rg -n 'fn as_str' crates/fmcp-core/src/events.rs` = 1 inside the macro use); a round-trip test over every variant passes; the event route tests pass.

  **Proof:** `cargo test -p fmcp-core events && cargo test -p fmcp-server --test events_routes`

  **Touches:** `crates/fmcp-core/src/events.rs`

  **Depends on:** U38

  **Result:** `wire_enum!` in `events.rs` generates the enum (with `#[serde(rename = ...)]` per variant), `as_str`, `FromStr`, `Display` and the unknown-value error from one `variant => "wire"` list; `EventLevel`, `EventKind`, `EndpointKind`, `EventOutcome` use it. `EventLevel::ALL` stays as its own `impl` (filter-menu order). New test `every_variant_round_trips_wire_and_json` covers every variant's `as_str`/`Display`/`FromStr`/serde round-trip. `rg -n 'fn as_str' crates/fmcp-core/src/events.rs` = 1 (inside the macro); clippy `-p fmcp-core -p fmcp-server --all-targets -- -D warnings` clean; `cargo test -p fmcp-core events` 5/5; `events_routes` 12/12.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U40: `url_is_loopback_http` delegates to `net::`

  **Audit:** DR17

  **Does:** `crate::net::url_scheme_is_http(url) && crate::net::is_loopback_host_of(url)`; the local helper is deleted (DR17).

  **Done when:** `rg -n 'fn url_is_loopback_http' crates/fmcp-core/src` = 1; `crates/fmcp-core/tests/config.rs` passes.

  **Proof:** `cargo test -p fmcp-core --test config`

  **Touches:** `crates/fmcp-core/src/config.rs`

  **Depends on:** U39

  **Result:** `url_is_loopback_http` is now the one-line delegation `crate::net::url_scheme_is_http(url) && crate::net::is_loopback_host_of(url)`; the 19-line local reimplementation of both helpers is gone, so a loopback-policy change lives only in `net.rs`. `rg -n 'fn url_is_loopback_http' crates/fmcp-core/src` = 1; clippy `-p fmcp-core --all-targets -- -D warnings` clean; `cargo test -p fmcp-core --test config` 5/5; lib config tests 10/10 (incl. `cookie_secure_defaults_from_public_base_url`).

## Phase 7: Complexity and performance

- [x] U41: `finish_install` split; one cancel→cleanup stanza

  **Audit:** DR9, DR10

  **Does:** extracts `publish_swap` and `restrict_installed_tree`, moves both fault-injection plants behind one `inject_test_link(&pending, phase)` (DR9); adds `cancel_or(ct, f)` + `with_staging_cleanup(staging, r)` and collapses the three cancel→cleanup→Transient stanzas and the two `match &ct` arms in `ensure_runtime_inner` (DR10).

  **Done when:** `finish_install` is ≤100 lines; `rg -c 'runtime install cancelled' mod.rs` = 1; `rg -n 'match &ct' mod.rs` = 1; the runtime install tests (rollback, cancel) pass.

  **Proof:** `cargo test -p fmcp-mcp connect::runtime`

  **Touches:** `crates/fmcp-mcp/src/connect/runtime/mod.rs`

  **Depends on:** U40

  **Result:** `finish_install` is 91 lines with `publish_swap`, `restrict_installed_tree`, `rollback_swap` and `inject_test_link(&pending, PlantPhase)` extracted; the two `#[cfg(test)]` plants go through the one hook. `install_cancelled()` is the one spelling of the cancel error; `cancel_or(&ct, f)` owns the sole `match &ct` select and `with_staging_cleanup(staging, r)` cleans the staging tree on every error path (permit acquire, fetch, spawn_blocking, checksum mismatch). `rg -c 'runtime install cancelled'` = 1; `rg -n 'match &ct'` = 1 (inside `cancel_or`); clippy `-p fmcp-mcp --all-targets -- -D warnings` clean; `cargo test -p fmcp-mcp connect::runtime` 152/152 (incl. rollback and cancel tests).

- [x] U42: One `cached_launcher_verdict`

  **Audit:** DR11

  **Does:** `enum CacheVerdict { Hit, Healable, Refused(String) }` from `cached_launcher_verdict(&self, rt, command)` used by `check_command_in` and `resolve_command_scoped_in` (DR11).

  **Done when:** `rg -n 'is_installed_for' crates/fmcp-mcp/src/connect/runtime/mod.rs` is inside the helper only; the runtime tests pass.

  **Proof:** `cargo test -p fmcp-mcp connect::runtime`

  **Touches:** `crates/fmcp-mcp/src/connect/runtime/mod.rs`

  **Depends on:** U41

  **Result:** `enum CacheVerdict { Hit, Healable, Refused(String) }` and `cached_launcher_verdict(&self, rt, command) -> Option<CacheVerdict>` (`None` = no digest-verified cache candidate or stale `uv` shims, so callers fall through) live in `connect/runtime/mod.rs`. Both `check_command_in` and `resolve_command_scoped_in` now match on that one verdict, so the duplicated `is_installed_for(..) && (rt.id != "uv" || python_shims_current(..))` predicate and the duplicated healable in-tree-symlink test are gone. `rg -n 'is_installed_for'` leaves only the `is_installed` wrapper (any-launcher semantics used by `ensure_runtime_inner`), the helper, and two test assertions. clippy `-p fmcp-mcp --all-targets -- -D warnings` clean; `cargo test -p fmcp-mcp connect::runtime` 152/152.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U43: `connect/runtime/` split into catalog/trust/install/service

  **Audit:** C1

  **Does:** move-only split into `runtime/{catalog,trust,install,service}.rs` with `mod.rs` as re-exports and tests beside their owners (C1, K8).

  **Done when:** no production file under `connect/runtime/` exceeds 1200 lines; `cargo test -p fmcp-mcp` passes with unchanged test names; `git diff` is moves only (no logic lines).

  **Proof:** `cargo test -p fmcp-mcp && wc -l crates/fmcp-mcp/src/connect/runtime/*.rs`

  **Touches:** `crates/fmcp-mcp/src/connect/runtime/{mod,catalog,trust,install,service}.rs`

  **Depends on:** U42

  **Result:** `connect/runtime/mod.rs` went 6243 -> 151 lines and now holds only `mod` declarations, re-exports and `ArchiveFormat`. The eight responsibilities live in `catalog.rs` (262), `trust.rs` (336), `layout.rs` (384), `install.rs` (1095), `service.rs` (658) and `archive.rs` (854, the extraction half of the former 1261-line `fetch.rs`, which is now 440); `tests.rs` (3537) keeps the module's tests and `mod.rs` declares it `#[cfg(test)] mod tests;` so all 152 `connect::runtime::tests::*` names are unchanged. `layout.rs` was split out of `install.rs` because install otherwise measured 1539 lines; `archive.rs` was split out of `fetch.rs` because the unit's own criterion is "no production file under `connect/runtime/`". Every moved body is byte-identical to HEAD modulo `pub(super)`/`pub(crate)` visibility and rustfmt re-wrapping; the only edits are the widened `sweep_symlink_containment`/`canonicalize` visibility (called from `install.rs`) and `super::catalog::Arch`/`Libc` paths in `RuntimeService::for_test`. clippy `-p fmcp-mcp --all-targets -- -D warnings` clean; `cargo test -p fmcp-mcp` 239+77+10+1+9+36+6 passing, `connect::runtime` 152/152 with an identical name list; `bash scripts/verify.sh` all stages passed.

- [x] U44: `router()` merges per-domain route builders

  **Audit:** C2

  **Does:** per-domain `fn *_routes() -> Router` merged in `router()`; layers stay where the ordering comment lives (C2).

  **Done when:** `router()` is ≤40 lines and the ordering comment is unchanged; `cargo test -p fmcp-server --test guard_routes` and the route suites pass.

  **Proof:** `cargo test -p fmcp-server --test guard_routes`

  **Touches:** `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/src/handlers.rs`

  **Depends on:** U43

  **Result:** `router()` is 19 lines. The 28-route table now lives in ten per-domain builders - `health_routes`, `auth_routes`, `admin_session_routes`, `mcp_server_routes`, `oauth_routes`, `catalog_routes`, `events_routes`, `dashboard_routes`, `virtual_key_routes`, `virtual_mcp_routes` - merged by `domain_routes()`; the five-layer stack moved verbatim into `security_layers(router, &state)`. The `/ship B2` comment inside `router()` (routes added after a layer bypass it) and the layer comments moved with their code, so the ordering statement still sits where the ordering happens; `with_state` stays the last call. Route set unchanged, proven by `cargo test -p fmcp-server`: all suites green (`guard_routes` 13/13, `mcp_servers_routes` 30/30, `oauth_routes` 10/10, `admin_routes` 43/43); clippy `-p fmcp-server --all-targets -- -D warnings` clean.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U45: `validate_wiring` takes the record

  **Audit:** C3

  **Does:** `validate_record(&McpServerRecord)` called from `create` and `update`; `wiring_input` and its clones are deleted (C3).

  **Done when:** `rg -n 'wiring_input' crates/fmcp-server/src` returns nothing; the server route tests pass.

  **Proof:** `cargo test -p fmcp-server --test mcp_servers_routes`

  **Touches:** `crates/fmcp-server/src/handlers/mcp_servers.rs`

  **Depends on:** U44

  **Result:** `validate_wiring(&McpServerRecord, allow_cidrs)` reads `rec.transport`/`rec.url`/`rec.command` directly; `wiring_input` and its eight `.clone()`s are deleted, and `rg -n 'wiring_input' crates/fmcp-server/src` returns nothing. Both `create` and `update` now validate the record they are about to store, which also removes the latent trap the audit named: a partial PUT that leaves `url`/`command` unset in the DTO but unchanged in the record is now checked against the merged values rather than `None`. Validation still precedes every write on both paths (checked at the call sites). The two unit tests now build a `wiring_record(..)` fixture instead of a `ServerInput`. `cargo test -p fmcp-server` all suites green (`mcp_servers_routes` 30/30); clippy `-p fmcp-server --all-targets -- -D warnings` clean.

- [x] U46: `visible_tools` allocates only on insert

  **Audit:** C7

  **Does:** groups grants once into a `HashMap<&GrantTarget, Vec<…>>`, compares borrowed targets, uses `Entry::Vacant` (C7).

  **Done when:** `cargo bench -p fmcp-core --bench visible_tools -- --test` passes and the `large` shape's per-call allocation drops (before/after numbers recorded in the unit's trail row); `cargo test -p fmcp-core` passes.

  **Proof:** `cargo test -p fmcp-core && cargo bench -p fmcp-core --bench visible_tools -- --test`

  **Touches:** `crates/fmcp-core/src/grants.rs`

  **Depends on:** U45

  **Result:** grants are grouped once into `grants_by_vmcp`/`grants_by_server` keyed by `&str` and rules into `rules_by_vmcp`, so every per-check target comparison is a borrowed `&str` instead of a `GrantTarget::...(x.to_owned())`; both insert sites use `or_insert_with_key`, so the `ExposedTool` (and its deep-cloned `input_schema`) is built only on a vacant name. `GrantTarget` gained `#[derive(Hash)]`, which is the key type it always wanted. The allocation drop was measured with a counting global allocator in the bench before being removed: it needs `unsafe impl GlobalAlloc`, which `semgrep p/rust` blocks as a blocking finding and `CONSTRAINTS.md` forbids suppressing, so the bench ships clean and the numbers are recorded here rather than pinned by an instrument. Measured: `large` 16420 -> 15306 allocations/call (-1114, -6.8%), `medium` 2500 -> 1991 (-509, -20.4%), `small` 77 -> 77 (no duplicate names to skip). Wall time is unchanged within noise (`large` 977.71 -> 904.22 us): the removed clones are JSON-heavy but not the dominant cost, which is glob matching. `cargo test -p fmcp-core` 58/58; `cargo bench -p fmcp-core --bench visible_tools -- --test` Success; clippy clean.

- [x] U47: Trusted-host allowlist computed once

  **Audit:** O2

  **Does:** computes the list once on `AppState` (or `OnceLock` on `Config`) and passes `&[String]` (O2).

  **Done when:** `middleware.rs` and `mount.rs` no longer clone/re-parse per request (a counter asserts one build per process); the guard and mount route tests pass.

  **Proof:** `cargo test -p fmcp-server --test guard_routes --test inbound_mount`

  **Touches:** `crates/fmcp-server/src/middleware.rs`, `crates/fmcp-server/src/handlers/mount.rs`, `crates/fmcp-core/src/config.rs`

  **Depends on:** U46

  **Result:** `AppState.trusted_hosts: Arc<[String]>` is built once in `AppStateBuilder::build()` from `cfg.trusted_host_allowlist()`; `admin_host_origin_guard` and the `/mcp` mount's host check read that field instead of calling the config method per request, so neither clones the `Vec` nor re-parses `public_base_url`'s host any more. `rg -n 'trusted_host_allowlist' crates/fmcp-server` now finds only the doc references and the one call in `build()`. A new `trusted_hosts_are_built_once_from_config` state test pins the field to the config's list (including the `public_base_url` host and the env-normalized bare form), so the wiring is checked rather than assumed. `cargo test -p fmcp-server --test guard_routes --test inbound_mount` 13/13 and 7/7; full `cargo test -p fmcp-server` green; clippy clean. The done-when counter is `Config::trusted_host_allowlist_builds` (test-fixtures only, per-`Config` so parallel tests cannot perturb it): the state test reads the count across one explicit call plus `AppStateBuilder::build()` (2) and then drives both guards twice each — `/api/me` and `/mcp` at an allowed and a denied Host — asserting the count stays 2, so a per-request rebuild fails the test. Mutation check: moving one guard back to `cfg.trusted_host_allowlist()` failed it with count 6 instead of 2.

**Checkpoint:** `bash scripts/verify.sh`.

- [x] U48: The two `[INFERENCE]` claims become measured facts

  **Audit:** O5

  **Does:** one integration test shows H1's growth shape (registered layer-2 sessions per inbound session × server over a scripted session) and one shows N1/N2's query count on the 20×5 shape (both recorded in the audit's O5).

  **Done when:** both numbers are printed by the tests and written into the audit O5 item with the command that produced them; the tests assert the post-fix numbers (sessions 0 after close; constant query count).

  **Proof:** `cargo test -p fmcp-mcp --test manager && cargo test -p fmcp-server --test dashboard_routes`

  **Touches:** `crates/fmcp-mcp/tests/manager.rs`, `crates/fmcp-server/tests/dashboard_routes.rs`, `docs/audits/2026-12-27-code-quality-audit.md`

  **Depends on:** U47

  **Result:** both claims are now executed, and the audit's O5 plus the H1/N1 evidence blocks carry the numbers and the commands. `session_table_growth_is_sessions_times_servers_then_zero` (`tests/manager.rs`) prints `4` layer-2 sessions for 4 inbounds x 1 server and `0` after each inbound is deregistered; the end-to-end streamable path was already proven by `inbound_http::streamable_session_close_deregisters_its_layer2_sessions` (DELETE -> 0), which is the level that owns the purge (`SessionRelayInner::drop`), so the new test measures the growth shape rather than re-asserting the handler. `dashboard_query_count_is_constant_in_vmcp_count` (`tests/dashboard_routes.rs`) prints `7` statements for `GET /api/dashboard/summary` on 20 VMCPs x 5 members, against the pre-fix `4 + 2E + sum(S)` = 144, using the existing `query_log` harness. Both tests print their number, so the audit cites a command rather than an argument. `cargo test -p fmcp-mcp --test manager` and `cargo test -p fmcp-server --test dashboard_routes` green.

- [x] U49: Audit document closed with unit, commit and proof per item

  **Audit:** closure

  **Does:** adds the `**status:** closed — U<n>, <sha>` line to all 69 findings, adds the closed-count row to the header, replaces "Suggested order" with a pointer to `tasks/plan.md`, and updates `CHANGELOG.md` for the user-visible changes (U0, U1).

  **Done when:** the closed-count row equals the header's 69; `rg -c '\*\*status:\*\* closed' docs/audits/2026-12-27-code-quality-audit.md` = 69; every status names a commit that exists on `audit-code-1`.

  **Proof:** `rg -c '\*\*status:\*\* closed' docs/audits/2026-12-27-code-quality-audit.md` = 69 && `bash scripts/verify.sh`

  **Touches:** `docs/audits/2026-12-27-code-quality-audit.md`, `CHANGELOG.md`

  **Depends on:** U48

  **Result:** all 69 findings carry `**status:** closed — U<n>, <sha>`, and every named commit is an ancestor of `audit-code-1` (checked with `git merge-base --is-ancestor` over all 69). The header gained a closed-count row ("Closed: 69 of 69"); "Suggested order" is replaced by a pointer to `tasks/plan.md` and `tasks/todo.md`; `CHANGELOG.md` records the two user-visible fixes (O4's misclassification and C5's concurrent-reset failure). `rg -c '\*\*status:\*\* closed' docs/audits/2026-12-27-code-quality-audit.md` = 69.
