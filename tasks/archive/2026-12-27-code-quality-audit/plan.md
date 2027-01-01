# Plan: Close every finding of the 2026-12-27 code-quality audit

Source of truth for the work: `docs/audits/2026-12-27-code-quality-audit.md` (69 findings at `c1ae98a`).
Tasks: `tasks/todo.md` (one item per unit, criteria and proof in the item body).
Previous pass (Dashboard/Logs, all 9 units checked) saved at `tasks/archive/2026-12-25-logs-dashboard-page/dashboard-logs-plan.md` and `dashboard-logs-todo.md`; that directory's `plan.md`/`todo.md` hold the earlier Virtual Keys pass and were left untouched.
Trail: `decisions.tsv` rows are committed with the units they describe.

## Goal

All 69 findings closed: fixed, wired, or — where the audit itself proved the item non-dead (SessionsActive, list_vmcp_rules, EmptyState) — made live or feature-gated, never deleted against the audit's remedy. The audit document is updated in place so every row carries the unit, commit and command that closed it. Exit condition: every audit item is `closed` in its own `status` block, and the closure table's counts match the audit header.

## Coverage map (69 = 69)

| Axis | Items | Units |
|---|---|---|
| High (3) | H1, H2, H3 | U11, U13, U2 |
| Leaks (6) | M1, M2, M3, M4, M5, M6 | U12, U12, U14, U15, U10, U2 |
| N+1 (16) | N1–N3, N16 | U3 |
| | N4, N15 | U4 |
| | N5 | U5 |
| | N6, N7 | U6 |
| | N12 | U7 |
| | N13 | U8 |
| | N14 | U9 |
| | N11 | U10 |
| | N10 | U18 |
| | N8, N9 | U16 |
| Dead code (15) | D1, DR4-pair | U17 |
| | D2, D3, O3 | U20 |
| | D4 | U21 |
| | D5 | U22 |
| | D6, M3 | U14 |
| | D7, N1/N2/N16 | U3 |
| | D8 | U23 |
| | D9, D10 | U24 |
| | D11 | U25 |
| | D12 | U26 |
| | D13, DR2 | U27 |
| | D14, D15 | U28 |
| Duplication (17) | DR1 | U29 |
| | DR2 | U27 |
| | DR3 | U30 |
| | DR4 | U17 |
| | DR5 | U31 |
| | DR6 | U32 |
| | DR7 | U33 |
| | DR8 | U34 |
| | DR9, DR10 | U41 |
| | DR11 | U42 |
| | DR12 | U35 |
| | DR13 | U36 |
| | DR14 | U37 |
| | DR15 | U38 |
| | DR16 | U39 |
| | DR17 | U40 |
| Complexity (7) | C1 | U43 |
| | C2 | U44 |
| | C3 | U45 |
| | C4, O1 | U19 |
| | C5, C6 | U1 |
| | C7 | U46 |
| Other (3) | O2 | U47 |
| | O4 | U0 |
| | O5 | U48 (proofs are unit-row evidence) |

## Approach

The audit's own order is the spine: the two user-visible defects first (O4, C5), then the unbounded reads, then the dead helper that the N+1 fix revives, then lifecycle correctness, then the mechanical sweep, then the two large restructures last. Two additions:

1. **A proof seam before the leak fixes.** H1, M1 and M4 have no observable condition inside a test binary today (`UpstreamManager::sessions` and `clients` have no reader; the session table is private). Each leak unit therefore starts by adding the reader its proof needs, behind a feature the default build does not enable — the same shape as `scripts/check-arch.sh` / `.verify` for the architecture rule. Without it the units would be unplannable under this skill's "proof is a command" rule.
2. **Every unit ends in a state the repository can ship.** A unit that removes a UI primitive first converts its callers (U19), a unit that deletes a store API first moves its test callers under `#[cfg(test)]` (U26–U28), and a unit that splits a file first adds the module skeleton so each later move is mechanical.

