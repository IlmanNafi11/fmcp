# Building blocks and dependencies

## Modules touched

| Module | Role | May depend on | Must not know about |
|---|---|---|---|
| `ui/src/pages/Login.tsx` | Renders the Straye login artboard (desktop 512px column, mobile 390px), Google button when `/api/auth/providers` says so, "Forgot your password?" link, glass inputs; posts to `/api/login` | `api/client.ts`, `lib/password.ts`, `lib/session.ts`, new reset page routes | Resend, Google token exchange, token hashes |
| `ui/src/pages/ResetPassword.tsx` (new) | Three routes matching the Straye reset artboards: email step, sent step (address chip + 45s disabled resend), password step (two independent toggles, helper line) | `api/client.ts`, router, `lib/password.ts` | Internal account existence, token generation internals |
| `fmcp-server` `handlers/admin.rs` (+ new `handlers/auth_google.rs`, `handlers/password_reset.rs`) | HTTP surface, cookie handling, redirects, origin guard | `fmcp-auth` services, `fmcp-store`, `reqwest` (Google + Resend), `fmcp-core::crypto` | UI layout, vendor SDKs beyond HTTP JSON |
| `fmcp-auth` | `AuthService` extended with: `complete_google_login(email_verified, email)`, `request_password_reset(email)`, `confirm_password_reset(token, new_password)`, `google_enabled()`/`reset_mailer` config presence | `fmcp-store`, `fmcp-core::crypto`, `time`/`uuid` | Axum, cookies, HTTP clients (mail transport is injected as a trait implemented in `fmcp-server` or a small `fmcp-auth` boundary) |
| `fmcp-store` | `insert_reset_token`, `latest_reset_token_for_admin`, `consume_reset_token`, `delete_unused_reset_tokens`, `delete_expired_reset_tokens`, `update_admin_password`, `delete_sessions_for_admin`, all transactional where noted | SQLite only | Passwords, email sending |
| `fmcp-core/src/config.rs` | New optional config: `google_client_id`, `google_client_secret`, `resend_api_key`, `reset_from_email` (file + env `FMCP_*`) | existing config pattern | provider logic |

## Direction rules

- UI → HTTP API only. No Google/Resend credentials or provider endpoints in the browser bundle.
- `fmcp-server` → `fmcp-auth` → `fmcp-store`. The mail sender and Google HTTP client are confined to `fmcp-server` and injected into the auth flow so `fmcp-auth` stays transport-free and testable with fakes (consistent with `UpstreamConnector` in `fmcp-mcp`).
- `fmcp-auth` never imports axum or reqwest (keeps `fmcp-auth` Cargo.toml small; admin auth stays unit-testable with SQLite tempdir).
- Existing `fmcp_session` cookie creation (`handlers/admin.rs::session_cookie_headers`) is the only session-issuing code; Google callback calls the same helper rather than duplicating cookie attributes.
- `fmcp-server` continues to own the Host/Origin guard and `LoginThrottle`; new public auth routes are mounted beside `/api/login` inside the guarded router.

## Call graph (runtime)

| Caller | Callee | Direction |
|---|---|---|
| Login page | `GET /api/auth/providers`, `GET /api/auth/google/start`, `POST /api/login` | UI → server |
| Reset pages | `POST /api/password-reset/request`, `POST /api/password-reset/confirm` | UI → server |
| Server | Google authorize/token/userinfo endpoints | server → Google (outbound HTTPS, 10 s timeout) |
| Server | `POST https://api.resend.com/emails` | server → Resend (outbound HTTPS, 10 s timeout) |
| Server handlers | `AuthService` | in-process |
| `AuthService` | `Store` | in-process SQLite |

No new crate boundary or dependency direction is created beyond optional `reqwest` use in `fmcp-server` (already a dependency there).

## Servers page, catalog and endpoint routing building blocks (2026-12-23)

