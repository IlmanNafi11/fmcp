# Todo: Dashboard and Logs pages, gateway telemetry, masked virtual keys and no base URL override

Design: `docs/architecture/` (`contracts.md` §23–26, `data.md` → Events, `domain.md` → Dashboard/Logs pass, `building-blocks.md` → Dashboard/Logs pass, ADR-011, ADR-012, `diagrams/flow-gateway-telemetry.svg`).
Plan: `tasks/plan.md`. Previous Virtual Keys pass archived at `tasks/archive/2026-12-25-logs-dashboard-page/`.

## Phase 1: Data and API

- [x] U1: Event schema, core types and store queries

  **Does:** adds `crates/fmcp-store/migrations/0016_event_telemetry.sql` rebuilding `events` with `kind`, `level` CHECK incl. `debug`, `vmcp_id`, `endpoint`, `virtual_key_id`, `virtual_key_display_id`, `duration_ms`, `outcome`, copies legacy rows as `lifecycle`, recreates indexes; updates `crates/fmcp-core/src/events.rs` (`EventLevel::Debug`, `EventKind`, `EndpointKind`, `EventOutcome`, extra optional fields, `NewEvent::lifecycle`/`NewEvent::gateway`, `EventSink` unchanged) and every `NewEvent` literal across crates to the constructors; extends `crates/fmcp-store/src/events.rs` with all-column read/write, `append_gateway_batch`, `list(EventFilter)` → `{ items, total, filtered_total, facets }` (cross-filtered facets, source precedence, UTC day window), `today_summary(day)` (total, errors, nearest-rank p95, error_rate), `prune_older_than(cutoff)`; removes `MAX_EVENTS`/`prune_to_cap`; updates `boot.rs` to prune rows older than 30 days.

  **Done when:** a pre-0016 fixture migrates with every row/id preserved and `sqlite_sequence` at max id; the CHECK accepts `debug` and rejects unknown levels; gateway rows round-trip all fields and lifecycle rows have nulls; `list` returns the envelope with sums matching `filtered_total` and options at `0` when other filters leave none; `today_summary` excludes lifecycle and yesterday rows, matches hand-computed nearest-rank p95/error rate and returns `p95_ms: null` on an empty day; `prune_older_than(now - 30d)` deletes only the 31-day row among 18k same-day rows; old named-column SELECT/INSERT still work on the new schema.

  **Proof:** `cargo test -p fmcp-core -p fmcp-store events && grep -n "MAX_EVENTS" -r crates | wc -l` = 0

  **Touches:** `crates/fmcp-store/migrations/0016_event_telemetry.sql`, `crates/fmcp-store/src/events.rs`, `crates/fmcp-core/src/events.rs`, `crates/fmcp-server/src/boot.rs`, fixtures using `NewEvent`

  **Depends on:** —

- [x] U2: `GET /api/events` envelope §23 and `GET /api/dashboard/summary` §24

  **Does:** rewrites `crates/fmcp-server/src/handlers/events.rs` to the §23 envelope with `limit`, `level` (incl. `debug`), `source`, `virtual_key_id`, optional `day`, legacy `server_id` alias and the §23 `400` codes; adds `crates/fmcp-server/src/handlers/dashboard.rs` (`GET /api/dashboard/summary`) computing servers total/healthy/degraded from live supervisor status, virtual_mcp total/tools/upstreams from enabled VMCPs + cached snapshots + rules, virtual_keys total/expiring-this-week, and `requests_today` from `today_summary`; registers the route in `crates/fmcp-server/src/lib.rs`; mounts `events` and `dashboard` handlers.

  **Done when:** `GET /api/events` with no rows returns the `0` envelope; filters and facets match the contract examples; `level=debug` works; invalid values return the documented codes; `/api/dashboard/summary` totals equal the three list endpoints on one fixture, defaults to all zeros with `p95_ms: null` on an empty install, excludes lifecycle rows, and formats the DTO fields the UI needs; existing event route tests updated to the envelope.

  **Proof:** `cargo test -p fmcp-server --test events_routes --test admin_routes && cargo test -p fmcp-server dashboard`

  **Touches:** `crates/fmcp-server/src/handlers/events.rs`, `crates/fmcp-server/src/handlers/dashboard.rs`, `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/tests/events_routes.rs`, new dashboard route test

  **Depends on:** U1

