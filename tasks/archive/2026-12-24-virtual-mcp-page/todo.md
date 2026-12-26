# Virtual MCP page, read-only View, Disable/Enable and `/mcp/<slug>` - Task List

Design: `docs/architecture/` (`contracts.md` §12–15, `data.md` → Virtual MCP lifecycle, `building-blocks.md` → Virtual MCP section, ADR-005, ADR-006, ADR-007, `diagrams/flow-virtual-mcp-disable.svg`).
Plan: `tasks/plan.md`. Spec: `design-project/docs/design/specs/virtual-mcp.md`, `components.md` → Virtual MCP Actions Menu, Tool row, Dropdown Menu.

Rules: `CONSTRAINTS.md` not weakened; no suppression/stub comments; rmcp only in `fmcp-mcp`
(`sh scripts/check-arch.sh`); secrets never logged or returned; one slug authority (`endpoint_slugs`);
legacy `vmcp-*` / `vmcps-*` test ids kept until the page cutover (U6) explicitly replaces them.

Status: **complete** — U1–U9 done and verified (2026-12-24).

## Phase 1: Data and gateway contract (risk-first)

- [x] U1: Migration 0014 + `enabled` and atomic rules in the store

  **Does:** `0014_virtual_mcp_enabled.sql` adds `enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1))` to `virtual_mcps`; `Vmcp` and `NewVmcp` carry `enabled` (default `true`); `create_vmcp` and `update_vmcp` write row + slug claim/rename + optional full rule replacement + `enabled` in one `BEGIN IMMEDIATE`; `set_vmcp_enabled(id, bool)`; `tools_for_vmcp` orders by `virtual_mcp_tools.rowid`; `list_vmcp_rules` helper for an N+1-free list.

  **Done when:** a pre-0014 database migrated forward reads `enabled = 1` for every row; `INSERT ... enabled = 2` fails the CHECK; creating with rules persists row, registry entry and rules together and a failed rule write leaves zero rows in all three tables; `set_vmcp_enabled` flips only the row and never touches `endpoint_slugs`, `virtual_mcp_tools` or grants; rules read back in insertion order.

  **Proof:** `cargo test -p fmcp-store virtual && cargo test -p fmcp-store slug_registry`

  **Touches:** `crates/fmcp-store/migrations/0014_virtual_mcp_enabled.sql`, `crates/fmcp-store/src/virtual.rs`, `crates/fmcp-store/src/slug_registry.rs`

  **Depends on:** none

- [x] U2: Virtual MCP handlers per contracts §12–13

  **Does:** `VmcpView` adds `enabled`, `base_url` (`<public_base_url>/mcp/<slug>` or null), `server_count`, `tools_exposed`, `tools_total` (counts from `visible_tools`; exposed/total 0 when disabled); `GET /api/virtual-mcp` and `GET /api/virtual-mcp/{id}` serve them; `POST`/`PUT` accept `enabled` and `tools` atomically (absent keeps, `[]` clears); `{ "enabled": bool }` alone is the toggle; validation adds `description` > 200 and maps a cross-kind slug conflict to `409 slug_taken` with the message in `contracts.md` §13; `PUT /{id}/tools` and `preview-tools` stay.

  **Done when:** create with two servers and rules returns `201` with counts and no second call; `PUT {"enabled":false}` returns `enabled:false`, `tools_exposed:0`, `tools_total:0` and leaves slug, name, description and rules unchanged; reusing a server slug returns `409 {"error":{"code":"slug_taken","message":"\`<slug>\` is already used by another server."}}`; a 201-char description returns `400 validation_error` naming `description`; unknown id returns `404 not_found`.

  **Proof:** `cargo test -p fmcp-server --test virtual_mcp_routes`

  **Touches:** `crates/fmcp-server/src/handlers/virtual_mcp.rs`, `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/src/api_error.rs`, `crates/fmcp-server/tests/virtual_mcp_routes.rs`

  **Depends on:** U1

- [x] U3: Read-only View endpoint per contracts §14

  **Does:** `GET /api/virtual-mcp/{id}/view` returns `{ vmcp, servers: [{ server_id, server_slug, server_name, status, tools_total, included, excluded }] }` — one entry per attached server in attach order, raw tool names sorted, `included + excluded = tools_total` for `ready`, an attached server with no snapshot is `200` `status: "unavailable"` with empty lists.

  **Done when:** a two-server fixture with partial selections returns per-card counts whose `sum(included)` equals the list's `tools_exposed` and whose `tools_total` sums to the list's `tools_total`; a server without a snapshot yields `200` with `unavailable`; the endpoint never writes (rules and `updated_at` unchanged after GET).

  **Proof:** `cargo test -p fmcp-server --test virtual_mcp_routes view`

  **Touches:** `crates/fmcp-server/src/handlers/virtual_mcp.rs`, `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/tests/virtual_mcp_routes.rs`

  **Depends on:** U2

