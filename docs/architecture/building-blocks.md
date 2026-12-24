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