- [x] U3: Gateway telemetry emission

  **Does:** adds `display_id` to `AuthenticatedKey` (`crates/fmcp-auth/src/virtual_key.rs`); adds a `GatewayContext` (key id, display_id, endpoint kind, server/vmcp target ids, route shape) extension stamped in `crates/fmcp-server/src/handlers/mount.rs` for union and slug middleware; adds `crates/fmcp-server/src/telemetry.rs` (bounded `mpsc` capacity 1024, non-blocking `try_send`, single writer task batching inserts through `EventsRepo::append_gateway_batch`, dropped counter + warn log, shutdown flush) and wires it into `AppState`; passes the gateway sink into `InboundDeps` (`fmcp-mcp`); wraps `initialize`, `list_tools`, `call_tool` in `crates/fmcp-mcp/src/inbound/handler.rs` with timing and maps result/err to the §25 level/message/outcome/source table (upstream failure categories from `errormap`, unlisted vs VMCP-excluded); emits one `warn` rejection event from `mount.rs` for post-auth 403; 401 and host rejection emit none.

  **Done when:** one `tools/call` through `/mcp` or `/mcp/<slug>` writes exactly one `gateway` row with key id, snapshot label, endpoint, duration, outcome and message; `initialize`/`tools/list` rows are `debug`; an upstream failure row is `error` with a stable category and no raw payload; unlisted on union/server and excluded on VMCP produce the right message/source; post-auth 403 writes one warn row; 401 and bad-host write zero; a pre-filled queue or paused writer never delays the MCP response and increments the dropped counter; no `fmcp-store`/`sqlx` import appears in `fmcp-mcp`.

  **Proof:** `cargo test -p fmcp-mcp -p fmcp-server telemetry && cargo test -p fmcp-server --test events_routes && sh scripts/check-arch.sh`

  **Touches:** `crates/fmcp-auth/src/virtual_key.rs`, `crates/fmcp-server/src/telemetry.rs`, `crates/fmcp-server/src/handlers/mount.rs`, `crates/fmcp-server/src/state.rs`, `crates/fmcp-mcp/src/inbound/{mod,handler}.rs`, `crates/fmcp-server/tests/events_routes.rs`

  **Depends on:** U1, U2

**Checkpoint:** `cargo test --workspace` and `sh scripts/check-arch.sh` green before U4 starts.

## Phase 2: UI

- [x] U4: UI API layer and connect helpers

  **Does:** rewrites `ui/src/api/events.ts` (`EventLevel` incl. `debug`, `EventView` with gateway fields, `EventsEnvelope`/`EventFacets`, `eventsPath({level,source,virtualKeyId,limit})`, `useEvents` returning the envelope with 10s poll and 5s while Live, pause support); adds `ui/src/api/dashboard.ts` (`useDashboardSummary`, 10s poll); changes `ui/src/lib/connect.ts` to `resolveBaseUrl(me, origin)` (no override), keeps `buildConnectSnippets(base, vmcpSlugs)` and adds the four dashboard config templates in spec order (Claude Code, Cursor, VS Code, Codex) with the exact strings and placeholder; updates `ui/src/lib/connect` tests and call sites compile via U8.

  **Done when:** `eventsPath` omits empty params and encodes `source`/`virtual_key_id`; no token appears in any response type; `resolveBaseUrl` returns `public_base_url` trimmed or the page origin and has two arguments; the four template builders emit the exact spec strings against any base including the `fmk_<your-virtual-key>` placeholder; unit tests cover both base branches and each template.

  **Proof:** `cd ui && bun test src/components/connect.test.ts src/api/events.test.ts && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/api/events.ts`, `ui/src/api/dashboard.ts`, `ui/src/lib/connect.ts`, `ui/src/components/connect.test.ts`, `ui/src/api/events.test.ts`

  **Depends on:** U2 (contract), U3 optional for live data