- [x] U4: Disabled VMCP on the public gateway per contracts §15

  **Does:** `union_rules` skips granted virtual MCPs with `enabled = false`; `slug_middleware` VMCP branch reads the row first and returns the generic `forbidden()` when disabled, before building a scope; slug registry entry and key grants are left intact.

  **Done when:** with a granted key, disabling VMCP V makes `/mcp/{V.slug}` return a `403` body byte-identical to an unknown slug while `/mcp` still lists the other granted targets' tools; re-enabling restores both without re-granting; `design` stays owned while disabled (a server create on that slug returns `409`); `/mcp` tests stay green.

  **Proof:** `cargo test -p fmcp-server --test inbound_slug disabled && cargo test -p fmcp-mcp inbound`

  **Touches:** `crates/fmcp-server/src/handlers/mount.rs`, `crates/fmcp-server/tests/inbound_slug.rs`

  **Depends on:** U2

  **Checkpoint:** `cargo test --workspace && sh scripts/check-arch.sh` green before U5 starts.

## Phase 2: Screen

- [x] U5: UI API layer per contracts §12–14

  **Does:** `ui/src/api/virtual.ts` extends `VmcpView` (`enabled`, `base_url`, `server_count`, `tools_exposed`, `tools_total`), `VmcpInput` (`enabled?`, `tools?`), adds `VmcpViewDialogResponse`/`useVmcpView(id)`, and `useToggleVmcp()` sending only `{"enabled": b}` and patching the cached list row from the response (no invalidation, no refetch); `VMCPS_QUERY_KEY` poll stays at 5 s while the page is open; `VmcpForm.tsx`'s `VmcpServerOption` type moves into `api/virtual.ts` so `GrantsEditor` no longer imports the form.

  **Done when:** `useToggleVmcp` on success replaces only the matching row in the query cache with the returned view, and on error leaves the cache untouched for the caller to restore; `npm test` passes `virtual.test.ts` including the new toggle patch case.

  **Proof:** `cd ui && npm test && npm run typecheck`

  **Touches:** `ui/src/api/virtual.ts`, `ui/src/api/virtual.test.ts`, `ui/src/pages/views/GrantsEditor.tsx`

  **Depends on:** U2

- [x] U6: Virtual MCP page per Straye

  **Does:** rewrites `ui/src/pages/VirtualMcp.tsx` and adds `ui/src/pages/views/virtual-mcp/{VirtualMcpList,ActionsMenu}.tsx`: 64px top bar (title + `N of N`, 240×36 search over name/slug/description, New virtual MCP), 52px panel header (`All virtual MCPs`, badge, sort), 5-column table (`NAME`, `ENDPOINT`, `TOOLS`, `STATUS`, `ACTIONS`; 64px rows; endpoint `https://<origin>/mcp/<slug>` with copy; Tools `<exposed> of <total>` empty when disabled; dot + `Enabled`/`Disabled`), desktop and 390px empty states with the spec copy, 390px 101px cards (status merged, URL row shortened, disabled drops the tool count), 212px actions menu (Update, View, Disable/Enable, rule, Delete) with pressed fill, flip-up placement and polite live-region announcement; toggle patches the row in place and returns focus to that row's trigger.

  **Done when:** an empty DB renders the empty state and no table head; three fixture rows render the spec columns, one disabled row shows muted dot + `Disabled` and an empty Tools cell; filtering to no match keeps the header and shows the no-match state; clicking Disable sends one `PUT {"enabled":false}` and the row flips without a reload and without a list refetch; the trigger is named `Actions for <name>` and the toggle item `Disable <name>` / `Enable <name>`.

  **Proof:** `cd ui && npm run typecheck && npm run typecheck:test && bun test src/pages/virtual-mcp-page.test.tsx`

  **Touches:** `ui/src/pages/VirtualMcp.tsx`, `ui/src/pages/views/virtual-mcp/VirtualMcpList.tsx`, `ui/src/pages/views/virtual-mcp/ActionsMenu.tsx`, `ui/src/pages/virtual-mcp-page.test.tsx`, `ui/src/styles.css`

  **Depends on:** U5