| Module | Role | May depend on | Must not know about |
|---|---|---|---|
| `ui/src/pages/Servers.tsx` (rewritten) | Straye Servers screen: 64px top bar (title + count, search, Catalogs, Add server), panel with 52px header + sort, 5-column table, empty state, row menu, 390px stacked cards | `api/servers.ts`, `lib/connect.ts`, `lib/session.ts`, new `views/servers/*` components | Upstream credentials, DB, endpoint routing internals |
| `ui/src/pages/views/servers/CatalogDialog.tsx` (new) | 1040px catalog dialog: search, desktop category pills, 4-col card grid (1-col on 390px), `Add` prefills Create server; close/Escape | `GET /api/catalog` shape, `ServerFormDialog` | Write endpoints; it never creates a server itself |
| `ui/src/pages/views/servers/ServerFormDialog.tsx` (new/adapted from `views/ServerForm.tsx`) | Create/edit dialog matching `specs/servers.md`: row 1 `40px 1fr 1fr` (Icon, Name, Slug), transport-segmented wiring, auth cards, custom headers/env, footer switch, validation copy | `api/servers.ts`, icon client encoding, `IconPicker` | Icon storage location or serving headers |
| `ui/src/pages/views/servers/IconPicker.tsx` (new) | 40×40 dashed tile, accepts SVG/PNG/ICO ≤ 64 KB square, client-side pre-check and preview, clear action | File API only | Server API |
| `ui/src/pages/views/servers/ServerIcon.tsx` (new) | Renders uploaded icon via `GET /api/mcp-servers/{id}/icon?v=[hash]`, else platform mark by slug (Simple Icons geometry, `assets.md`), else 11px monogram | Icon URL from `ServerView` | Raw bytes |
| `ui/src/pages/views/servers/RowActionsMenu.tsx` (new) | Straye dropdown menu with fixed dividers: Edit, Disable/Enable, Test connection, Tools, Authorize, Disconnect, Delete; flip-up near panel bottom; focus/keys | Existing mutations in `api/servers.ts` | Menu geometry internals |
| `fmcp-server` `handlers/mcp_servers.rs` | Adds `icon` input on create/update (`{ mime, data_base64 }` or `null`), `GET /api/mcp-servers/{id}/icon`, and `base_url` in `ServerView`; validates icon bytes/mime/square/64 KB; transactionally inserts registry slug | `fmcp-store`, `fmcp-core::crypto::sha256`/base64, `AppState.cfg.public_base_url` | UI layout; serving upstream URLs |
| `fmcp-server` `handlers/catalog.rs` | Serves the extended `CatalogView` (adds `category`, `auth_detail`, `endpoint`); no longer joins `configured` from a seeded table (still reports whether the slug is currently owned by a server) | `fmcp_store::catalog::CATALOG` | mcp_servers write path |
| `fmcp-server` `handlers/mount.rs` | `slug_middleware` resolves any slug through `endpoint_slugs`, then branches VMCP (VMCP rules) vs server (direct server grants); `union_middleware` unchanged in behaviour; reserved slugs enforced | `fmcp-store` (`SlugRegistryRepo`, `VirtualRepo`, `McpServersRepo`), `fmcp-mcp::inbound::ResolvedScope` | Upstream transport choice (STDIO/SSE/HTTP are proxied identically) |
| `fmcp-store` `endpoint_slugs` (new repo methods) | Single-writer slug registry: `claim_slug`, `release_slug`, `rename_slug`, `resolve_slug`; `create_server`/`update_server` and `create_vmcp`/`update_vmcp` use it inside one transaction | SQLite only | HTTP, UI |
| `fmcp-store` `catalog.rs` | Static `CATALOG` extended with `category`, `auth_detail`, `endpoint_label`; `CatalogSeeder::seed_catalog` removed from boot | existing types | Runtime state |
| `fmcp-core/src/grants.rs` / `fmcp-mcp/src/inbound/mod.rs` | `ResolvedScope::Slug` gains its target kind (`Vmcp` keeps VMCP-only filtering; `Server` keeps only direct server tools) so `/mcp/[server-slug]` lists that server's tools | existing matcher | DB |
| `fmcp-server/src/boot.rs` | No longer calls `seed_catalog`; existing seeded rows are removed by migration 0013 | — | UI |

### Direction rules

- UI renders the gateway endpoint from `ServerView.base_url` when present, otherwise `resolveBaseUrl(me.public_base_url, origin)` + `/mcp/[slug]`; it never renders the upstream `url` in the Base URL column.
- Icon bytes travel only inside create/update JSON (base64) and the authenticated `GET` endpoint; the list response carries only `{ has_icon, icon_version }`.
- The slug registry is the only authority for `/mcp/[slug]`; `mount.rs` must not query `virtual_mcps` directly for slug resolution anymore.
- `fmcp-store` owns all slug writes; handlers never `INSERT` into `endpoint_slugs` themselves.
- `fmcp-mcp` stays free of `fmcp-store`; scope filtering by target kind lives in `fmcp-mcp::inbound`.