- [x] U5: Logs page rewrite

  **Does:** rewrites `ui/src/pages/Logs.tsx` and adds `ui/src/pages/views/logs/{LogsList,LogLevelBadge,display}.ts`: 64px top bar (title, `<shown> of <filtered>`/`<n> of <total>` count, 240×36 search, `Live` toggle with pulse), 52px panel header (`All events`, badge, three filter inputs), 5-column desktop table (88/76/150/flex/150, 48px rows) with TIME `HH:MM:SS` local, level badge (dot + uppercase word, word hidden below 640px), SERVER name + `/mcp/<slug>` (`Union`/`Gateway` fallbacks), MESSAGE single-line with cause highlight, VIRTUAL KEY mask via `keyMask` (no copy control, never full key), 390px two-line rows, empty state (`No events yet`, body naming five columns, `Logs are kept for 30 days, then dropped.`, 20/8/24 spacers, no table head, inputs usable), no-match state (`No events match these filters`, body repeating filters + total, `Clear filters` primary, `Search messages instead` ghost clearing filters + focusing search, no table head), client-side search within loaded filtered rows, Live paused behaviour (`Paused`, `N new` chip, polite live region).

  **Done when:** empty database renders the empty state and no table head at desktop and 390px; 10 fixture rows show the five columns, mask, badge words, source cells and counts `10 of 10`; the token never appears in the DOM; search narrows within filters and keeps features; no-match state and both actions behave as specified; paused tail counts new rows without scrolling or moving focus.

  **Proof:** `cd ui && bun test src/pages/logs-page.test.tsx && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/Logs.tsx`, `ui/src/pages/views/logs/LogsList.tsx`, `ui/src/pages/views/logs/LogLevelBadge.tsx`, `ui/src/pages/views/logs/display.ts`, `ui/src/pages/logs-page.test.tsx`, `ui/package.json`

  **Depends on:** U4

- [x] U6: Log Filter Menu component

  **Does:** adds `ui/src/pages/views/logs/LogFilterMenu.tsx`: one 224px component rendered as three instances (Level, Server, Virtual key): header axis name + total, option rows 30px with count and tick (6px level dot on Level), rule, footer `Reset` (one axis back to All, closes without applying/refetching) + `Apply` (closes, sets the axis, refetches); options and counts from the §23 envelope facets (never constants), options with zero stay listed; `role="listbox"` named for the axis, `role="option"` with `aria-selected`, accessible names including counts, focus trap and Escape returning focus to the input; filter input states rest/set/open with set value, 6px dot on Level, clear `×` named `Clear <axis> filter`, combobox ARIA contract.

  **Done when:** opening Level shows four level options with counts summing to the day total and all three panels are 224px; with another filter active, counts follow the other filters and zero-count options remain; `Reset`/`Apply` act on one axis only; keyboard open/Escape/focus and ARIA roles match the spec; changing one axis leaves the others applied.

  **Proof:** `cd ui && bun test src/pages/logs-filter-menu.test.tsx && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/views/logs/LogFilterMenu.tsx`, `ui/src/pages/logs-filter-menu.test.tsx`, `ui/src/pages/Logs.tsx`, `ui/package.json`

  **Depends on:** U5

- [x] U7: Dashboard page rewrite and Connect panel

  **Does:** moves the Dashboard out of `App.tsx` into `ui/src/pages/Dashboard.tsx` with `ui/src/pages/views/dashboard/{StatCards,ConnectPanel,ConfigBlock}.tsx`: 64px top bar (`Dashboard`, 240×36 search, `Add server` linking to `/servers`); four equal stat cards (Servers / Virtual MCP / Virtual Keys / Requests today) rendering `/api/dashboard/summary` values and formatted meta (`<healthy> healthy · <degraded> degraded`, `tools across <n> upstreams`, `<n> expiring this week`, `p95 <ms>ms · <pct>% errors` or `p95 — · 0.00% errors`), 390px 2×2 grid; Connect panel header (title, endpoint from `resolveBaseUrl`, `HTTP · bearer auth`), 14px 2×2 grid of four config blocks (Claude Code `shell`, Cursor `~/.cursor/mcp.json`, VS Code `.vscode/mcp.json`, Codex `~/.codex/config.toml`) with 13px client + 11px mono path, 26px Copy button named `Copy <client> config`, code surface `pre/code` filling the block, `Copied`/check for 1.5s width-reserved or `Copy failed` in `#F87171`, polite live region; 390px stacked Connect panel and cards in spec order; removes the legacy three-card + `EmptyState` layout from `App.tsx` routing (route to `<Dashboard />`).

  **Done when:** four cards show the exact values/meta from a fixture and the empty install; no `Base URL override` input exists; every Copy writes the exact displayed string (including `fmk_<your-virtual-key>`) via the shared clipboard helper and updates label/live region; 390px renders the 2×2 stats and stacked blocks; no `dashboard-empty` CTA remains.

  **Proof:** `cd ui && bun test src/pages/dashboard-page.test.tsx && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/Dashboard.tsx`, `ui/src/pages/views/dashboard/StatCards.tsx`, `ui/src/pages/views/dashboard/ConnectPanel.tsx`, `ui/src/pages/views/dashboard/ConfigBlock.tsx`, `ui/src/App.tsx`, `ui/src/pages/dashboard-page.test.tsx`, `ui/package.json`

  **Depends on:** U4

