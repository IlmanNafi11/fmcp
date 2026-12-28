# FMCP code-quality audit — 2026-12-27

**Scope:** the whole workspace at commit `c1ae98a` (merge of PR #25). Working tree was clean when the audit started.
**Mode:** report only. No source, test, or design file was modified. The Straye design project was not touched.
**Gates on the audited commit:** `cargo fmt --all -- --check` → 0, `cargo clippy --workspace --all-targets -- -D warnings` → 0, `cargo test --workspace` → 0 (788 tests passed, 0 failed).

| Axis | Findings |
|---|---|
| Memory leak / unbounded growth | 8 |
| N+1 queries and remote calls | 16 |
| Dead code | 15 |
| Duplication (DRY) | 17 |
| Needless complexity | 7 |
| Performance (per-request allocation) | 1 |
| Test reliability | 1 |
| Other (cross-cutting) | 3 |

**69 findings total.** Grouped by the section they appear in: 3 high, 37 medium, 28 low.

**Closed:** 69 of 69 — one unit and one commit per finding, recorded in `tasks/plan.md` and `decisions.tsv`; each finding carries a `**status:**` line naming its unit and commit.

Three severity corrections the section headings do not show:

- **C5** is a user-visible bug: a deferred-`BEGIN` snapshot upgrade in the password-reset path that fails under concurrency. It is counted in the 28 low only because it sits in the complexity section; treat it as high.
- **O4** is a user-visible symptom as well as a flaky test: a dead upstream can surface to clients as "authorization required". It is counted under test reliability; treat the classification question as high.
- Five duplication items (DR4, DR5, DR9, DR10, DR12) have medium impact and belong with the medium block rather than the `low` duplication group.

Because `cargo clippy -D warnings` is a hard, green gate, nothing here is a lint. Every finding is something the compiler and the linter cannot see: a lifecycle that never ends, a loop that fans out into round trips, a symbol nothing reaches, or a block written twice.

---

## How each finding is proven

Every finding quotes the offending code with `file:line` from a read performed against this commit, and names the command that shows it. Where a claim needed a measurement, the command and its output are in the finding.

The one graph query used (dead-code sweep) was checked against `rg` and failed in isolation: the graph's `DEFINES` edges make every method look referenced. **The `rg` caller sweep is the authority** for dead code in this report, not the graph.

Corrections made during the audit, recorded because they change the remedy:

- `bare_host` in `middleware.rs` is a re-export of `fmcp_core::net::bare_host`, not a duplicate. Dropped.
- `ConfigBlock` and `CopyEndpointButton` **do** clear their timers on unmount (`ConfigBlock.tsx:20`, `CopyEndpointButton.tsx:27`). An earlier draft of this audit claimed otherwise from a partial read. Dropped.
- `badgeVariant`/`statusLabel` diverge in *formatting*, not behaviour: the dot colour is identical to `statusTone`. Rated medium, not high.
- `SessionsActive` is **not** dead: `crates/fmcp-mcp/tests/inbound_http.rs:506-670` reads it to prove sessions return to 0. It is a test-observability counter that ships in production. Rated low.
- `primitives-smoke.test.tsx` covers Sheet/dropdown-menu/alert-dialog/select only, so deleting the dead table/card primitives does not delete coverage.

---

## High

### H1 — Streamable sessions never deregister from `UpstreamManager::sessions`

**status:** closed — U11, 7324cac
- **axis:** leak
- **evidence:** `crates/fmcp-mcp/src/manager.rs:730-733` inserts; the only production remover is `InboundHandler::close()` (`crates/fmcp-mcp/src/inbound/handler.rs:679`).
```rust
// manager.rs:730
lock_recover(&self.sessions)
    .entry(server_id.to_string())
    .or_default()
    .insert(inbound_id.to_string(), session_ct);
```
- **mechanism:** `session()` inserts one `CancellationToken` per (server, inbound session). `close()` has exactly one production caller, the SSE path (`crates/fmcp-mcp/src/inbound/sse.rs:245`). Streamable sessions end through `ReapingSessionManager::close_session`, and that reaper only unbinds the owner row (`crates/fmcp-server/src/handlers/mount.rs:458-466`, comment: "Streamable sessions now reap their owner binding on close"). So a streamable session that calls tools on S servers leaves S tokens and 2×S `String` keys resident until that server is removed, disabled, or updated (`close_sessions` runs only on those changes, `manager.rs:567/612/621`).
- **measured:** `rg -n 'deregister_session|\.close\(\)\.await' crates/fmcp-mcp/src crates/fmcp-server/src` → `close()` in production only at `sse.rs:245`; `deregister_session` defined at `manager.rs:412`, called only from `handler.rs:679`.
- **remedy:** make the streamable close path call the same teardown the SSE path uses. Cheapest correct move: key `sessions` by the relay's session id and purge it in `Drop for SessionRelayInner` (so cancellation and error paths are covered too), or have `close_session` call `deregister_session` with the session id it already holds.
- **user impact:** none. This is a slow RSS climb proportional to sessions × servers touched, invisible until the process is restarted.
- **measured (U48):** `cargo test -p fmcp-mcp --test manager session_table_growth -- --nocapture` → `4` sessions for 4 inbounds × 1 server, `0` after deregistering each inbound; the streamable close path is proven end to end by `inbound_http::streamable_session_close_deregisters_its_layer2_sessions` (DELETE → 0).

### H2 — `apply_change` and `teardown` detach the supervisor instead of bounding it

**status:** closed — U13, fd373cf
- **axis:** leak
- **evidence:** `crates/fmcp-mcp/src/manager.rs:601-611` (`quiesce_bounded`, correct) vs `:563-566` and `:615-621` (drop only).
```rust
// quiesce_bounded — awaits, then aborts
let abort = h.task.abort_handle();
if tokio::time::timeout(bound, h.task).await.is_err() { abort.abort(); }

// teardown — drops the handle
let old = lock_recover(&self.servers).remove(server_id);
if let Some(h) = old { h.ct.cancel(); }
```
- **mechanism:** dropping a `JoinHandle` only detaches the task; the file says so itself (`:604-605`). A supervisor wedged in an await that ignores `ct` survives handle removal forever. The file documents that this happens (`:589-590`, `:818-826`), and `quiesce_aborts_a_never_acking_supervisor_at_the_bound` (`:1864`) proves only the quiesce path is bounded. `teardown` is reached from `Change::Removed`, `Change::Disabled`, and the `!rec.enabled` arm (`:559`, `:621`).
- **correction to an earlier claim:** on `Change::Updated` the old handle is cancelled but **not** detached-and-replaced. The server stays absent from `servers` until the new supervisor's first status publish (`manager.rs:494`), so the old task does not still serve. The real cost is the lingering task, not two live supervisors.
- **remedy:** `teardown` calls `self.quiesce_bounded(server_id, QUIESCE_BOUND).await` and then purges the caches; delete the duplicate remove/cancel block. `apply_change`'s Updated branch keeps its own path or reuses the same helper.
- **user impact:** none visible. A wedged task holds its snapshot/status state and its share of memory until restart.

### H3 — `today_summary` materialises every gateway row of the day on a polled endpoint

**status:** closed — U2, 2c10eac
- **axis:** performance (memory per request)
- **evidence:** `crates/fmcp-store/src/events.rs:557-584`
```rust
let rows = sqlx::query(
    "SELECT duration_ms, outcome FROM events \
     WHERE kind = 'gateway' AND at >= ?1 AND at < ?2")
    .bind(&start).bind(&end)
    .fetch_all(&self.pool).await?;          // no LIMIT, no aggregate
let mut durations: Vec<i64> = Vec::with_capacity(rows.len());
```
- **mechanism:** the query returns every gateway event of the current UTC day to compute three scalars (`total`, `p95_ms`, `errors`). A gateway at 100k requests/day makes each `GET /api/dashboard` allocate 100k row buffers plus a 100k-entry `Vec<i64>`, and the page polls. Retention has no row-count cap (`events.rs:596`), so this grows with traffic, not with data the user asked for.
- **remedy:** `SELECT COUNT(*), SUM(outcome = 'error') FROM events WHERE kind='gateway' AND at >= ?1 AND at < ?2` for the two counters, and take p95 from a `ORDER BY duration_ms LIMIT 1 OFFSET ?` with the rank computed from the count. Two round trips, O(1) memory.
- **user impact:** dashboard latency and RSS spike on a busy gateway; worsens exactly when traffic is highest.

---

## Medium — leaks

### M1 — `clients` cache is never purged; a removed server keeps its decrypted-secret HTTP client

**status:** closed — U12, 6b3609e
- **axis:** leak
- **evidence:** `crates/fmcp-mcp/src/manager.rs:143` (field), `:363-372` (insert-only).
```rust
clients: std::sync::Mutex<HashMap<String, (u64, reqwest::Client)>>,
...
cache.insert(rec.id.clone(), (stamp, client.clone()));
```
- **mechanism:** no `remove(` on `clients` anywhere in production. `apply_change`/`teardown` purge `view_stamps`, `snapshots`, `tool_versions` but not `clients`, so each server ever created with an API key or headers keeps a `reqwest::Client` whose default headers carry the decrypted secret, plus its connection pool, for process lifetime.
- **measured:** `rg -n 'clients' crates/fmcp-mcp/src/manager.rs` → 143, 207, 363 and test reads; zero `remove`.
- **remedy:** one `fn purge_server(&self, id: &str)` removing `view_stamps`, `snapshots`, `tool_versions`, and `clients`; call it from `teardown` only (see DRY-1, which fixes the same three-way split).
- **user impact:** none visible. It is a secret-lifetime and memory issue, not a functional one.

### M2 — SSE disconnect watcher's own sender clone keeps the response open after the session ends

**status:** closed — U12, 6b3609e
- **axis:** leak
- **evidence:** `crates/fmcp-mcp/src/inbound/sse.rs:222` (`watch_tx = server_tx.clone()`) and `:230` (serve task ends at `:245`).
- **mechanism:** the serve task drops `PollSender(server_tx)` when `handler_for_spawn.close()` runs, but the watcher still owns `watch_tx`, so `server_rx` never yields `None`. The `Sse` body therefore never terminates and keeps sending keep-alives while the watcher waits for a receiver drop that can only come from the client disconnecting. Any server-side session end leaves one task and one HTTP response held until the client gives up. The code's own comment covers only the client-disconnect direction.
- **remedy:** retain the watcher `JoinHandle` and abort it in the serve task after `close()`, or replace the watcher with a `oneshot`/`Notify` the serve task fires — then dropping `server_tx` alone closes `server_rx`.
- **user impact:** none visible; a held response and task per server-ended session.

### M3 — `RelaySink::progress_tokens` can leak an entry when the session disappears mid-call

**status:** closed — U14, 1c481a1
- **axis:** leak
- **evidence:** `crates/fmcp-mcp/src/inbound/handler.rs:904-914`.
```rust
if let Some(value) = &client_token_value
    && let Some(conn) = self.relay.session_for(&server_id).await
    && let Some(sink) = conn.relay().relay_client().inbound_sink()
{ sink.forget_progress_token(value); }
```
- **mechanism:** the set (`connect.rs:403-427`) has no other eviction path. If `session_for` returns `None` after the call (reconnect/teardown between register at `:889` and this block), the token stays registered for the life of that inbound session.
- **remedy:** bind the `RelaySink` used at `:889` and forget through that same handle in a `Drop` guard, so cancel/error paths clean up too.
- **user impact:** none visible; bounded by the number of cancelled calls in a long session.

### M4 — `stdio-homes/<server_id>` trees are never reclaimed on delete

**status:** closed — U15, 7f53eb5
- **axis:** leak
- **evidence:** created at `crates/fmcp-mcp/src/connect/stdio.rs:116-127` (0700 chain + `tmp`); path from `runtime/mod.rs:2138-2155`; delete path `crates/fmcp-server/src/handlers/mcp_servers.rs:708-721` removes the DB row and the supervisor entry only.
- **mechanism:** every managed stdio server gets `<data_dir>/stdio-homes/<id>/{,tmp}` on each spawn, holding its HOME/TMPDIR caches and credentials. Nothing removes it on delete, disable, or startup.
- **measured:** `rg -n 'stdio-homes|per_server_home' crates --type rust` → create/set sites and tests only; no `remove_dir_all` on that path.
- **remedy:** on `Change::Removed`, `remove_dir_all(runtime.per_server_home(&id))` with the same symlink-refusing sweep the cache uses; or sweep `stdio-homes/*` at boot for ids with no record.
- **user impact:** none; disk growth proportional to deleted stdio servers.

### M5 — Full telemetry queue logs one `warn!` per dropped event

**status:** closed — U10, 3f10ab4
- **axis:** leak (log amplification)
- **evidence:** `crates/fmcp-server/src/telemetry.rs:103-114`; capacity 1024 (`:24`), batch 256 (`:26`), 50 ms retry (`:29`).
- **mechanism:** while SQLite is slow or erroring, every inbound MCP request past 1024 queued events emits a full `warn!` line. A sustained 1k rps against a stalled writer produces ~1k log lines/s, during the exact incident telemetry exists to record.
- **remedy:** warn at most once per second with the running `dropped` count (an `AtomicU64` last-warn stamp); fold the `Closed` arm into the same counter.
- **user impact:** log volume and disk pressure during an incident.

### M6 — The log-list key facet scans every keyed row of the day to keep one label each

**status:** closed — U2, 2c10eac
- **axis:** leak (memory per request)
- **evidence:** `crates/fmcp-store/src/events.rs:489-513`
```rust
let key_options_sql = "SELECT virtual_key_id, virtual_key_display_id FROM events \
     WHERE at >= ?1 AND at < ?2 AND virtual_key_id IS NOT NULL \
     ORDER BY at ASC, id ASC";                       // no LIMIT, no GROUP BY
...
key_labels.insert(id, label);                        // last write wins -> only newest label survives
```
- **mechanism:** the query's own `ORDER BY` plus last-write-wins prove only the newest row per key is needed, but all N keyed rows of the day are fetched and decoded to produce at most K entries (K = distinct keys, typically < 20). N is unbounded by design; K is tiny. This runs on every `GET /api/events` alongside a correct `GROUP BY` counts query right below it.
- **remedy:** `SELECT virtual_key_id, virtual_key_display_id FROM events WHERE id IN (SELECT MAX(id) FROM events WHERE at >= ?1 AND at < ?2 AND virtual_key_id IS NOT NULL GROUP BY virtual_key_id)`.
- **user impact:** log page latency and memory on a busy gateway.

---

## Medium — N+1

The batch helpers needed for all of these already exist: `list_vmcp_rules` (`virtual.rs:448`, one query for every VMCP's rules) and `McpServersRepo::list` (`mcp_servers.rs`). Three separate handler paths loop per-id instead.

### N1 — `GET /api/virtual-mcp` runs 1 + Σ(2 + S) queries for V VMCPs with S members each

**status:** closed — U3, a67c631
- **evidence:** `crates/fmcp-server/src/handlers/virtual_mcp.rs:421-428`, `:384-386`, `:255-295`.
- **mechanism:** `list_vmcps` is one query. Each VMCP then costs `tools_for_vmcp` = `get_vmcp` SELECT + rules SELECT (`crates/fmcp-store/src/virtual.rs:498-511`), plus one `registry.get` per **distinct** member server inside `breakdown` (`virtual_mcp.rs:269`; deduplicated by `seen` at `:265`). So the total is `1 + Σ(2 + Sᵢ)` = `1 + 2V + ΣS`. For 20 VMCPs × 5 members that is **141 queries per call**, and the page polls every 5 s (`ui/src/pages/VirtualMcp.tsx:66`) → ~28 queries/s at idle.
- **the bulk path exists and is unused:** `list_vmcp_rules` is called only by its own test (`virtual.rs:884`), and its doc comment says "so the list endpoint never issues an N+1".
- **remedy:** one `list_vmcps()` + one `list_vmcp_rules()` (map by VMCP id) + one `McpServersRepo::list()` into a map; pass both maps into `breakdown`; drop the `get_vmcp` pre-check in `tools_for_vmcp` for the list path.
- **measured after the fix (U48):** `cargo test -p fmcp-server --test dashboard_routes dashboard_query_count_is_constant -- --nocapture` → `7` statements on 20 VMCPs × 5 members, against the pre-fix `4 + 2E + ΣS` = 144.

### N2 — `GET /api/dashboard/summary` repeats N1 on a 10 s poll

**status:** closed — U3, a67c631
- **evidence:** `crates/fmcp-server/src/handlers/dashboard.rs:96-104`; poll at `ui/src/api/dashboard.ts:42-49` (`DASHBOARD_POLL_MS = 10_000`).
- **mechanism:** identical shape to N1, but only for **enabled** VMCPs (E of them), plus `list_keys` and `today_summary`: `4 + 2E + ΣS` queries per poll (the `4` is `list_vmcps`, `list_keys`, `today_summary`, and the server-list read). At 10 s intervals with 20 enabled VMCPs × 5 members that is ~144 queries per poll, ~14 queries/s at idle.
- **remedy:** same maps as N1; `breakdown` takes the pre-loaded server map.

### N3 — `breakdown` re-queries every member server per call

**status:** closed — U3, a67c631
- **evidence:** `crates/fmcp-server/src/handlers/virtual_mcp.rs:259-270` — `registry.get(&rule.server_id).await?` per distinct member, on every `get`, `view_detail`, `create`, `update`, and `set_tools` response.
- **mechanism:** one `SELECT … WHERE id = ?` per member where one `list()` would serve all of them.
- **remedy:** `breakdown` takes `&HashMap<String, McpServerRecord>`; callers load the map once.

### N4 — `GET /api/catalog` runs 8 `SELECT EXISTS` per request

**status:** closed — U4, 5eda3e9
- **evidence:** `crates/fmcp-server/src/handlers/catalog.rs:50-51`; `crates/fmcp-store/src/slug_registry.rs:87-92`; `CATALOG.len() == 8` (`crates/fmcp-store/src/catalog.rs:255`).
- **mechanism:** the catalog is static; 8 round trips per request for a fixed list, on every Servers page visit.
- **remedy:** `claimed_slugs() -> HashSet<String>` (one `SELECT slug FROM endpoint_slugs`), mark entries from the set.

### N5 — `GET /api/virtual-keys/{id}/view` resolves each grant target with its own query

**status:** closed — U5, 149f2a1
- **evidence:** `crates/fmcp-server/src/handlers/virtual_keys.rs:434-451`.
- **mechanism:** one `get`/`get_vmcp` per distinct target (N+M queries), plus `list.iter_mut().find` making target resolution O(grants²).
- **remedy:** pre-load `McpServersRepo::list()` and `list_vmcps()` into maps; replace the `Vec`+`find` with a `HashMap<&str, usize>` index.

### N6 — `visible_for` slow path issues one `repo.get` per granted server

**status:** closed — U6, 6081efd
- **evidence:** `crates/fmcp-mcp/src/inbound/handler.rs:509-519`.
- **mechanism:** a union key over N servers costs N sequential round trips for one `tools/list`, and each streamable session starts with an empty `view_cache` (`handler.rs:193`), so every new session pays N again.
- **remedy:** `ServerRepo::get_many(&[String])` returning a map in one `IN (...)` query.

### N7 — Boot and every change re-read the same record

**status:** closed — U6, 6081efd
- **evidence:** `crates/fmcp-mcp/src/manager.rs:376-388` then `:434` (`spawn_supervisor` re-reads by id) and `:452` (`secrets`).
- **mechanism:** `start_all` costs 1 + 2N instead of 1 + N; `apply_change` reads the record at `:546` then again inside `spawn_supervisor`.
- **remedy:** `spawn_supervisor_with(rec, secrets, ct)` so callers pass the record they hold.

### N8 — `check_write_target`/`check_write_parent` canonicalize the same paths twice per archive entry

**status:** closed — U16, fc13274
- **evidence:** `crates/fmcp-mcp/src/connect/runtime/fetch.rs:917-977`.
- **mechanism:** `check_write_target` calls `check_write_parent` (which canonicalizes dest and parent) and then canonicalizes both again; each archive entry makes 3 such calls (`:585,592,601,612,678,687`), so ~12 realpath walks per entry where 2 suffice. A Node archive ships thousands of files.
- **remedy:** canonicalize dest once per archive in `extract_archive`, pass it in, and delete the duplicate block from `check_write_target`. `sweep_symlink_containment` (`:1054-1078`) already has the right shape.

### N9 — Zip extraction opens and validates every entry twice

**status:** closed — U16, fc13274
- **evidence:** `crates/fmcp-mcp/src/connect/runtime/fetch.rs:738-861` — pass 1 `:750-786`, pass 2 `:787-861`.
- **mechanism:** `read_zip_symlink_body` (`:765` and `:802`) and `check_link_target` (`:766` and `:803`) run twice per symlink entry; the second pass re-does validation the first already performed, and the two copies can drift.
- **remedy:** carry `(name, is_symlink, body, size, mode)` from pass 1 (bodies are capped at 4 KiB), so pass 2 never reopens for validation.

### N10 — `VirtualMcpFormDialog` issues one `/tools` request per attached server

**status:** closed — U18, e0d7554
- **evidence:** `ui/src/pages/views/virtual-mcp/VirtualMcpFormDialog.tsx:185` and `:225`, both calling `useServerTools(server.id)`; rendered per entry at `:464` and `:530`; hook at `ui/src/api/servers.ts:586-594`.
- **mechanism:** with N attached servers the dialog issues N unique `/api/mcp-servers/{id}/tools` requests. react-query dedupes by key, so it is N requests, not 2N — but the list payload already carries `toolCount`, and the group at `:225` computes the same `tools.length` the row at `:185` needs.
- **remedy:** query once per server and pass `tools` down to both `AttachedServerRow` and `AttachedServerGroup`; delete the second hook call and the `onKnownTools` round trip it feeds.

### N11 — Telemetry writes up to 256 single-row `INSERT`s per transaction

**status:** closed — U10, 3f10ab4
- **evidence:** `crates/fmcp-server/src/telemetry.rs:26` (`BATCH_MAX = 256`) → `crates/fmcp-store/src/events.rs:327-350`.
```rust
for event in events {
    sqlx::query(INSERT_EVENT_SQL) /* 12 binds */ .execute(&mut *tx).await?;
}
```
- **mechanism:** it is one transaction, so not a durability N+1, but it is up to 256 statement executions plus 256 `String`/`Option` binds per batch where one multi-row `INSERT … VALUES (…),(…),…` would do. Under load the writer's throughput bounds the queue, which is what feeds M5.
- **remedy:** build one `INSERT` with a values list of length `events.len()`, bound in a loop; keep the single transaction.

### N12 — `VirtualRepo` is 2085 lines with three responsibilities

**status:** closed — U7, 75d94a0
- **evidence:** `crates/fmcp-store/src/virtual.rs` — VMCP CRUD (`:317-544`), key/grants (`:100-200`, `virtual_keys.rs` 362+), and rule management.
- **mechanism:** one `impl VirtualRepo` holds three table families; `list_vmcp_rules` and `tools_for_vmcp` sit 50 lines apart and are the pair N1/N2 need.
- **remedy:** split `vmcp.rs`, `keys.rs`, `rules.rs` under a `virtual/` module, as `connect/` already does.

### N13 — Grant and rule writes are 1 + |G| statements inside one transaction

**status:** closed — U8, c306c2c
- **evidence:** `crates/fmcp-store/src/virtual_keys.rs:52-59`, `:210-212`, `:344-346`; `crates/fmcp-store/src/virtual.rs:553-566`
```rust
sqlx::query("DELETE FROM virtual_key_grants WHERE key_id = ?")
for grant in grants {
    insert_grant(conn, key_id, grant).await?;   // one INSERT per grant
}
```
- **mechanism:** `set_grants`, `create_key_with_grants`, and `rotate_key` each run one `INSERT` per grant; `set_vmcp_tools`/`update_vmcp` do the same per rule. A 50-grant key is 51 statements per save, and key saves are admin actions on a form that submits every grant at once.
- **remedy:** one multi-row `INSERT INTO virtual_key_grants (...) VALUES (...),(...),…` built from the slice (7 columns, so chunk at ~4000 rows); same for `virtual_mcp_tools`. Keep the `DELETE`.
- **user impact:** a slow save on a key with many grants; worse on a WAL-checkpointing SQLite.

### N14 — Boot reseal runs one autocommit `UPDATE` per legacy row

**status:** closed — U9, c6b108a
- **evidence:** `crates/fmcp-store/src/mcp_servers.rs:243-256`; `crates/fmcp-store/src/oauth_credentials.rs:48-56`; both called from `crates/fmcp-server/src/boot.rs:22`
```rust
for (id, auth_enc, env_enc) in rows {
    sqlx::query("UPDATE mcp_servers SET auth_config_enc = COALESCE(?, auth_config_enc), ...")
        .bind(&new_auth).bind(&new_env).bind(&id)
        .execute(&self.pool)            // no transaction: one commit + fsync per row
```
- **mechanism:** each row is its own transaction, so N rows means N WAL commits and N fsyncs on the boot path. It runs only while legacy ciphertext remains, but on a large install that is one slow boot after every upgrade.
- **remedy:** wrap each pass in one `BEGIN IMMEDIATE` transaction, and share one `reseal_and_update` helper between the two repos.
- **user impact:** boot time proportional to row count during the migration window.

### N15 — `GET /api/catalog` issues one `EXISTS` per catalog entry

**status:** closed — U4, 5eda3e9
- **evidence:** `crates/fmcp-server/src/handlers/catalog.rs:48-51`; `crates/fmcp-store/src/catalog.rs:213-215`
```rust
for entry in fmcp_store::catalog::CATALOG {
    let configured = reader.slug_configured(entry.slug).await?;   // SELECT EXISTS ... per entry
```
- **mechanism:** 8 entries (`catalog.rs:255` asserts the length) means 8 round trips where one `SELECT slug FROM endpoint_slugs` plus a `HashSet` lookup answers all eight.
- **remedy:** add `SlugRegistryRepo::claimed_slugs()` and make `slug_configured` a set lookup.
- **user impact:** a small fixed cost on a rarely-loaded page.

### N16 — `tools_for_vmcp` re-reads the VMCP row its caller already holds

**status:** closed — U3, a67c631
- **evidence:** `crates/fmcp-store/src/virtual.rs:498-507`; callers at `handlers/mount.rs:94→97`, `handlers/virtual_mcp.rs:384-385`, `handlers/dashboard.rs:93→100`
```rust
pub async fn tools_for_vmcp(&self, vmcp_id: &str) -> Result<Vec<VmcpToolRule>, FmcpError> {
    if self.get_vmcp(vmcp_id).await?.is_none() {      // re-reads the row the caller just fetched
        return Err(FmcpError::NotFound("virtual mcp not found".into()));
    }
```
- **mechanism:** every call is 2 queries and the first one re-reads a row the caller fetched one line earlier. `list_vmcp_rules()` (`virtual.rs:448`, whose doc comment says "so the list endpoint never issues an N+1") has zero production callers, so the batched path that already exists is unused.
- **remedy:** have `dashboard`/`virtual_mcp::list` call `list_vmcp_rules()` once and index by id; drop the existence `SELECT` from the single-VMCP path.
- **user impact:** adds to N1/N2 on the two polled endpoints.

---

## Medium — dead code

### D1 — 14 UI symbols across 9 module areas are unreachable from any screen

**status:** closed — U17, 966abe4
Each name appears only in its own defining file (or only in tests):

| Symbol | File | Reachable from |
|---|---|---|
| `ToolPicker` | `ui/src/components/ToolPicker.tsx:60` | nothing (`ToolGroup.tsx:28` is the live one) |
| `ServerStatusBadge` | `ui/src/pages/views/ServerStatusBadge.tsx:18` | nothing, source or test |
| `EmptyState` | `ui/src/components/EmptyState.tsx:19` | nothing (3 hand-rolled copies, D4) |
| `ui/table` | `ui/src/components/ui/table.tsx` | nothing (4 raw `<table>`s) |
| `ui/card` | `ui/src/components/ui/card.tsx` | nothing |
| `useVmcpPreview`, `useSetVmcpTools` | `ui/src/api/virtual.ts:430,476` | tests only |
| `rulesToGroups`, `groupsToVmcpInputs` | `ui/src/api/virtual.ts:325,352` | tests only |
| `buildConnectSnippets`, `ConnectSnippet`, `ConfigLanguage` | `ui/src/lib/connect.ts:193,26` | tests only |
| `LOG_LEVEL_LABELS`, `LOG_LEVEL_STYLES` | `ui/src/pages/views/logs/LogLevelBadge.tsx:63-64` | nothing |

- **proof:** `rg -l '<name>' ui/src --glob '!*.test.*'` returns only the defining file for each.
- **remedy:** delete them and their test cases. Note `useVmcpPreview`/`useSetVmcpTools` back live endpoints (`GET /preview-tools`, `PUT /tools`) — either wire them into `VirtualMcpViewDialog` or remove them with the endpoint decision recorded.

### D2 — `FetchError::is_transient` has no caller

**status:** closed — U20, 700cbf4
- **evidence:** `crates/fmcp-mcp/src/connect/runtime/fetch.rs:83-85`. `mod.rs` classifies with an exhaustive `match` at `:1905-1915`.
- **proof:** `rg -n 'FetchError::is_transient|\.is_transient\(\)' crates --type rust` → only `InstallError::is_transient` (`mod.rs:388`, a real caller at `:2303`) and an unrelated test name.
- **remedy:** delete it; keep `InstallError::is_transient`.

### D3 — `RuntimeService::resolve_command_scoped` has zero callers

**status:** closed — U20, 700cbf4
- **evidence:** `crates/fmcp-mcp/src/connect/runtime/mod.rs:2168-2176`.
- **proof:** `rg -n 'resolve_command_scoped\b' crates --type rust` → definition and a doc link only. Production uses `resolve_command_scoped_ct`.
- **remedy:** delete.

### D4 — `RelayHandle`'s inbound-peer half is unreachable

**status:** closed — U21, b499571
- **evidence:** `crates/fmcp-mcp/src/connect.rs:700-743` (`set_inbound_peer`, `inbound()`, `create_message`, `create_elicitation`, `list_roots`) and the `inbound: Arc<Mutex<Option<Peer>>>` field.
- **mechanism:** `set_inbound_peer` has **zero** callers workspace-wide, so `inbound` is always `None`; the four methods can only return `internal_error("client does not support sampling")`. The only exercise is `tests/connect.rs:297-336` asserting exactly that error. Sampling/elicitation/roots actually travel `inbound/handler.rs:593`.
- **proof:** `rg -n 'set_inbound_peer' crates --type rust` → definition only.
- **remedy:** delete the five methods and the field; keep `notify_progress`/`notify_cancelled`/`cancel`, which are live (`handler.rs:967`).

### D5 — `InboundDeps.grants`/`.vmcp_rules`/`.slug` are never read; cloned per session

**status:** closed — U22, 43dba60
- **evidence:** `crates/fmcp-mcp/src/inbound/mod.rs:104-131`; `visible_for` reads only `self.deps.scope` (`handler.rs:414`).
- **mechanism:** the fields duplicate `scope`'s contents and are re-filled from it (`sse.rs:159-160`), so every `InboundDeps::clone()` deep-copies two vectors nothing consults. `with_noop_sink` (`mod.rs:117`) has zero callers.
- **proof:** `rg -n 'deps\.grants|deps\.vmcp_rules|with_noop_sink' crates --type rust` → definition only.
- **remedy:** delete the three fields, their clones, the `sse.rs` fills, the mount.rs literals, and `with_noop_sink`.

### D6 — `SessionRelayInner.progress_tokens` is write-only

**status:** closed — U14, 1c481a1
- **evidence:** `crates/fmcp-mcp/src/inbound/handler.rs:96,275,282` — inserted at `:884`, removed at `:907`, never read. The real filter is `RelaySink`'s set (`connect.rs:403-434`).
- **proof:** `rg -n 'progress_tokens' crates/fmcp-mcp/src` → those lines only.
- **remedy:** delete the field, both methods, and the two call sites. This also removes the leak path in M3's sibling map.

### D7 — `list_vmcp_rules` is the intended N+1 fix and is itself dead

**status:** closed — U3, a67c631
- **evidence:** `crates/fmcp-store/src/virtual.rs:448-469`.
- **proof:** `rg -n 'list_vmcp_rules' crates/ ui/` → definition and its own test (`virtual.rs:884`).
- **remedy:** wiring it into N1/N2 makes this live. Do that rather than deleting it.

### D8 — `mcp_errormap` is a facade only a test imports

**status:** closed — U23, e665948
- **evidence:** `crates/fmcp-server/src/handlers/mcp_errormap.rs:8`; `handlers.rs:9`. No handler in `src/` calls `client_rpc_error` (real callers are `fmcp-mcp/src/inbound/handler.rs:773,833,930`).
- **proof:** `rg -n 'client_rpc_error' crates/fmcp-server/src` → the facade line only.
- **remedy:** delete the module and point `tests/mcp_error_abstraction.rs:19` at `fmcp_mcp::inbound::errormap::client_rpc_error`. Note the test also scans `fmcp-server/src/**` for direct construction, so the invariant survives the move.

### D9 — `OAuthAttemptThrottle::is_limited` is test-only

**status:** closed — U24, 2df611c
- **evidence:** `crates/fmcp-server/src/handlers/mcp_servers/oauth.rs:122-133`; all 9 uses are at line ≥ 415 inside `#[cfg(test)] mod tests`.
- **proof:** `rg -n 'is_limited' crates --type rust` → definition at 122, uses at 415+.
- **remedy:** move it under `#[cfg(test)]`, or assert via `begin_attempt` returning `false`.

### D10 — `SessionsActive` ships an atomic nothing in production reads

**status:** closed — U24, 2df611c
- **evidence:** `crates/fmcp-server/src/lib.rs:137`; writers `crates/fmcp-mcp/src/inbound/handler.rs:233,247,337`.
- **mechanism:** every inbound session does two `SeqCst` RMWs on a counter whose only readers are `crates/fmcp-mcp/tests/inbound_http.rs:506-670`. It is a test seam compiled into the release binary.
- **remedy:** gate it behind the existing `test-fixtures` feature (the pattern `auth.rs:683,1695` already uses), or expose it on a stats route if it was meant for observability. Do not delete it — the tests depend on it.

### D11 — `AppState.oauth_flow` is both a `pub` field and an accessor

**status:** closed — U25, 23658a2
- **evidence:** `crates/fmcp-server/src/state.rs:28` (field) and `:71-74` (method returning `&Arc<…>`).
- **mechanism:** two public paths to one value in different shapes; 22 references split across both forms.
- **remedy:** pick one — private field plus accessor, or drop the accessor.

### D12 — `app_meta` table and both its accessors have no production reader or writer

**status:** closed — U26, 0a6d099
- **evidence:** `crates/fmcp-store/src/lib.rs:113-132`; table created in `crates/fmcp-store/migrations/0001_init.sql`.
- **mechanism:** `get_meta`/`set_meta` are only called by their own tests (`lib.rs:301-304,364-373`, `virtual.rs:1216`), so the table, the migration, and two public methods exist to exercise themselves.
- **proof:** `rg -n 'app_meta|get_meta|set_meta' --type rust` → definition sites and tests only.
- **remedy:** delete both methods and drop the table in a new migration.

### D13 — A cluster of public store APIs has only test callers

**status:** closed — U27, 456816c
- **evidence:** `crates/fmcp-store/src/reset_tokens.rs:88-102`, `:219-233`; `lib.rs:186-194`; `mcp_servers.rs:507-509`; `virtual_keys.rs:453-461`; `virtual.rs:399-412`
```
insert_reset_token(...)        // reset_tokens.rs:261,270,398,412 - all inside mod tests
Store::reset_token_expiry      // reset_tokens.rs:436 (test)
Store::resend_cooldown_until   // reset_tokens.rs:440 (test)
Store::now_rfc3339             // zero callers anywhere
list_admins(...)               // lib.rs:313 (test)
redacted_all(...)              // zero callers anywhere
delete_key(...)                // virtual.rs:1087 (test)
set_vmcp_enabled(...)          // tests only
```
- **mechanism:** eight exported items carry doc comments implying a service caller that does not exist. `create_key` (`virtual_keys.rs:166`) says so in its own doc ("Kept for test fixtures").
- **proof:** `rg -n 'redacted_all' --type rust` → 1 hit (the definition); `rg -n 'Store::now_rfc3339' --type rust` → 0.
- **remedy:** move test-only ones under `#[cfg(test)]` (or the existing `test-support` feature); delete `redacted_all` and `Store::now_rfc3339` outright.

### D14 — `AuthSummary.auth_mode` is written, serialized, and never read

**status:** closed — U28, 5423123
- **evidence:** `crates/fmcp-store/src/mcp_servers.rs:486-488`; field declared at `:45-46`.
- **mechanism:** the same value is emitted twice in one JSON object (`auth_mode` and `auth.auth_mode`); `auth.auth_mode` has zero Rust reads and zero UI reads (`ui/src/api/servers.ts:38` declares the type but no component reads it), while `Server.auth_mode` is the field the UI actually uses.
- **proof:** `rg -n 'auth\.auth_mode' --type rust ui/src` → 0 hits.
- **remedy:** drop `AuthSummary.auth_mode` (field, initializer, UI type).

### D15 — `enabled()` decrypts every row and discards the disabled ones in Rust

**status:** closed — U28, 5423123
- **evidence:** `crates/fmcp-store/src/mcp_servers.rs:675-681` and `:457-463`; boot caller `crates/fmcp-mcp/src/manager.rs:377`
```rust
async fn enabled(&self) -> Result<Vec<McpServerRecord>, FmcpError> {
    Ok(McpServersRepo::list(self).await?      // SELECT ... (no WHERE enabled)
        .into_iter().filter(|r| r.enabled).collect())
}
```
- **mechanism:** `row_to_record` runs two AES-GCM decrypts and two JSON parses per row, so with D disabled servers the boot path pays 2D decrypts that are thrown away; the `WHERE enabled = 1` that would avoid them is absent.
- **proof:** `rg -n 'async fn enabled|repo.enabled\(\)' crates/fmcp-store/src/mcp_servers.rs crates/fmcp-mcp/src/manager.rs`.
- **remedy:** `fn list_where(&self, enabled_only: bool)` with `... WHERE enabled = 1`.

---

## Low — duplication

### DR1 — `map_db_error` is byte-identical three times in one crate

**status:** closed — U29, a0a40ed
- **evidence:** `crates/fmcp-store/src/lib.rs:68-75`, `mcp_servers.rs:142-149`, `virtual.rs:289-296` — the same 8-line body.
- **mechanism:** `lib.rs` already exports a `pub(crate)` version; the other two shadow it, so a change to unique-violation mapping has to land in three places.
- **proof:** `rg -c 'map_db_error' crates/fmcp-store/src/*.rs` → call sites in `lib.rs`, `mcp_servers.rs`, `virtual.rs`, `reset_tokens.rs`, `virtual_keys.rs`.
- **remedy:** delete the two local copies; use `crate::map_db_error`.

### DR2 — `now_rfc3339` is wrapped four times, and one of the four has no caller

**status:** closed — U27, 456816c
- **evidence:** `crates/fmcp-core/src/datetime.rs:9` (the real one), `crates/fmcp-store/src/lib.rs:77-85` (fallible wrapper), `virtual.rs:298-300` (delegates to the `lib.rs` wrapper), `crates/fmcp-server/src/handlers/mcp_servers.rs:38-40` (`Ok(fmcp_core::datetime::now_rfc3339())`), `crates/fmcp-mcp/src/manager.rs:175-177` (infallible).
- **mechanism:** three pass-through wrappers around one function, and a fourth in `impl Store` (`reset_tokens.rs:231-233`) with zero callers anywhere. `virtual.rs:298`'s body is a single delegation, and the `lib.rs` comment admits the wrapper exists only to avoid touching call sites.
- **proof:** `rg -n 'Store::now_rfc3339' --type rust` → 0 hits.
- **remedy:** call `fmcp_core::datetime::now_rfc3339` directly at those sites; keep at most one fallible wrapper and delete the dead `impl Store` one.

### DR3 — `validation`/`not_found`/`forbidden`/`repo` redefined per handler module

**status:** closed — U30, 4851b58
- **evidence:** `validation` at `handlers/mcp_servers.rs:242`, `handlers/mcp_servers/oauth.rs:143`, `handlers/password_reset.rs:134`, `handlers/virtual_keys.rs:32`, `handlers/virtual_mcp.rs:31`; `not_found` at `virtual_keys.rs:40` and `virtual_mcp.rs:39`; `forbidden` at `oauth.rs:151` and `mount.rs:105`; `repo`/`vrepo` at `virtual_keys.rs:28`, `virtual_mcp.rs:27`, `mount.rs:41`.
- **mechanism:** five modules must change together to alter the `validation_error` wire message.
- **proof:** `rg -n 'fn validation\(' crates/fmcp-server/src` → 5.
- **remedy:** one `pub(crate) fn validation` and `forbidden` in `api_error.rs`, one `not_found` in a handler util, and `AppState::virtual_repo()` beside the existing `mcp_servers_repo()`.

### DR4 — The status→label map exists twice with different formats

**status:** closed — U17, 966abe4
- **evidence:** `ui/src/api/servers.ts:242-273` (`badgeVariant`, `statusLabel`) vs `ui/src/pages/views/servers/display.ts:35-66` (`statusText`, `statusTone`).
```ts
// servers.ts:258
case "connected": return `Connected (${status.tools} tools)`;
case "failed":    return `Failed: ${status.last_error}`;
// display.ts:37
case "connected": return `Connected · ${status.tools} tools`;
case "failed":    return "Failed";
```
- **mechanism:** two exhaustive switches over the same 6-variant type. They agree on colour but disagree on separator and on whether `last_error` is shown. `statusLabel`/`badgeVariant` feed only `ServerStatusBadge.tsx`, which is dead (D1).
- **remedy:** keep `display.ts` (the spec wording), delete `badgeVariant`/`statusLabel` and `ServerStatusBadge.tsx`.

### DR5 — Inbound middleware auth + owner-binding tail is hand-written twice

**status:** closed — U31, 5e6b399
- **evidence:** `crates/fmcp-server/src/handlers/mount.rs:177-203` (`union_middleware`) vs `:371-393` (`slug_middleware`).
- **mechanism:** ~15 identical lines: three extension inserts, `next.run`, and the `mcp-session-id` → `owners.bind` tail (`:195-202` == `:385-392`). The session-owner contract is enforced in two places that can drift.
- **remedy:** one `fn finish_inbound(req, authenticated, scope, ctx, next, &owners)` that both call after their own grant/slug checks.

### DR6 — `validation` slug rule and message duplicated, with a behavioural gap

**status:** closed — U32, 822a8c7
- **evidence:** `handlers/mcp_servers.rs:470-474` and `:564-568` inline the rule; `handlers/virtual_mcp.rs:154-163` has `validate_slug` which additionally rejects reserved slugs.
- **mechanism:** the mcp-servers copies omit `is_reserved_slug`, so two different "valid slug" predicates exist in one crate.
- **proof:** `rg -n 'must be \[a-z0-9-\]\{1,40\}, no double hyphen' crates/fmcp-server/src` → 3.
- **remedy:** move `validate_slug` (with the reserved check) somewhere shared and call it from all three sites.

### DR7 — The enabled→Connecting/Disabled status fallback appears 6 times

**status:** closed — U33, 577b6c0
- **evidence:** `handlers/mcp_servers.rs:425,447,650,785,833` and `handlers/dashboard.rs:73-78`.
- **mechanism:** a change to the fallback must be applied in six places; `dashboard.rs`'s own comment ("same rows and status fallback as GET /api/mcp-servers") makes the coupling explicit.
- **proof:** `rg -n 'ServerStatus::Connecting' crates/fmcp-server/src/handlers` → 7 (6 fallbacks plus `test_connection`'s own).
- **remedy:** `fn effective_status(state, rec) -> ServerStatus` used by all six.

### DR8 — `serve` inlines what `open_state` already does

**status:** closed — U34, 5322866
- **evidence:** `crates/fmcp/src/main.rs:81-92` vs `:161-170`.
- **mechanism:** the same `Crypto::resolve` → `create_dir_all` → `Store::open` → `AppStateBuilder` chain, so `serve` can silently diverge from `fmcp admin create`.
- **remedy:** `serve` calls `open_state(&cfg)`.

### DR9 — `finish_install` embeds `#[cfg(test)]` fault injection in production flow

**status:** closed — U41, 3bc9ee8
- **evidence:** `crates/fmcp-mcp/src/connect/runtime/mod.rs:862-1057` (196 lines, nine phases, two test plants).
- **mechanism:** the rollback contract at `:1020-1056` cannot be read or tested apart from the happy path, and the test hooks sit in the middle of it.
- **remedy:** extract `publish_swap` (rename-aside + swap-in + `sync_dir`) and `restrict_installed_tree` (the `:987-1017` closure), leaving ~90 lines; move both plants behind one `#[cfg(test)] fn inject_test_link(&pending, phase)`.

### DR10 — `ensure_runtime_inner` is 337 lines with the cancel→cleanup→Transient stanza three times

**status:** closed — U41, 3bc9ee8
- **evidence:** `crates/fmcp-mcp/src/connect/runtime/mod.rs:1655-1991`; two near-identical `match &ct` arms at `:1846` and `:1875`.
- **mechanism:** any new cancel point must be added in two arms or the `Some(ct)` path silently loses cancellation.
- **proof:** `sed -n '1655,1991p' …/mod.rs | rg -c 'runtime install cancelled'` → 3; `rg -n 'match &ct' …/mod.rs` → 1846, 1875.
- **remedy:** `async fn cancel_or<F: Future>(ct, f)` plus `with_staging_cleanup(staging, r)`; each block collapses to one line.

### DR11 — The cache-hit trust gate is duplicated between `check_command_in` and `resolve_command_scoped_in`

**status:** closed — U42, bf85752
- **evidence:** `crates/fmcp-mcp/src/connect/runtime/mod.rs:2068-2071` vs `:2249-2251`, with the healable-link branch at `:2074-2094` vs `:2253-2266`.
- **mechanism:** the predicate `is_installed_for(..) && (rt.id != "uv" || python_shims_current(..))` and the healable-link test are each written twice, with a double `install_dir` syscall each.
- **remedy:** one `enum CacheVerdict { Hit, Healable, Refused(String) }` from `fn cached_launcher_verdict(&self, rt, command)`.

### DR12 — `save_oauth2` and `replace_oauth2` are the same 5-attempt CAS loop

**status:** closed — U35, 43adb11
- **evidence:** `crates/fmcp-store/src/mcp_servers.rs:560-606` vs `:619-666`; 116 lines, of which ~50 are identical
```rust
for _ in 0..SAVE_OAUTH2_MAX_ATTEMPTS {
    let row: Option<Row> = sqlx::query_as(&format!("SELECT {COLUMNS} FROM mcp_servers WHERE id = ?"))...
    let previous_ciphertext = row.auth_config_enc.clone();
    let mut rec = self.row_to_record(&row).map_err(|_| client_config_unavailable())?;
    // ... only the merge of `oauth` differs ...
    let result = sqlx::query("UPDATE mcp_servers SET auth_config_enc = ? WHERE id = ? AND auth_config_enc = ?")...
    if result.rows_affected() == 1 { return Ok(merged); }
}
```
- **mechanism:** SELECT, ciphertext capture, `row_to_record`, seal, CAS `UPDATE`, and retry are copy-pasted; the copies have already drifted on the error constructor (`client_config_unavailable` vs `client_config_conflict`).
- **proof:** `rg -n 'for _ in 0..SAVE_OAUTH2_MAX_ATTEMPTS' crates/fmcp-store/src/mcp_servers.rs` → 560, 619.
- **remedy:** extract `cas_oauth2(server_id, oauth, merge: impl Fn(&mut OAuth2Auth, Option<&OAuth2Auth>) -> Result<(), UpstreamError>)`; both entry points become the closure.
- **user impact:** none directly, but the drift shows the duplication is already costly.

### DR13 — The auth+env seal and args serialisation triple is written four times

**status:** closed — U36, 3e3d4f0
- **evidence:** `crates/fmcp-store/src/mcp_servers.rs:279-282`, `:362-365`, `:589-591`, `:650-652`
```rust
let auth_enc = self.seal_json_ctx(&rec.auth_config, &Self::auth_context(&rec.id))?;
let env_enc = self.seal_json_ctx(&rec.env, &Self::env_context(&rec.id))?;
let args_json = serde_json::to_string(&rec.args)
    .map_err(|e| FmcpError::Internal(format!("args serialization failed: {e}")))?;
```
- **mechanism:** insert, update, and both OAuth CAS paths repeat the same three steps with the same error strings. A change to the AAD context or the error text is a four-site edit.
- **proof:** `rg -n 'args serialization failed' crates/fmcp-store/src/mcp_servers.rs` → 4.
- **remedy:** `fn sealed_row(&self, rec: &McpServerRecord) -> Result<(String, String, String), FmcpError>`.

### DR14 — Four near-identical serde wire converters

**status:** closed — U37, 3caf6e0
- **evidence:** `crates/fmcp-store/src/mcp_servers.rs:106-140`
```rust
fn wire_to_transport(wire: &str) -> Result<Transport, FmcpError> { serde_json::from_value(Value::String(...))... }
fn wire_to_auth_mode(wire: &str) -> Result<AuthMode, FmcpError> { /* same body */ }
fn transport_to_wire(t: Transport) -> Result<String, FmcpError> { /* to_value + unwrap-String */ }
fn auth_mode_to_wire(a: AuthMode) -> Result<String, FmcpError> { /* same body */ }
```
- **mechanism:** 34 lines implementing 4 functions that differ only in the type and the error noun, each allocating a `serde_json::Value` per row field.
- **proof:** `rg -n 'serde_json::from_value|serde_json::to_value' crates/fmcp-store/src/mcp_servers.rs`.
- **remedy:** two generic helpers `fn to_wire<T: Serialize>(v: T, label: &str)` / `fn from_wire<T: DeserializeOwned>(s: &str, label: &str)` with four one-line wrappers.

### DR15 — The reset-token `INSERT` appears twice in one file; the expiry math is a dead copy of `fmcp-auth`'s

**status:** closed — U38, 8752bf0
- **evidence:** `crates/fmcp-store/src/reset_tokens.rs:70-81` vs `:89-100` (identical 5-column INSERT); `:41-51` vs `crates/fmcp-auth/src/reset.rs:87-107`
- **mechanism:** the same `INSERT INTO password_reset_tokens (id, admin_id, token_hash, created_at, expires_at) VALUES (?,?,?,?,?)` is written twice, and `add_duration_rfc3339` + `Store::reset_token_expiry` + `Store::resend_cooldown_until` re-implement the parse→checked_add→format arithmetic `fmcp-auth` already owns. Both `Store` helpers have only test callers (`reset_tokens.rs:436,440`).
- **proof:** `rg -n 'INSERT INTO password_reset_tokens' crates/fmcp-store/src/reset_tokens.rs` → 71, 90.
- **remedy:** one `insert_token(conn, token)` for both paths; delete `add_duration_rfc3339` and the three `impl Store` helpers, and let `fmcp-auth` own the arithmetic.

### DR16 — Four core event enums spell every wire value twice

**status:** closed — U39, 81b977a
- **evidence:** `crates/fmcp-core/src/events.rs:25-43`, `:84-108`, `:120-148`, `:159-184`
```rust
#[serde(rename_all = "lowercase")]
pub enum EventLevel { Debug, Info, Warn, Error }
...
pub fn as_str(&self) -> &'static str {
    match self { EventLevel::Debug => "debug", /* the literal serde already owns */ }
}
```
- **mechanism:** `as_str` and `FromStr` restate the literals the serde attribute owns, 22 literals over four enums. The match stays exhaustive, but the spelling can drift from the attribute silently (serde has no compile-time link to the match).
- **proof:** `rg -n 'rename_all = "lowercase"' crates/fmcp-core/src/events.rs`.
- **remedy:** one generic `wire_str<T: Serialize>` / `parse_wire<T: DeserializeOwned>` pair, or a `wire_enum!` macro emitting both directions from one list.

### DR17 — `url_is_loopback_http` reimplements two helpers in the same crate

**status:** closed — U40, 33d5e2c
- **evidence:** `crates/fmcp-core/src/config.rs:403-421` vs `crates/fmcp-core/src/net.rs:41-63`
- **mechanism:** 19 lines reproducing `net::url_scheme_is_http` and `net::is_loopback_host_of`, both already used by `validate_endpoint_url` in the same crate. A loopback-policy change must be made twice.
- **proof:** `rg -n 'fn url_is_loopback_http|fn is_loopback_host_of|fn url_scheme_is_http' crates/fmcp-core/src`.
- **remedy:** `crate::net::url_scheme_is_http(url) && crate::net::is_loopback_host_of(url)`; delete the local helper.

---

## Low — complexity

### C1 — `connect/runtime/mod.rs` is 6243 lines and mixes eight responsibilities

**status:** closed — U43, 1503d72
- **evidence:** `:21-272` catalog + arch detection; `:312-390` types; `:531-771` trust gate; `:835-1057` install engine; `:1137-2370` install service; `:2486-2721` launcher layout; `:2722-6243` tests.
- **mechanism:** the trust↔layout seam is crossed in both directions (`finish_install` → `normalize_layout`/`write_python_shims`; `cache_hit` → `backfill_cache` → `materialize_in_tree_symlink`), so no file boundary exists for tests to target short of the whole module. `runtime/fetch.rs` already demonstrates the intended submodule shape.
- **remedy:** `catalog.rs`, `trust.rs`, `install.rs`, `service.rs`, with `mod.rs` as re-exports and tests beside their owners. Target: no production file over 1200 lines.

### C2 — `handlers::router` is one 120-line function with load-bearing layer order

**status:** closed — U44, 7137e32
- **evidence:** `crates/fmcp-server/src/lib.rs:17-137` — 28 `.route`/`.nest_service` calls, plus the `:139-142` comment recording that a route added after a layer silently bypasses the guard (from `/ship B2`).
- **remedy:** per-domain `fn *_routes() -> Router` merged in `router()`, layers staying where the ordering comment lives.

### C3 — `update` round-trips resolved fields through a synthetic `ServerInput`

**status:** closed — U45, 79cdb41
- **evidence:** `crates/fmcp-server/src/handlers/mcp_servers.rs:600-625` — 15 lines and 8 `.clone()`s that exist only so `validate_wiring` can unwrap the DTO again.
- **remedy:** `validate_record(&McpServerRecord)` (or field-taking `validate_wiring_fields`) called from both `create` and `update`; delete `wiring_input`.

### C4 — `StatCards`-style page header, search field, and empty state are hand-rolled per page

**status:** closed — U19, 0bff1da (visual evidence: `.verify/evidence/audit-u19/diff.txt`, helpers committed in 0a1a4cf)
- **evidence:** the identical `size-16 … rounded-2xl border border-line bg-glass` tile at `ServerList.tsx:341`, `VirtualMcpList.tsx:320`, `VirtualKeysList.tsx:497`, `LogsList.tsx:433,452`; the search input literal in Dashboard, `LogsList.tsx:354`, `VirtualKeysList.tsx:612`.
- **remedy:** extend the (currently dead, D1) `EmptyState` with an icon slot and a 390px variant, and add one `PageHeader`/`SearchField`; pass the pages through them. This is the one change in this report that could move pixels, so it needs a visual diff, not a unit test.
- **note:** normalizing spacing (`h-5` spacer divs in `VirtualKeysEmpty` vs `mt-5` elsewhere) changes layout. Treat as a separate, design-reviewed change.

### C5 — One deferred `BEGIN` breaks the crate's own write-then-read rule, in the reset path

**status:** closed — U1, 61dc280
- **axis:** correctness (not just complexity)
- **evidence:** `crates/fmcp-store/src/reset_tokens.rs:146-172`; the documented rule it violates is at `crates/fmcp-store/src/virtual_keys.rs:423-427` ("a deferred `BEGIN` read then upgraded deadlocks under `SQLITE_BUSY_SNAPSHOT`, which `busy_timeout` does not retry")
```rust
let mut tx = self.pool().begin().await?;                  // sqlx BEGIN = DEFERRED
let row = sqlx::query_as("SELECT admin_id, expires_at, used_at FROM password_reset_tokens \
                          WHERE token_hash = ?")...fetch_optional(&mut *tx).await?;
...
let consumed = sqlx::query("UPDATE password_reset_tokens SET used_at = ? ...")   // read -> write upgrade
```
- **mechanism:** the transaction reads first and writes second, which is the exact snapshot-upgrade hazard the crate documents and avoids at its 11 `begin_with("BEGIN IMMEDIATE")` sites. A concurrent writer between the `SELECT` and the `UPDATE` makes the upgrade fail with `SQLITE_BUSY_SNAPSHOT`, and `busy_timeout` does not retry that error (`lib.rs:101`). The user sees a password reset fail.
- **measured:** `rg -n '\.begin\(\)' crates/fmcp-store/src` → 4 sites (`events.rs:332,371`, `reset_tokens.rs:64,146`); the other 11 production sites use `begin_with("BEGIN IMMEDIATE")`.
- **remedy:** open `consume_reset_token` with `BEGIN IMMEDIATE`, or make it write-first (`UPDATE ... WHERE token_hash = ? AND used_at IS NULL AND expires_at > ?` and check `rows_affected`) so no read precedes the write. The `events.rs` deferred sites only append, so they are safe as-is.
- **user impact:** an intermittent "reset failed" under concurrent traffic. This is the one finding in the report that can be a user-visible bug rather than a slowdown.
- **why the tests miss it:** all six `consume_reset_token` tests (`reset_tokens.rs:331,347,367,382,388`) are single-caller and sequential. `rg -n 'concurrent' crates/fmcp-store/src/reset_tokens.rs` → 0. The sibling tests `concurrent_writers_do_not_hit_database_locked` and `set_grants_survives_concurrent_writer_commits` exist for the `BEGIN IMMEDIATE` paths and pass on the audited commit, which is why the suite is green while this site is wrong.

### C6 — 15 hand-rolled transaction blocks repeat the same six lines

**status:** closed — U1, 61dc280
- **evidence:** `crates/fmcp-store/src/{mcp_servers,virtual,virtual_keys,reset_tokens,events}.rs` — 11 `begin_with("BEGIN IMMEDIATE")` + 4 `.begin()`.
- **mechanism:** each site repeats begin, `map_err(FmcpError::Database)`, the body, `commit`, and the error mapping. That is why C5's one inconsistent site is easy to miss: there is no single place that states which mode a transaction opens in.
- **proof:** `rg -n 'begin_with\(|\.begin\(\)' crates/fmcp-store/src` → 15 production hits.
- **remedy:** one `async fn immediate_tx<T>(pool, f: impl AsyncFnOnce(&mut Transaction) -> Result<T, FmcpError>) -> Result<T, FmcpError>`, used everywhere; the write-first rule then has one home.

### C7 — `visible_tools` allocates a `String` per grant per target and deep-clones every duplicate tool

**status:** closed — U46, 02b5488
- **axis:** performance
- **evidence:** `crates/fmcp-core/src/grants.rs:296-301`, `:324-332`, `:339-344`
```rust
.filter(|(g, _)| g.target == GrantTarget::Vmcp(vmcp_id.to_owned()))   // String alloc per grant per vmcp
...
by_name.entry(exposed_name.clone()).or_insert(ExposedTool {           // eager: builds even if the key exists
    exposed_name,
    tool_def: tool.clone(),                                           // deep-clones input_schema JSON
});
```
- **mechanism:** the filters allocate `V·G + U·G` `String`s per call, and `or_insert` (rather than `or_insert_with`) builds and clones a full `ExposedTool` including the tool's `input_schema` JSON before discovering the name is already taken. Duplicate names are the normal case for a VMCP that views two servers exposing the same tool.
- **proof:** `cargo bench -p fmcp-core --bench visible_tools`; shapes in `crates/fmcp-core/benches/visible_tools.rs:177-249` (the `large` shape is V=3, G=16, U=12).
- **remedy:** group grants once into `HashMap<&GrantTarget, Vec<…>>` (no per-check alloc), compare borrowed targets, and use `Entry::Vacant` so the clone happens only on insert.

---

## Low — other

### O1 — `EmptyState` exists but three pages hand-roll it

**status:** closed — U19, 0bff1da
Covered in D1/C4. Listing it separately because the fix is "make the dead primitive live", not "delete it".

### O2 — Trusted-host allowlist is rebuilt on every request

**status:** closed — U47, 0be53af (build-count assertion: 7a22b12)
- **evidence:** `crates/fmcp-server/src/middleware.rs:162` and `crates/fmcp-server/src/handlers/mount.rs:152`; `crates/fmcp-core/src/config.rs:301-312` clones the `Vec` and re-parses `host_of_url`.
- **mechanism:** an immutable per-process list is cloned and re-parsed on every `/api/*` and every `/mcp` request.
- **remedy:** compute once on `AppState` (or `OnceLock` on `Config`), pass `&[String]`.

### O3 — `ensure_runtime`/`resolve_command_scoped` shortcuts kept only for tests

**status:** closed — U20, bcb7021
Covered in D3; `ensure_runtime` has 30+ test call sites and 0 production ones.

### O4 — A dead upstream intermittently surfaces as `AuthRequired`, failing three tests under load

**status:** closed — U0, a747692 (deterministic fixtures: 02d7529)
- **axis:** test reliability, with a user-facing symptom
- **evidence:** three tests that all stop an upstream and then assert on the resulting error class:
  - `crates/fmcp-mcp/tests/manager.rs:413` (`status_transitions_connect_and_reconnect`) expects `Reconnecting`, observed `NeedsReauth`.
  - `crates/fmcp-mcp/tests/manager.rs:495` (`tools_served_from_cache_while_down`) waits 25 s for `Reconnecting`, times out.
  - `crates/fmcp-server/tests/events_routes.rs:1032` (`telemetry_upstream_failure_is_error_with_stable_category_only`) expects `tools/call failed: upstream unavailable`, observed `tools/call failed: upstream authorization required`.
- **measured on `c1ae98a`, unchanged tree:** baseline `cargo test --workspace` passed. `scripts/verify.sh` then failed in its `test` stage on the two `manager.rs` tests. Isolated `cargo test -p fmcp-mcp --test manager` passed **3/3**; crate-wide `cargo test -p fmcp-mcp` passed 2/3. Then six consecutive `cargo test --workspace` runs: **5 passed, 1 failed** (17%), failing on the `events_routes.rs` test. So it needs parallel load, and it hits whichever of the three tests loses the race.
- **mechanism:** `[INFERENCE]` — a 401/403 from a stopped upstream maps to `UpstreamError::AuthRequired` (`crates/fmcp-mcp/src/connect.rs:290-291`, `:304-306`), which `error_category` renders as `upstream authorization required` (`inbound/errormap.rs:21`) and the supervisor parks as the terminal `NeedsReauth` (`manager.rs:1119-1123`). Both are what a *refused connection racing an in-flight request* can produce; the tests assume a clean `Unavailable`. None of the three fixtures uses OAuth (`tests/manager.rs:153` is `AuthMode::None`), so a 401 should be impossible for them — which is why this is worth a look rather than a test-only patch.
- **why it matters:** `verify.sh` runs `cargo test --workspace` with the crates' binaries in parallel. A gate that fails ~1 run in 6 on an unchanged tree is one people learn to rerun, which is how real regressions pass. And if the `AuthRequired` classification is reachable in production, a client sees "authorization required" for an upstream that is merely dead, and the UI offers a re-auth that cannot help.
- **remedy:** first decide the intended classification (is a dead transport `Unavailable` always?) and make `connect.rs`'s status/error mapping deterministic. Then make the fixtures deterministic: cancel-and-immediately-assert is a race, so have the fixture listener accept-then-close rather than be cancelled mid-flight. Do not just widen the assertions until they pass; that would pin the wrong behaviour.
- **proof for a fix:** `for i in $(seq 10); do cargo test --workspace || exit 1; done` exits zero, and the three tests still fail when the classification is deliberately broken.

### O5 — The `[INFERENCE]`-tagged items this audit could not run

**status:** closed — U48, 0be53af

Two claims were reasoned from code and not executed by this audit. Both are now measured by integration tests added with the fixes:

- **H1's growth rate — measured.** `cargo test -p fmcp-mcp --test manager session_table_growth -- --nocapture` prints `4` layer-2 sessions for 4 inbound sessions × 1 server, and `0` once each inbound is deregistered. The per-(session, server) rate is exactly the arithmetic from `manager.rs:730`; the pre-fix leak was that nothing called the deregister funnel on the streamable close path, which `inbound_http::streamable_session_close_deregisters_its_layer2_sessions` now proves end to end (DELETE → 0).
- **N1/N2's query count — measured.** `cargo test -p fmcp-server --test dashboard_routes dashboard_query_count_is_constant -- --nocapture` prints `7` statements for `GET /api/dashboard/summary` on the audit's 20 VMCPs × 5 members shape. The pre-fix shape was `4 + 2E + ΣS` = 144 statements on the same fixture, so the fixed path is constant in VMCP count rather than linear.

---

## What this audit did not find

Recorded so the next audit does not re-derive it:

- **`fmcp-auth`** — `PendingAuthRegistry` prunes expired entries on every read path (`auth.rs:424-488`); `dcr_locks`/`credential_fences` are `Weak`-keyed with `retain` on acquire (`:692,838`).
- **`ui/src` timers and listeners** — every `setTimeout` has an unmount clear (`ConfigBlock.tsx:20`, `CopyEndpointButton.tsx:27`, `ResetPassword.tsx:131`, `KeyCreatedDialog.tsx:65`, `ServerForm.tsx:355`), and the 300 ms probe debounce carries a `cancelled` guard (`ServerForm.tsx:383-404`). No `EventSource`/`WebSocket` exists; polling is react-query's.
- **`fmcp-store` event append** — one transaction per batch, age-based retention pruned every 1000 appends (`events.rs:32,354`). The write path itself is sound; its cost is N11's single-row loop, and the *read* paths over the same table are H3 and M6.
- **`RelaySink::spawn_bounded`** (`connect.rs:450-465`) — bounded by a 64-permit semaphore, permit moved into the task.
- **`ensure_runtime_inner` permit ownership** (`mod.rs:1953-1960`) — `_permit`/`_guard` move into `spawn_blocking`, so caller-drop cannot release the semaphore early.
- **`install_locks`** (`mod.rs:403`) — bounded at 3 runtimes × 2 arch × 2 libc = 12 entries.
- **Supervisor lifecycle *logic*** — the state machine itself is sound: `start_all` dedupes, `quiesce_bounded` bounds the wait, and the status stamps are exhaustive. What is not sound is H2's detach path and the two tests that assert on that state machine under load (O5).

---

## Suggested order

Superseded: the fixes were planned and executed as 50 ordered units, recorded in `tasks/plan.md` (the ordering rationale) and `tasks/todo.md` (each unit's criteria, proof and result). Every finding above carries a `**status:**` line naming the unit and commit that closed it, and `decisions.tsv` holds the trail row for each unit.

The two user-visible defects this section originally put first — C5 (the password-reset snapshot upgrade) and O4 (the dead-upstream classification) — were fixed first, as U0 and U1.