## Virtual MCP page, view, enable/disable and public endpoint building blocks (2026-12-24)

| Module | Role | May depend on | Must not know about |
|---|---|---|---|
| `ui/src/pages/VirtualMcp.tsx` (rewritten) | Straye Virtual MCP screen: 64px top bar (title + `N of N`, search, New virtual MCP), panel with 52px header + sort, 5-column table or 390px cards, desktop + mobile empty states, row actions menu, View and Create/Update dialogs, delete confirmation | `api/virtual.ts`, `lib/connect.ts`, `lib/session.ts`, new `views/virtual-mcp/*` components, shared `components/ui/*` | Gateway middleware, SQLite, slug registry internals |
| `ui/src/pages/views/virtual-mcp/VirtualMcpList.tsx` (new) | Panel header, table head/rows (Name, Endpoint, Tools, Status, Actions), 390px endpoint card, empty state with 64px illustration and the 20/8/24/16 spacers; status dot + `Enabled`/`Disabled`, copy button, row menu trigger | `api/virtual.ts` view types, `CopyEndpointButton` pattern from `views/servers/`, `components/ui/*` | Write endpoints; it renders from props |
| `ui/src/pages/views/virtual-mcp/ActionsMenu.tsx` (new) | 212px menu with Update, View, Disable/Enable (label flips, same height), one rule, Delete; focus/Escape/return-focus; open-anchor pressed fill | existing `components/ui/dropdown-menu` | Form or gateway logic |
| `ui/src/pages/views/virtual-mcp/VirtualMcpFormDialog.tsx` (new, replaces `views/VmcpForm.tsx` when the page cutover lands) | 600px Create/Update dialog: Name, Slug with `<origin>/mcp/<slug>` preview, Description with counter, attached server rows + Add another server picker, per-server tool group (head, filter, select-all, collapsed 3 rows / 8-row cap, `Show <n> more`), summary `<exposed> of <total> selected`, footer Enable switch + Cancel + primary | `api/virtual.ts`, `api/servers.ts` (`useServers`, `useServerTools`), new `ToolGroup` | Endpoint path shape; gateway internals |
| `ui/src/pages/views/virtual-mcp/ToolGroup.tsx` (new) | One attached server's group: 18px mark, name, `<n> tools`, 26px filter with select-all + count, 28px tool rows, empty-filter line, fetch-error line, collapsed/expanded list | `api/servers.ts` tool snapshot shape, `components/ui/checkbox` | Storing rules or mapping groups to wire input |
| `ui/src/pages/views/virtual-mcp/VirtualMcpViewDialog.tsx` (new) | 720×558 read-only dialog: header subtitle, endpoint strip with status, one card per attached server with Included chips and 196px Excluded list, `+n more` / `Show n more`, footer Close + Update | `api/virtual.ts` view type, `components/ui/dialog` | Write endpoints; it never mutates |
| `fmcp-server` `handlers/virtual_mcp.rs` | Adds `enabled`, `base_url`, `server_count`, `tools_exposed`, `tools_total` to `VmcpView`; `GET /api/virtual-mcp/{id}/view`; `POST`/`PUT` accept optional `enabled` and `tools` (atomic row + slug + rules); partial `PUT` flips `enabled`; validation and error codes; `preview-tools` stays for grants UI | `fmcp-store::VirtualRepo`, `SlugRegistryRepo`, `fmcp-core::grants::visible_tools`, `AppState` (tool snapshots, config) | UI layout; upstream credentials |
| `fmcp-store` `virtual.rs` | `Vmcp.enabled: bool` from migration `0014`; `set_vmcp_enabled(id, bool)`; transactional create/update taking optional rules; `list_vmcps` / `get_vmcp` include `enabled`; rule read order = insertion (rowid); migration adds `enabled INTEGER NOT NULL DEFAULT 1` | SQLite only | HTTP, UI, gateway |
| `fmcp-store` `slug_registry.rs` | Unchanged authority for `/mcp/{slug}`; resolve returns target kind + id only (enabled is read from the target row in the handler) | SQLite only | Gateway policy |
| `fmcp-server` `handlers/mount.rs` | `union_rules` skips grants to virtual MCPs with `enabled = false`; `slug_middleware` VMCP branch returns the same generic 403 when the resolved VMCP is disabled (before grant/scope building) | `VirtualRepo`, `SlugRegistryRepo`, `fmcp-core` | UI; upstream transport selection |
| `fmcp-core` `grants.rs` (`visible_tools`) | Keeps `__<vmcp-slug>__<tool>` naming; VMCP-wins dedupe already keeps the first attached server's tool when two servers share a raw name; the exposed count is distinct names. No per-server namespace | existing matcher | DB, HTTP |