- [x] U8: Remove override call sites and retire old components

  **Does:** deletes `ui/src/pages/views/ConnectGuide.tsx`; updates `Servers.tsx`, `VirtualMcp.tsx`, `views/ServerForm.tsx` to the two-argument `resolveBaseUrl(me, origin)`; removes the lazy `ConnectGuide` import and `Home` implementation from `App.tsx`; removes `CodeBlock` usage replaced by `ConfigBlock` and deletes `CodeBlock.tsx` if unused; updates all tests asserting the override input, old three-card dashboard, old four-column logs table, old `EventView[]` array or three-argument `resolveBaseUrl`; updates `ui/package.json` test lists.

  **Done when:** `grep -rn "connect-base-input\|Base URL override\|, \"\", window.location.origin" ui/src` finds no live call site; `grep -rn "ConnectGuide" ui/src` returns nothing; old tests are replaced, not skipped.

  **Proof:** `cd ui && npm test && npm run test:components && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/views/ConnectGuide.tsx` (deleted), `ui/src/components/CodeBlock.tsx` (deleted if unused), `ui/src/pages/Servers.tsx`, `ui/src/pages/VirtualMcp.tsx`, `ui/src/pages/views/ServerForm.tsx`, `ui/src/App.tsx`, affected tests, `ui/package.json`

  **Depends on:** U7

**Checkpoint:** `cd ui && npm test && npm run test:components && npm run typecheck && npm run typecheck:test` and `cargo test --workspace` green before U9 starts.

## Phase 3: Proof

- [x] U9: Browser drives, geometry, feature docs, CHANGELOG and full gate

  **Does:** rewrites `.verify/drive/logs.mjs` (empty state → seeded gateway/lifecycle rows → 5-column table, mask, filter menus + counts, filtered/no-match states, 390px rows) and adds `.verify/drive/dashboard.mjs` (empty install → four stat cards, Connect panel four blocks, Copy label + clipboard text, no override input, 390px layout); adds `.verify/drive/logs-dashboard-geometry.mjs` asserting 1440×900 and 390×844 numbers (64px bars, 52px Logs panel header, 48px rows, 65px mobile rows, 224px filter menu, 26px Copy, 14px 2×2 grid, 390px stat grid) with screenshots in `.verify/evidence/logs-dashboard/`; maps the drives in `.verify/lib/smoke.sh`, `.verify/features/logs.md`, `.verify/features/dashboard.md`, `.verify/features/README.md`; updates `CHANGELOG.md` `[Unreleased]` in user terms; runs `bash scripts/verify.sh`.

  **Done when:** `bash scripts/verify.sh` exits 0 with all new drives in the feature-map stage; the geometry drive fails on a wrong row height/menu width/Copy height and passes on spec numbers; feature docs name driven sub-features and gotchas; `cargo fmt --check`, clippy and the architecture guard pass.

  **Proof:** `bash scripts/verify.sh && sh scripts/check-arch.sh && cargo fmt --check`

  **Touches:** `.verify/drive/logs.mjs`, `.verify/drive/dashboard.mjs`, `.verify/drive/logs-dashboard-geometry.mjs`, `.verify/lib/smoke.sh`, `.verify/features/logs.md`, `.verify/features/dashboard.md`, `.verify/features/README.md`, `CHANGELOG.md`

  **Depends on:** U8
