# Plan: Dashboard and Logs pages, gateway telemetry, masked virtual keys and no base URL override

Design: `docs/architecture/` (`contracts.md` §23–26, `data.md` → Events, `domain.md` → Dashboard/Logs pass, `building-blocks.md` → Dashboard/Logs pass, ADR-011 gateway telemetry, ADR-012 public base URL authority, `diagrams/flow-gateway-telemetry.svg`).
Spec: `design-project/docs/design/specs/logs.md`, `specs/dashboard.md`, `specs/mobile.md`, `components.md` → Log Filter Menu / Log Level Badge.
Tasks: `tasks/todo.md`. Previous Virtual Keys pass archived at `tasks/archive/2026-12-25-logs-dashboard-page/`.

## Approach

Risk-first on the event schema and telemetry path, then the two screens that consume it:

```
U1 migration 0016 + core event types + store (columns, facets, summary, 30-day prune)
 └─ U2 handlers §23 envelope + §24 dashboard summary
     ├─ U3 gateway telemetry emission (auth display_id, mount context + 403, queue writer, inbound timing)
     │   └─ [checkpoint: cargo test --workspace + check-arch]
     └─ U4 UI api layer (§23 types/hook, dashboard summary hook, connect.ts origin rule + templates)
         ├─ U5 Logs page rewrite (top bar, panel, 5-column table, 390px rows, empty/no-match, Live)
         ├─ U6 Log Filter Menu component + three inputs with facets, counts and keyboard contract
         ├─ U7 Dashboard page rewrite (top bar, four stat cards, Connect panel + copy buttons, 390px)
         └─ U8 remove override call sites, retire ConnectGuide/old CodeBlock usage and old tests
             └─ [checkpoint: UI tests + typecheck + npm test]
                 └─ U9 browser drives at 1440×900 and 390×844, feature docs, CHANGELOG, full gate
```

Order notes:

- **U1** carries all the risk: migration `0016` rebuilds `events` (CHECK for `debug`, gateway columns, legacy rows copied as `lifecycle`); `fmcp_core::events` gains `EventLevel::Debug` and the constructors; `EventsRepo` returns the envelope data and computes the UTC-day summary and age prune. The rebuilt table must preserve `sqlite_sequence` and stay readable by the old binary (named columns, `kind` default).
- **U2** is additive API: `/api/events` becomes the §23 envelope (breaking for the bundled SPA only), adds `source`/`virtual_key_id`/`day` filters and `debug`; `/api/dashboard/summary` is new. Existing route tests asserting the bare array are updated here.
- **U3** wires the emit path: `AuthenticatedKey.display_id`, `GatewayContext` extension in `mount.rs`, bounded queue + writer task, inbound timing for `initialize`/`list_tools`/`call_tool`, messages/levels per §25. Nothing awaits the queue on the request path.
- **U4** updates the typed client and pure helpers before any screen changes: envelope types, filter path builder, dashboard hook, two-argument `resolveBaseUrl` and the four dashboard templates in `lib/connect.ts`.
- **U5–U7** build the new screens against the Straye numbers. Legacy `ConnectGuide.tsx` and the old `Home` stay until U7/U8 cut over, so each intermediate UI unit compiles.
- **U8** deletes `ConnectGuide.tsx` and the override call-site argument (`Servers.tsx`, `VirtualMcp.tsx`, `ServerForm.tsx`), retires the old three-card `Home`, and updates every affected test/component map.
- **U9** proves both surfaces in bundled Chrome at 1440×900 and 390×844 and runs the full gate.

Transitional window: between U2 and U5/U7 the SPA still expects the old array from `/api/events` and the old `/api/me`-driven Dashboard; browser smoke stays red until U9 while each unit's scoped proof stays green. Accepted because the SPA and API ship in one binary (§26).

## Risks

| Risk | Mitigation |
|---|---|
| Rebuilding `events` loses ids, sequence or legacy rows | `0016` copies every row with explicit ids and `kind = 'lifecycle'`; store test opens a pre-0016 fixture, migrates, asserts row count, ids, `max(id)` and `sqlite_sequence`; down migration tested on a DB copy |
| Old binary cannot read the migrated DB | All new columns default/null; old named-column reads and inserts keep working; test with the old SELECT/INSERT statements against the new schema |
| Gateway emission slows tool calls | `try_send` only, writer task off the request path; test with a full queue and a paused writer asserts the response returns and the event drops with a counter |
| Double or missing telemetry rows | One emit point per authenticated request in the handler, one for post-auth 403 in `mount.rs`; 401 and host rejection emit none; route tests count rows for each case |
| Every request recorded floods the table | 30-day age retention with `PRUNE_EVERY` cadence and boot prune; day+kind index; `p95` bounded to one UTC day; `initialize`/`tools/list` are `debug` and can be filtered out |
| p95/error rate wrong or browser-computed | Nearest-rank helper unit-tested on hand lists; handler test asserts exact DTO against seeded rows; UI renders the fields with no math |
| Facet counts drift from the table or vanish on 0 | Facets computed server-side with cross-filter rules from the day's option set; handler tests assert 0 counts persist and sums equal `filtered_total` without the axis |
| Full key leaks through logs, API or DOM | Only `virtual_key_display_id` is stored/returned; tests scan DB columns and API/DOM for the token and tail; `keyMask` used in the cell |
| `debug` rows break an old CHECK or filter | Migration rebuilds the CHECK; handler validation lists all four; store/handler/UI tests cover `debug` |
| Base URL override lingers in another page | U8 greps `connect-base-input`, `Base URL override`, and the three-argument `resolveBaseUrl`; every call site is two-argument |
| Straye fidelity regressions | Follow `specs/logs.md` and `specs/dashboard.md` numbers (64px bars, 52px panel header, 48px rows, 65px mobile rows, 224px menu, 26px Copy, 14px 2×2 grid); asserted in geometry drives |

## Out of scope

Visual redesign of Login, Servers, Virtual MCP and Virtual Keys; edits to Straye/design-project; implementation code; changing `public_base_url` config or server-side origin resolution; date navigation beyond today; row expanded-message design (spec gap).