### Direction rules

- UI renders the virtual MCP endpoint from `VirtualMcpView.base_url` when present, otherwise `resolveBaseUrl(me.public_base_url, origin)` + `/mcp/<slug>`; it never prints `/virtual/<slug>`.
- A disabled row is still listed, copied, viewed, updated and deletable; only the public gateway and the Tools cell change (Tools empty, status dot + `Disabled`).
- Enable/disable is one partial `PUT /api/virtual-mcp/{id}` carrying only `enabled`; the page patches the cached list row from the response instead of refetching everything, and never reloads.
- The View dialog reads `GET /api/virtual-mcp/{id}/view`; it never derives included/excluded counts by re-implementing the matcher in the browser, and it never writes.
- A Create/Update dialog submits VMCP fields, `enabled` and the full rule list in one `POST`/`PUT`; a failed save leaves neither a VMCP row nor rule rows behind (one SQLite transaction).
- "Nothing checked in a group" is sent as `{server_id, tool_pattern: "*", mode: "include"}`; the UI never sends an empty rule list for an attached server that should expose all its tools.
- `fmcp-store` owns the `virtual_mcps.enabled` write and the transactional rules replace; handlers never issue raw SQL or a second rule-write path.
- `mount.rs` filtering by `enabled` sits in the handler layer next to grants; `fmcp-core` stays storage-free, and `fmcp-mcp` stays free of `fmcp-store`.
- No per-server namespace column, field or gateway prefix is introduced in this pass (ADR-007).

## Virtual Keys page, create/edit, rotate and view building blocks (2026-12-24)