```
U0  O4 classification + deterministic fixtures          (gate credibility first)
└─ U1  C5 write-first reset + C6 immediate_tx helper
   ├─ U2  H3 + M6 bounded event reads
   │  └─ U3  N1/N2/N16 + D7 one batched VMCP list path
   │     ├─ U4  N4/N15 catalog slug set
   │     ├─ U5  N5 key-view target maps
   │     └─ U7  N12 virtual store split ─ U8 N13 batch writes ─ U9 N14 single reseal tx
   ├─ U6  N6 get_many + N7 spawn_supervisor_with
   ├─ U10 N11 multi-row insert + M5 rate-limited warn
   ├─ U11 H1 ─ U12 M1/M2 ─ U13 H2 ─ U14 M3/D6 ─ U15 M4   (lifecycle chain, sequential)
   ├─ U16 N8/N9 archive extraction (fmcp-mcp, separate from runtime/mod.rs)
   ├─ U17 D1/DR4 dead UI surface ─ U18 N10 tools-once ─ U19 C4/O1 primitives live ─ U20 D2/D3/O3
   ├─ U21 D4 ─ U22 D5 ─ U23 D8 ─ U24 D9/D10 ─ U25 D11 ─ U26 D12 ─ U27 D13/DR2 ─ U28 D14/D15
   ├─ U29–U40 store/core/server/UI duplication (DR1,3,5,6,7,8,12,13,14,15,16,17)
   ├─ U41 DR9/DR10 ─ U42 DR11 ─ U43 C1 ─ U44 C2 ─ U45 C3 ─ U46 C7
   ├─ U47 O2
   └─ U48 O5 proofs ─ U49 audit closure
```

Risk-first notes:

- **U0** first because every later unit is judged by `verify.sh`, and that gate fails ~1 run in 6 on an unchanged tree (measured in the audit). A unit cannot "end green" against a flaky instrument.
- **U1** second because it is the only other user-visible defect, it is a few lines, and the C6 helper it introduces is the shape the next six store units reuse.
- **U7** (the 2085-line `virtual.rs` split) is scheduled right after U6 so that U8 (batch writes) and later store edits land in the split files instead of moving twice.
- **U11–U15** are one chain: they all touch `UpstreamManager`'s session/client/home lifecycle and share `close_session`/`teardown`; doing them out of order would make each unit rewrite the previous one.
- **U41–U45** are the largest diffs and touch behaviour-neutral shapes only; they run after every functional unit so a regression is attributable.

## Decisions the sequence depends on