- [x] U7: Create/Update dialog per Straye

  **Does:** adds `ui/src/pages/views/virtual-mcp/{VirtualMcpFormDialog,ToolGroup}.tsx` and removes `ui/src/pages/views/VmcpForm.tsx`: 600px dialog with Name + Slug (derived on first keystroke, locked `/mcp/` segment, 10px mono endpoint line), Description with `<n> / 200` counter, attached server rows (`role="list"`, remove disabled at one) + Add another server picker, one `ToolGroup` per attached server (18px mark, name, `<n> tools`, 26px filter with tri-state select-all and `<n> selected`, 28px rows, 3 collapsed / 8 expanded cap, `Show <n> more`, empty-filter line, fetch-error line), summary `<exposed> of <total> selected` (`aria-live="polite"`), footer Enable switch (default on) + Cancel + Create endpoint / Save changes; "nothing checked" sends `{server_id, tool_pattern:"*", mode:"include"}`; one submit sends one `POST`/`PUT`; `slug_taken` shows under Slug, `validation_error` under its field.

  **Done when:** the dialog renders at 600px with the spec's order and tab order; attaching two servers shows two groups with independent filters and select-all acting on filtered-out rows; leaving a group unchecked submits one `*` include rule for it and the summary reads `<total> of <total> selected`; a duplicate slug shows "`<slug>` is already used by another server." and keeps the dialog open; Update prefills every value from the VMCP and its rules.

  **Proof:** `cd ui && npm run typecheck && npm run typecheck:test && bun test src/components/interactions.test.tsx src/pages/virtual-mcp-form.test.tsx`

  **Touches:** `ui/src/pages/views/virtual-mcp/VirtualMcpFormDialog.tsx`, `ui/src/pages/views/virtual-mcp/ToolGroup.tsx`, `ui/src/pages/views/VmcpForm.tsx` (deleted), `ui/src/components/interactions.test.tsx`, `ui/src/pages/virtual-mcp-form.test.tsx`

  **Depends on:** U6

- [x] U8: Read-only View dialog per Straye

  **Does:** adds `ui/src/pages/views/virtual-mcp/VirtualMcpViewDialog.tsx` and wires it to the row menu and Update-from-View: 720×558 surface, header subtitle `Read-only view · <n> servers · <exposed> of <total> tools exposed`, endpoint strip with status dot, one card per server (`role="list"` of `role="listitem"`) with Included chips (last `+<n> more` expands in place) and 196px Excluded list (last `Show <n> more`), all-included hides Excluded and drops `0 excluded`, all-excluded shows `No tools exposed`, unavailable card shows `Tools unavailable — the server did not answer` + Retry, long names truncate with `title`, footer hint + Close + Update; one 24px inset and 16/12px rhythm; scrim click closes; never writes on open.

  **Done when:** opening View issues only `GET /api/virtual-mcp/{id}/view` and renders one card per attached server in attach order with counts matching the fixture (`14+10`, `27+4`, sum 41 of 55); an unavailable server card shows the retry line while the rest render; Update closes View and opens the prefilled 600px form; Close and scrim dismiss.

  **Proof:** `cd ui && npm run typecheck && npm run typecheck:test && bun test src/pages/virtual-mcp-view.test.tsx`

  **Touches:** `ui/src/pages/views/virtual-mcp/VirtualMcpViewDialog.tsx`, `ui/src/pages/VirtualMcp.tsx`, `ui/src/pages/virtual-mcp-view.test.tsx`

  **Depends on:** U7

  **Checkpoint:** `cd ui && npm run typecheck && npm run typecheck:test && npm test && npm run test:components` green before U9 starts.

## Phase 3: Proof

- [x] U9: Browser proof, feature doc, CHANGELOG, full gate

  **Does:** adds `.verify/drive/virtual-mcp.mjs` and `.verify/drive/virtual-mcp-geometry.mjs` to `.verify/lib/smoke.sh` (empty → Create with two servers → row counts → Disable/Enable without reload → View dialog → Update from View → Delete), asserts geometry at 1440×900 and 390×844 (64px row, 52px header, 240×30+ search, 212px menu, 720×558 View, 600px Create, 101px card, 24px insets) and writes screenshots to `.verify/evidence/virtual-mcp/`; adds `.verify/features/virtual-mcp.md` and a row in `.verify/features/README.md`; updates `CHANGELOG.md` `[Unreleased]`.

  **Done when:** `bash scripts/verify.sh` exits 0 with the new drives in the feature-map stage; the geometry drive fails on a wrong row height, menu width or dialog inset and passes on the spec numbers; the feature doc lists the driven sub-features and gotchas.

  **Proof:** `bash scripts/verify.sh`

  **Touches:** `.verify/drive/virtual-mcp.mjs`, `.verify/drive/virtual-mcp-geometry.mjs`, `.verify/lib/smoke.sh`, `.verify/features/virtual-mcp.md`, `.verify/features/README.md`, `CHANGELOG.md`

  **Depends on:** U4, U8