| Module | Role | May depend on | Must not know about |
|---|---|---|---|
| `ui/src/pages/VirtualKeys.tsx` (rewritten) | Straye Virtual Keys screen: 64px top bar (title, `<filtered> of <total>`, 240×36 search, `New key`), 52px panel header (`All virtual keys`, count badge, sort), 8-column table or 390px key card, desktop + 390px empty states, row menu (View grants, Rotate, Edit, rule, Revoke), revoke confirmation, Create/Edit dialog and the Created dialog | `api/virtual.ts`, `components/EmptyState`, new `views/virtual-keys/*` components, shared `components/ui/*` | SQLite, token hashing, grant validation rules |
| `ui/src/pages/views/virtual-keys/VirtualKeysList.tsx` (new) | Panel header, table head/rows (Name, Key mask text, Created, Expires, Status dot + label, MCP servers chips, Virtual MCPs chips, Actions), 390px key card, empty state with the 20/8/24/16 spacers; status from the server `status` field; **no copy control on the mask** | `api/virtual.ts` view types, `components/ui/*` | Writes; renders from props |
| `ui/src/pages/views/virtual-keys/ActionsMenu.tsx` (new) | 212px menu: View grants, Rotate (Active only), Edit, one rule, Revoke (not on revoked); focus/Escape/return-focus; item names `Rotate <name> key`, `Actions for <name>` trigger | existing `components/ui/dropdown-menu` | Form, grant or rotation logic |
| `ui/src/pages/views/virtual-keys/KeyFormDialog.tsx` (new, replaces the inline create form and `GrantsEditor.tsx`) | 560px Create/Edit dialog: Name, Expires select with exactly `30 days`/`90 days`/`1 year`/`Never` (+ `Keep current expiry` on a legacy key), two grant blocks (MCP servers, Virtual MCPs) with Select all, counts and the summary line, validation `Grant at least one server or virtual MCP.`, footer Cancel + `Create key`/`Save changes`. Keeps a checked target's stored grant rows; new targets emit `all` | `api/virtual.ts` (key create/update/get), `api/servers.ts` (`useServers`), `api/virtual.ts` (`useVmcps`) | Token value; SQLite; the gateway |
| `ui/src/pages/views/virtual-keys/KeyCreatedDialog.tsx` (rewritten `views/KeyCreatedDialog.tsx`) | 540px Created dialog from the spec: success line, key box with Copy, amber warning callout, `Where the key goes` snippet, footer Close + `Copy and close`; Escape and scrim blocked until copied once; focus on Copy; polite live region for copy result | `lib/clipboard.ts`, `components/ui/dialog` | Creating the key; the list |
| `ui/src/pages/views/virtual-keys/KeyGrantsViewDialog.tsx` (new) | Read-only View grants dialog: one block per kind (MCP servers, Virtual MCPs), each target with its `all` or include/exclude patterns and its `enabled`/invalid state; footer Close + Edit | `api/virtual.ts` (`GET /{id}/view`) | Writes; token |
| `fmcp-server` `handlers/virtual_keys.rs` | `VirtualKeyView` gains `status`, `expiry_preset`, `created_by_email`, `rotation_count`, `rotated_from_id`, `grants_summary`; adds `GET /{id}`, `GET /{id}/view`, `PUT /{id}`, `POST /{id}/rotate`; `POST` takes `expiry_preset` + `grants`; removes `GET/PUT /{id}/grants`; maps presets to `expires_at`; validates grants via the existing rules; owner email from `AuthedAdmin`; `no-store` on create/rotate | `fmcp-store::VirtualRepo`, `fmcp-core::grants::Pattern`, `fmcp-core::crypto::generate_virtual_key`, `AppState` | UI layout; raw SQL |
| `fmcp-store` `virtual_keys.rs` (+ `virtual.rs` structs) | `VirtualKey` gains the four columns; `create_key_with_grants`, `update_key`, `rotate_key` (all `BEGIN IMMEDIATE`, atomic); `KEY_COLUMNS` extended; `NewKey` takes preset/owner/grants; migration `0015` | SQLite only | HTTP, UI, gateway |
| `fmcp-auth` `virtual_key.rs` | Unchanged: hash lookup rejects `revoked_at` and expired `expires_at`; a rotated key is revoked, so no grace branch is added | unchanged | — |

### Direction rules

- The plaintext token is produced only by `POST /api/virtual-keys` and `POST /api/virtual-keys/{id}/rotate` and is returned only there with `Cache-Control: no-store`; no other endpoint, list, view or dialog reads or persists it (ADR-008).
- The table row never renders a copy control; the Created dialog is the only copy surface.
- Create and Edit each send one request that carries name, preset and grants; the UI never chains create-then-grant and never calls a grants endpoint.
- Grant validation (target exists, scope, mode, pattern, at least one) lives in `fmcp-server` handlers; the UI mirrors the empty-grant message for fast feedback only.
- `fmcp-store` owns all `virtual_keys` and `virtual_key_grants` writes; rotate's revoke and insert share one transaction; handlers never issue raw SQL.
- Status comes from the server-computed `VirtualKeyView.status`; the UI never decides Active/Expired/Revoked from raw timestamps.
- A save with the same preset never rewrites `expires_at`; only a preset change on an Active key recomputes it.
- `expires_at` for a preset is computed server-side from `now`; the browser never sends an absolute timestamp for a new or re-preset key.

## Dashboard, Logs and gateway telemetry building blocks (2026-12-25)