| # | Decision | Rationale |
|---|---|---|
| K1 | **O4 classification:** a transport-level failure with no HTTP response is `Unavailable`; `AuthRequired` requires an observed 401/403 (status downcast, the transport's `AuthRequired` variant, or a 401/403 token in the transport message). | A dead port cannot answer 401. Today `map_init_error` treats any message containing `"401"`/`"Unauthorized"` as auth, which is where the racing failure comes from `[INFERENCE: audit O4 mechanism]`; the unit measures it first (loop over `connect_with_oauth` against a closed port), then fixes. |
| K2 | **Fixtures:** O4's three tests drive a listener that accepts then closes, and re-run 100× in one test binary. | The audit's remedy; cancel-mid-flight is the race. |
| K3 | **Leak proof seam:** `fmcp` binary feature `test-fixtures` (forwarded to `fmcp-server/test-fixtures` → `fmcp-mcp/test-fixtures`) exposes admin-only `GET /api/debug/upstreams` = registered layer-2 sessions per server, `clients` cache size, and whether `<data>/stdio-homes/<id>` exists. | H1/M1/M4 need an observable state; the alternative (heap sampling) is not a command. The route is compiled out of release builds, exactly like `SessionsActive`'s gating in U24. |
| K4 | **D1 endpoint decision:** `GET /api/virtual-mcp/{id}/preview-tools` and `PUT /api/virtual-mcp/{id}/tools` stay (route-tested, API surface), but their unused UI hooks/helpers (`useVmcpPreview`, `useSetVmcpTools`, `rulesToGroups`, `groupsToVmcpInputs`) are removed with that decision recorded in the commit and CHANGELOG. | Wiring a second tools editor into the View dialog is new product scope, not an audit fix. |
| K5 | **C6 helper** takes `&mut Transaction` and returns `Result<T, FmcpError>`; `events.rs` append sites are converted too. | One place states which mode a transaction opens in; the C5 class of bug becomes unrepresentable. |
| K6 | **Leak fixes add no removal to the hot path**: `session()` is untouched; the streamable close path calls `deregister_session` with the id it holds. | The audit's cheapest correct move; a Drop-based purge on `SessionRelayInner` would run per clone and adds a lock to every clone. |
| K7 | **U39 macro** is a declarative `wire_enum!` in `fmcp-core` that emits `as_str`, `FromStr` and the serde renames from one list. | Smaller than generic serde plumbing over `serde_json::Value`; the compile-time link is what DR16 asks for. |
| K8 | **C1 target** "no production file over 1200 lines" applies to `connect/runtime/` only; `inbound/handler.rs` (1860) and `store/events.rs` (1497) are not in C1's evidence and are out of scope. | C1 names the runtime module; widening it is scope creep. |

## Unit index

Each unit: one responsibility, ≤5 files, its own commit, scoped proof green before the next starts. Sizes: XS 1 file, S 1–2, M 3–5. Rows link to the item in `tasks/todo.md`.

| # | Unit | Size | Files | Depends | Audit |
|---|---|---|---|---|---|
| U0 | Dead upstream classifies as `Unavailable`; the three fixtures are deterministic | M | 4 | — | O4 |
| U1 | `consume_reset_token` writes first; one `immediate_tx` helper | M | 4 | U0 | C5, C6 |
| U2 | `today_summary` aggregates; key facet takes the newest row per key | S | 2 | U1 | H3, M6 |
| U3 | One batched VMCP list path for both polled endpoints; `list_vmcp_rules` live | M | 5 | U2 | N1, N2, N3, N16, D7 |
| U4 | Catalog `configured` from one claimed-slug set | S | 2 | U3 | N4, N15 |
| U5 | Key view resolves targets from two maps, index instead of `find` | S | 1 | U4 | N5 |
| U6 | `ServerRepo::get_many`; supervisors spawn from the record the caller holds | M | 4 | U3 | N6, N7 |
| U7 | `virtual/` module split (vmcp, keys, rules) | M | 3 | U6 | N12 |
| U8 | Grants and rules written as one multi-row statement | S | 2 | U7 | N13 |
| U9 | Boot reseal in one `BEGIN IMMEDIATE` transaction | S | 2 | U8 | N14 |
| U10 | Telemetry: one multi-row insert per batch; drops warn once per second | S | 2 | U9 | N11, M5 |
| U11 | Streamable session close deregisters its layer-2 sessions | S | 2 | U10 | H1 |
| U12 | `purge_server` covers `clients`; SSE watcher ends with its session | S | 2 | U11 | M1, M2 |
| U13 | `teardown` goes through `quiesce_bounded` | S | 1 | U12 | H2 |
| U14 | Progress token forgotten through the sink that registered it; dead map deleted | S | 2 | U13 | M3, D6 |
| U15 | `stdio-homes/<id>` removed when a server is removed | S | 2 | U14 | M4 |
| U16 | Archive extraction canonicalizes once and validates zip entries once | S | 1 | U10 | N8, N9 |
| U17 | Dead UI surface deleted with its divergent status map | S | 2 | U10 | D1, DR4 |
| U18 | VMCP form dialog queries tools once per server | S | 2 | U10 | N10 |
| U19 | `EmptyState`/`PageHeader`/`SearchField` live; pages use them | M | 4 | U17 | C4, O1 |
| U20 | `FetchError::is_transient`, `resolve_command_scoped`, `ensure_runtime` gone | S | 2 | U19 | D2, D3, O3 |
| U21 | `RelayHandle` inbound-peer half gone | S | 1 | U20 | D4 |
| U22 | `InboundDeps` dead fields gone | S | 2 | U21 | D5 |
| U23 | `mcp_errormap` facade gone; the test points at the real function | S | 1 | U22 | D8 |
| U24 | `is_limited` test-only; `SessionsActive` behind `test-fixtures` | S | 2 | U23 | D9, D10 |
| U25 | `AppState.oauth_flow` one accessor | S | 1 | U24 | D11 |
| U26 | `app_meta` table and accessors dropped | S | 1 | U25 | D12 |
| U27 | Test-only store APIs gated; `redacted_all`/`Store::now_rfc3339`/wrapper gone | S | 2 | U26 | D13, DR2 |
| U28 | `AuthSummary.auth_mode` gone; `enabled()` filters in SQL | S | 2 | U27 | D14, D15 |
| U29 | One `map_db_error` in `fmcp-store` | S | 1 | U28 | DR1 |
| U30 | Handler error helpers live once | S | 2 | U29 | DR3 |
| U31 | One inbound middleware tail for both mounts | S | 1 | U30 | DR5 |
| U32 | One slug validator with the reserved check | S | 2 | U31 | DR6 |
| U33 | One `effective_status` fallback | S | 1 | U32 | DR7 |
| U34 | `serve` opens state through `open_state` | S | 1 | U33 | DR8 |
| U35 | One CAS loop for both OAuth2 writes | S | 1 | U34 | DR12 |
| U36 | One sealed-row helper | S | 1 | U35 | DR13 |
| U37 | Two generic wire converters | S | 1 | U36 | DR14 |
| U38 | One reset-token insert; expiry math owned by `fmcp-auth` | S | 2 | U37 | DR15 |
| U39 | `wire_enum!` emits both directions from one list | S | 1 | U38 | DR16 |
| U40 | `url_is_loopback_http` delegates to `net::` | S | 1 | U39 | DR17 |
| U41 | `finish_install` split; one cancel→cleanup stanza | S | 1 | U40 | DR9, DR10 |
| U42 | One `cached_launcher_verdict` | S | 1 | U41 | DR11 |
| U43 | `connect/runtime/` split into catalog/trust/install/service | M | 4 | U42 | C1 |
| U44 | `router()` merges per-domain route builders | S | 2 | U43 | C2 |
| U45 | `validate_wiring` takes the record | S | 2 | U44 | C3 |
| U46 | `visible_tools` allocates only on insert | S | 1 | U45 | C7 |
| U47 | Trusted-host allowlist computed once | S | 2 | U46 | O2 |
| U48 | The two `[INFERENCE]` claims become measured facts | S | 2 | U47 | O5 |
| U49 | Audit document closed with unit, commit and proof per item | S | 2 | U48 | closure |

## Sequence rules

- A unit advances only when its scoped proof is green. A red check stops the sequence; it is fixed in the same unit, never noted and skipped.
- Every unit is its own commit on `audit-code-1` (draft via the `commit` namespace; `decisions.tsv` rows for the unit land in that commit).
- Checkpoints every 2–3 units: `bash scripts/verify.sh` plus the full suite. A checkpoint failure stops the next unit; the failing unit is repaired in place.
- Units that touch the same file are sequential by the table; units that do not (e.g. U16 vs U10) may run in parallel only with an integration owner per file.
- A unit that has to be reverted comes out whole.

## Risks

| Risk | Mitigation |
|---|---|
| The gate is flaky until U0 lands, so early "green" is not evidence | U0 runs before any other unit and ends with the 10× workspace gate; every later checkpoint records its run |
| `verify.sh` is minutes long per run (build + UI + browser drives) | scoped proof per unit (seconds), checkpoint every 2–3 units; `SKIP_SEMGREP=1` only for checkpoint reruns on unchanged lint config, recorded in the trail row |
| O4's root cause is not the message-substring heuristic | U0 measures first (100-iteration loop against a closed port); if the failure is elsewhere (transport variant, timeouts), the unit still ends with deterministic fixtures and a recorded classification rule |
| `deregister_session` from the streamable reaper races a re-register | token map keyed by inbound id; a re-register after deregister inserts a fresh token (the old one is cancelled, not reused) — asserted in U11 |
| Removing `ensure_runtime` breaks a hidden caller under a feature | U20 runs `cargo clippy --workspace --all-targets --all-features` before deleting |
| The `virtual.rs` split moves tests and changes module paths | `pub use` re-exports keep `fmcp_store::r#virtual::*` working; the split lands with no logic change and the store suite unchanged |
| UI primitive extraction (C4) moves pixels | U19 drives the three pages at 1440×900 and 390×844 and diffs screenshots before/after; any pixel change is a failure unless the audit calls it a fix |
| Splitting `runtime/mod.rs` breaks the 231 `fmcp-mcp` tests | U43 is a move-only commit: no logic edits, test names unchanged, run scoped first |
| `test-fixtures` on the `fmcp` binary changes the release build | feature is off by default and `verify.sh` builds the drive binary explicitly; `check-release-workflows` (in `check:full`) keeps the release path feature-free |

## Open questions

None blocking. Three the audit leaves open, resolved here so units do not stall:

1. **O4 intended classification** — resolved by K1; the unit records the rule in `docs/architecture/constraints.md` next to the supervisor rules.
2. **D1 endpoint decision** — resolved by K4.
3. **C4 pixel risk** — resolved by the screenshot diff in U19; if the audit's primitive changes spacing, the unit stops and asks, rather than absorbing a design change.

## Closure rules for the audit document

- Each finding gets a `**status:** closed — <unit>, <commit>` line inserted after its `**remedy:**` (low items get the same line after their remedy bullet).
- The header table keeps the original counts; a second row records "closed" counts, which must equal them at U49.
- The "Suggested order" section is replaced by a pointer to this plan (the order it proposed is this plan's spine).
- `docs/audits/2026-12-27-code-quality-audit.md` is the only audit file edited; the closure unit touches nothing else.