| Module | Role | May depend on | Must not know about |
|---|---|---|---|
| `ui/src/pages/Dashboard.tsx` (rewritten from the inline `Home` in `App.tsx`) | Straye Dashboard screen: 64px top bar (title, 240×36 search, `Add server`), four stat cards, Connect panel; 390px 2×2 stats + stacked Connect panel; loading and now-arrival refresh | `api/dashboard.ts`, `api/me`, `api/servers.ts` (Add server route), `lib/connect.ts`, new `views/dashboard/*`, shared `components/ui/*` | SQLite, gateway middleware, event schema internals |
| `ui/src/pages/views/dashboard/StatCards.tsx` (new) | Four equal stat cards (Servers, Virtual MCP, Virtual Keys, Requests today) with label/value/meta; 390px 2×2 grid; value formatting (comma count, `p95 <ms>ms · <pct>% errors`) | `api/dashboard.ts` types, `components/ui/card` | Aggregation; it renders server-computed fields only |
| `ui/src/pages/views/dashboard/ConnectPanel.tsx` + `ConfigBlock.tsx` (new) | Connect panel: header (title, endpoint, `HTTP · bearer auth`), 14px 2×2 grid of four config blocks, each header client + path and a 26px Copy button; code surface `pre/code`; Copied/Copy failed state with polite live region | `lib/connect.ts`, `lib/clipboard.ts`, `components/ui/*` | Base URL override; it never computes the origin itself |
| `ui/src/lib/connect.ts` (changed) | `resolveBaseUrl(me, origin)` without the `override` argument; `buildConnectSnippets(base)` keeps the four dashboard configs (Claude Code, Cursor, VS Code, Codex) with exact template strings; SSE/per-VMCP snippets remain available for other pages | nothing | UI state, override storage, token values |
| `ui/src/pages/Logs.tsx` (rewritten) | Straye Logs screen: 64px top bar (title, count, 240×36 search, `Live`), 52px panel header (`All events`, badge, three filter inputs), 5-column table or 390px two-line rows, empty and no-match states, polling + Live tail pause | `api/events.ts`, `api/servers.ts`, `api/virtual.ts` (for names), new `views/logs/*` | SQL, metrics math, token material |
| `ui/src/pages/views/logs/LogFilterMenu.tsx` (new, one component, three instances) | 224px panel `role="listbox"` named for its axis: header axis + total, option rows (dot for Level, label, count, tick), rule, `Reset` + `Apply`; focus/Escape-return | `components/ui/dropdown-menu`-style popover primitive, display helpers | Fetching; it emits axis selections to the page |
| `ui/src/pages/views/logs/LogsList.tsx` + `LogLevelBadge.tsx` (new) | Table head/rows, 390px row, level badge (dot + uppercase word; word hidden below 640px), message cause highlight, source cell, mask cell, empty/no-match states with spacers | `api/events.ts` view types, `lib/clipboard.ts` (mask only), `components/ui/*` | Key plaintext; it renders masked text only |
| `ui/src/pages/views/logs/display.ts` (new, pure) | Time `HH:MM:SS` local, `keyMask` reuse, source-cell derivation from snapshot fields, message highlight after the cause colon, facet-option lists from the API envelope | nothing | React, fetch |
| `ui/src/api/events.ts` (changed) | Envelope types (`EventsEnvelope`, `EventView`, `EventFacets`), `eventsPath({level, source, virtualKeyId, limit})`, `useEvents` polling 10s (5s while Live), paused-tail state | `api/client.ts` | UI layout; no local aggregation of counts |
| `ui/src/api/dashboard.ts` (new) | `useDashboardSummary` for `GET /api/dashboard/summary`, poll 10s | `api/client.ts` | Registry internals |
| `crates/fmcp-core/src/events.rs` (changed) | `EventLevel::Debug`; `EventKind` (`lifecycle`/`gateway`), `EndpointKind`, `EventOutcome`; extra optional fields on `Event`/`NewEvent`; constructors `NewEvent::lifecycle(..)` / `NewEvent::gateway(..)`; `EventSink` trait unchanged | `fmcp-core::error` | store, HTTP, SQLite |
| `crates/fmcp-store/src/events.rs` (changed) | Reads/writes all event columns; `append_gateway_batch`; `list(filter)` returning items + `total` + `filtered_total` + cross-filtered facets; `today_summary(day)` (count, errors, durations); `prune_by_age(30d)` / `prune_older_than`; cadence counter shared | `sqlx`, `fmcp-core::events` | HTTP auth, UI |
| `crates/fmcp-store/migrations/0016_event_telemetry.sql` (new) | Rebuilds `events` with `kind`, extended `level` CHECK incl. `debug`, `vmcp_id`, `endpoint`, `virtual_key_id`, `virtual_key_display_id`, `duration_ms`, `outcome`; copies legacy rows as `lifecycle`; indexes `(at DESC, id DESC)`, `(kind, at)`, `(server_id)`, `(virtual_key_id)` | nothing | — |
| `crates/fmcp-server/src/handlers/events.rs` (changed) | §23 `GET /api/events` envelope: `limit`, `level` (incl. `debug`), `source`, `virtual_key_id`, optional `day`; `400` codes; legacy `server_id` accepted as `source=server:<id>` | `fmcp-store::EventsRepo`, `AuthedAdmin`, `AppState` | UI layout |
| `crates/fmcp-server/src/handlers/dashboard.rs` (new) | §24 `GET /api/dashboard/summary`: servers (total/healthy/degraded), virtual_mcp (total/tools/upstreams), virtual_keys (total/expiring_this_week), requests_today (total/p95_ms/errors/error_rate) | `fmcp-store` repos, `AppState.upstreams` status/tool snapshots, `fmcp-server` config | UI; no browser math |
| `crates/fmcp-server/src/telemetry.rs` (new) | Bounded channel + single writer task draining gateway events into `EventsRepo`; `try_send` never awaits; dropped-counter + warn log; shutdown flush; implements a non-blocking gateway sink handed to inbound deps | `fmcp_store::EventsRepo`, `fmcp_core::events`, `tokio` | Request handling policy |
| `crates/fmcp-server/src/handlers/mount.rs` (changed) | Builds `GatewayContext` extension (key id, `display_id`, endpoint kind + target ids, route shape) from the authenticated key; emits one rejection event on post-auth 403; passes the telemetry sink into inbound deps; never awaits the sink on the hot path | `fmcp-auth::AuthenticatedKey`, `telemetry`, `fmcp-mcp::inbound` | DB writes directly (only through the queue sink) |
| `crates/fmcp-auth/src/virtual_key.rs` (changed) | `AuthenticatedKey` gains `display_id` (read from the stored key row; snapshot label only) | `fmcp-store::VirtualRepo` | Event emission |
| `crates/fmcp-mcp/src/inbound/handler.rs` + `mod.rs` (changed) | Wraps `initialize`, `list_tools`, `call_tool` with timing; maps result/err to level, message, `outcome`, source (`server_id`/`vmcp_id`/`endpoint`); passes `GatewayContext` from request parts; emits via the gateway sink (never awaited) | `fmcp_core::events` (types + sink), `GatewayContext` extension type from `fmcp-core` or deps struct | `fmcp-store`, SQLite, HTTP response policy |
| `fmcp-server` `boot.rs` (changed) | Calls `prune_older_than(now - 30d)` at boot instead of `prune_to_cap` | `EventsRepo` | — |

### Direction rules

- Gateway telemetry is produced only by `fmcp-server` mount context + `fmcp-mcp` inbound handler, emitted through `fmcp_core::events::EventSink` into the `fmcp-server` bounded queue; `fmcp-mcp` stays free of `fmcp-store` and SQLite, and handlers never insert event rows directly outside `EventsRepo`.
- Every gateway request row is emitted exactly once: either by the inbound handler for authenticated MCP requests or by `mount.rs` for the single post-auth 403 path; no both, no double row on retries, and none on 401/host rejection.
- Event rows carry only the frozen `virtual_key_display_id` label and key id; no token, token hash, token tail or plaintext is ever written to `events`, serialized by §23 or rendered by the Logs UI.
- The browser never aggregates or invents counts: Logs facet counts, `total`/`filtered_total`, and Dashboard request metrics come from the server; the UI renders the fields it receives and only filters loaded rows by the client-side search.
- Filter menu counts are derived from the day's data with cross-filter semantics (`level` counts under source+key, `source` under level+key, `virtual_key` under level+source); options from the day stay listed with `0` when the other filters leave none.
- The base URL is resolved only by `resolveBaseUrl(me, origin)` — `public_base_url` then page origin — and no override state, query parameter or localStorage key exists; every snippet and endpoint cell uses that value.
- Copy buttons copy the exact rendered string (including the `fmk_<your-virtual-key>` placeholder) through the shared `copyText` helper; they never substitute a real key and never mutate the displayed code.
- The Logs empty state is the default on zero rows; no boot code or migration seeds events, and the table head is absent in both empty and no-match states.
- `events` is the single persisted source for both screens: `/api/events` and `/api/dashboard/summary` read the same repo with the same UTC-day and source-precedence rules; no second metrics table or in-memory counter becomes an authority.
- `debug` is a first-class level end to end (core enum → migration CHECK → store → API filter → badge/menu); no layer maps it to another level.
