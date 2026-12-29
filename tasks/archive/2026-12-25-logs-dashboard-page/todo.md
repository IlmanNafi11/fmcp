# Virtual Keys page, atomic create/edit, View grants, Rotate and empty default - Task List

Design: `docs/architecture/` (`contracts.md` §16–22, `data.md` → Virtual keys, `domain.md` → Virtual key pass, `building-blocks.md` → Virtual Keys page, ADR-008, ADR-009, ADR-010, `diagrams/flow-virtual-key-rotate.svg`).
Plan: `tasks/plan.md`. Spec: `design-project/docs/design/specs/virtual-keys.md`, `components.md` → Virtual Key Actions Menu.

Rules: `CONSTRAINTS.md` not weakened; no suppression/stub comments; rmcp only in `fmcp-mcp`
(`sh scripts/check-arch.sh`); the plaintext key is returned only by create and rotate with
`Cache-Control: no-store`; no column stores token material; status comes from the server.

Status: **complete** — U1–U9 done. Proof: `bash scripts/verify.sh` exits 0; mutation proof recorded in `.verify/README.md`.

## Phase 1: Data and API contract (risk-first)

- [x] U1: Migration 0015 + transactional key repo

  **Does:** adds `0015_virtual_key_preset_owner_rotation.sql` (`expiry_preset TEXT CHECK (expiry_preset IN ('30d','90d','1y','never'))`, `created_by_email TEXT`, `rotation_count INTEGER NOT NULL DEFAULT 0`, `rotated_from_id TEXT`); `VirtualKey` gains the four columns and `KEY_COLUMNS` selects them; adds `NewKeyWithGrants` and the transactional `create_key_with_grants` (key + grants in one `BEGIN IMMEDIATE`, refuses empty grants, records preset/owner/lineage), `update_key(id, name, expiry_preset, expires_at, grants)` (same-preset save keeps `expires_at`; non-Active change refused), `rotate_key(id, actor_email)` (conditional revoke + replacement insert + grant copy in one transaction, returns the replacement and token), and `list_keys_with_summary()` (keys plus `grants_summary`, no N+1); legacy `create_key`/`NewKey` stay for test fixtures and leave the new columns at their defaults.

  **Done when:** a legacy-shaped fixture migrated forward reads `expiry_preset = null`, `created_by_email = null`, `rotation_count = 0`, `rotated_from_id = null`; `INSERT ... expiry_preset = '45d'` fails the CHECK; creating with grants writes key and grants together and an empty grant set is rejected; a forced grant failure leaves zero rows in `virtual_keys` and `virtual_key_grants`; an update with the same preset keeps `expires_at` byte-identical, a different preset on Active recomputes it, a change on a non-Active key returns conflict; two racing rotates yield one revoked old key and one replacement, and a forced insert failure leaves the old key active; the summary returns distinct server/vmcp ids and `scoped_rows` from stored rows.

  **Proof:** `cargo test -p fmcp-store virtual`

  **Touches:** `crates/fmcp-store/migrations/0015_virtual_key_preset_owner_rotation.sql`, `crates/fmcp-store/src/virtual.rs`, `crates/fmcp-store/src/virtual_keys.rs`

  **Depends on:** none

- [x] U2: Virtual key handlers and routes per contracts §16–22

  **Does:** `VirtualKeyView` adds `status`, `expiry_preset`, `created_by_email`, `rotation_count`, `rotated_from_id`, `grants_summary`; preset→`expires_at` mapping server-side (`30d`/`90d`/`1y`/`never`); `GET /api/virtual-keys` serves the extended view; `POST /api/virtual-keys` takes name (1–60), `expiry_preset` and non-empty `grants` validated with the existing §22 rules and owner from `AuthedAdmin.email`, returns `201` `no-store` with token; `GET /{id}` returns `{ key, grants }`; `GET /{id}/view` returns `{ key, servers, vmcps }` with names/slugs/`enabled` and stale targets kept as nulls; `PUT /{id}` applies optional name/preset/grants atomically and `409 key_not_active` on non-Active change; `POST /{id}/rotate` returns the replacement `201` `no-store` or `409 key_not_active`; removes `GET/PUT /{id}/grants`; `DELETE /{id}` unchanged; updates `admin_routes.rs`, `.verify/drive/api.sh` and `.verify/helpers/smoke.sh` to the new create body and routes.

  **Done when:** create with a server and VMCP grant returns `201` with the token, view fields and counts; `grants: []` returns `400 {"error":{"code":"validation_error","message":"validation error: grants: at least one server or virtual mcp"}}` and writes nothing; unknown target / wrong `server_id` scope / bad mode or pattern name their field; `PUT` same preset keeps `expires_at`; `PUT` on an expired key returns `409 key_not_active`; `POST /{id}/rotate` returns `201` with a fresh token and `no-store`, the old token fails `401 invalid_api_key`, and a second rotate returns `409`; `GET /{id}/view` keeps a deleted target as `name: null`, `enabled: false`; the removed grants routes return `404`.

  **Proof:** `cargo test -p fmcp-server --test virtual_keys_routes && cargo test -p fmcp-server --test admin_routes && sh scripts/check-arch.sh`

  **Touches:** `crates/fmcp-server/src/handlers/virtual_keys.rs`, `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/tests/virtual_keys_routes.rs`, `crates/fmcp-server/tests/admin_routes.rs`, `.verify/drive/api.sh`, `.verify/helpers/smoke.sh`

  **Depends on:** U1

  **Checkpoint:** `cargo test --workspace && sh scripts/check-arch.sh` green before U3 starts.

## Phase 2: Screen and dialogs

- [x] U3: UI API types and hooks per contracts §16–21

  **Does:** `ui/src/api/virtual.ts` extends `VirtualKeyView` with `status`, `expiry_preset`, `created_by_email`, `rotation_count`, `rotated_from_id`, `grants_summary`; adds `VirtualKeyStatus`, `ExpiryPreset`, `GrantSummary`, `KeyDetailResponse`, `KeyViewResponse`, `KeyViewTarget`, `UpdateKeyInput`, `RotateKeyResponse`; adds `useCreateKey`, `useKeyDetail(id)`, `useKeyView(id)`, `useUpdateKey`, `useRotateKey`, `useVirtualKeys` polling at 5 s; keeps the legacy `useCreateVirtualKey`, `useKeyGrants`, `useSetGrants`, `keyStatusLabel`, `CreateKeyInput` compiling until the U8 cutover; `virtual.test.ts` covers the new types' wire mapping.

  **Done when:** `npm test` passes including the new key wire-shape cases; typecheck and typecheck:test pass; `useCreateKey` posts `{name, expiry_preset, grants}` and `useRotateKey` posts to `/{id}/rotate` with a `no-store`-bearing token response type.

  **Proof:** `cd ui && npm test && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/api/virtual.ts`, `ui/src/api/virtual.test.ts`

  **Depends on:** U2

- [x] U4: Key Create/Edit dialog per Straye

  **Does:** adds `ui/src/pages/views/virtual-keys/KeyFormDialog.tsx`: 560px surface, header title/subtitle, Name field (1–60) with hint, Expires select with exactly `30 days`, `90 days`, `1 year`, `Never` (plus `Keep current expiry (<date>)` on a legacy key), two grant blocks — `MCP servers` and `Virtual MCPs` — each with `<n> of <total> selected`, tri-state `Select all` (`Select all MCP servers` / `Select all virtual MCPs`), checkbox rows named `Grant <name>`, server brand tile when `icon_url` exists, meta showing `· disabled` for a disabled target, a live summary line, validation `Grant at least one server or virtual MCP.` on submit with an empty selection, footer Cancel + `Create key`/`Save changes`; mode create emits `all` grants for ticked targets, mode edit preserves stored scoped grant rows of kept targets and emits `all` only for newly ticked targets; name/preset/grants go in one submit.

  **Done when:** the dialog renders the spec order and tab order; clearing both blocks and submitting shows `Grant at least one server or virtual MCP.` and keeps the dialog open; a checked target in edit mode keeps its `include`/`exclude` grant rows untouched; a target in both lists appears once per list; submit calls the parent once with `{name, expiry_preset, grants}`.

  **Proof:** `cd ui && bun test src/pages/virtual-keys-form.test.tsx && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/views/virtual-keys/KeyFormDialog.tsx`, `ui/src/pages/virtual-keys-form.test.tsx`, `ui/package.json`

  **Depends on:** U3

- [x] U5: Created dialog and View grants dialog per Straye

  **Does:** rewrites `ui/src/pages/views/virtual-keys/KeyCreatedDialog.tsx` (540px): success line `Key created. This is the only time it is shown.`, key box with Copy and meta strip `<name> · expires <date> · <n> servers · <n> virtual MCPs`, amber `You cannot see this key again` callout, `Where the key goes` snippet, footer `Close` + `Copy and close`, focus on Copy, Escape and scrim blocked until copied once, copy label `Copied`/`Copy failed` for 2 s with a polite live region; adds `ui/src/pages/views/virtual-keys/KeyGrantsViewDialog.tsx` (read-only: one block per kind, target name/slug/disabled mark, `all` or include/exclude patterns, stale target shown as removed, footer Close + Edit); keeps test ids `key-created-dialog`, `key-created-token`, `key-created-copy`, `key-created-close`.

  **Done when:** Escape and scrim do not close Created before Copy is pressed; pressing Copy enables dismissal and `Copy and close` copies then closes; the snippet never contains the key; View grants renders both blocks from a fixture and never issues a write; Edit calls back to the parent.

  **Proof:** `cd ui && bun test src/pages/virtual-keys-dialogs.test.tsx && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/views/virtual-keys/KeyCreatedDialog.tsx`, `ui/src/pages/views/virtual-keys/KeyGrantsViewDialog.tsx`, `ui/src/pages/virtual-keys-dialogs.test.tsx`, `ui/src/components/interactions.test.tsx`, `ui/package.json`

  **Depends on:** U3

- [x] U6: List table, 390px cards, empty states and Actions menu

  **Does:** adds `ui/src/pages/views/virtual-keys/VirtualKeysList.tsx` (top bar 64px with title, `<filtered> of <total>`, 240×36 search matching name and label only, `New key`; 52px panel header `All virtual keys` with count badge and sort; 8-column table with spec widths and 64px rows: Name tile/name/meta, mask `fmk_••••••••••••<label tail>` with **no copy control**, Created date+year, Expires date+year or `Never`, Status dot+label from server `status`, MCP servers chips (two then `+n`, `None`), Virtual MCPs chips, Actions button; 390px card 175–181px with labelled rows; desktop and 390px empty states with `No virtual keys yet`, `Create your first key`, `A key is shown once, right after you create it.`; no table head when empty) and `ActionsMenu.tsx` (212px: View grants, Rotate on Active only, Edit, rule, Revoke on non-revoked; names `Rotate <name> key`, trigger `Actions for <name>`).

  **Done when:** empty list renders the empty state and no table head; four fixture rows render the eight columns with mask text containing no token; search filters on name and suffix and updates `<filtered> of <total>`; the mask cell contains no button; an Expired row's menu has View grants, Edit, Revoke and no Rotate; a Revoked row's menu has View grants and Edit only; the Rotate item is named for its row.

  **Proof:** `cd ui && bun test src/pages/virtual-keys-list.test.tsx && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/views/virtual-keys/VirtualKeysList.tsx`, `ui/src/pages/views/virtual-keys/ActionsMenu.tsx`, `ui/src/pages/virtual-keys-list.test.tsx`, `ui/package.json`

  **Depends on:** U4, U5

- [x] U7: Virtual Keys page cutover

  **Does:** rewrites `ui/src/pages/VirtualKeys.tsx` to compose the list, menus and dialogs: loads keys and servers/VMCPs, wires Create → `useCreateKey` → Created dialog; Edit → `useKeyDetail` → prefilled `KeyFormDialog` → `useUpdateKey` (a `409 key_not_active` keeps the dialog open with the message and offers Rotate/Create); View grants → `useKeyView` → `KeyGrantsViewDialog` with Edit handoff; Rotate → confirm naming the key and saying the old key stops working immediately → `useRotateKey` → Created dialog; Revoke → confirm → `useRevokeVirtualKey`; empty state is the default on zero keys; list updates from the mutation responses/invalidation; errors stay in their dialog or page alert.

  **Done when:** on an empty database `/workspace/virtual-keys` shows the empty state and no table head; creating with name, `90 days` and two grants sends one `POST /api/virtual-keys` and opens Created with the token; the table row then renders mask, status, chips and meta from the response; Edit saves name, preset and grants in one `PUT`; Rotate confirms, calls `POST /{id}/rotate` once, leaves the old row `Revoked`, adds the replacement `Active` and opens Created with the new token; Revoke marks the row `Revoked`.

  **Proof:** `cd ui && bun test src/pages/virtual-keys-page.test.tsx && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/VirtualKeys.tsx`, `ui/src/pages/virtual-keys-page.test.tsx`, `ui/src/pages/views/virtual-keys/ActionsMenu.tsx`, `ui/package.json`

  **Depends on:** U6

- [x] U8: Remove the legacy grants editor and old create path

  **Does:** deletes `ui/src/pages/views/GrantsEditor.tsx`, `ui/src/pages/views/KeyCreatedDialog.tsx`, and the legacy key helpers/hooks in `ui/src/api/virtual.ts` (`useCreateVirtualKey`, `useKeyGrants`, `useSetGrants`, `keyStatusLabel`, old `CreateKeyInput`, `KEY_GRANTS_QUERY_KEY`); moves the key-created tests in `ui/src/components/interactions.test.tsx` to the new dialog; fixes `ui/src/components/ToolPicker.tsx` comment reference; updates the `ui/package.json` `test:components` file list; replaces any test asserting the old grants route or date input.

  **Done when:** `grep -rn "GrantsEditor\|useKeyGrants\|useSetGrants\|/grants\|keyStatusLabel\|useCreateVirtualKey" ui/src crates scripts .verify` returns no live call site (only historical docs or removed-route tests); `npm test`, `npm run test:components` and both typechecks pass.

  **Proof:** `cd ui && npm test && npm run test:components && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/pages/views/GrantsEditor.tsx` (deleted), `ui/src/pages/views/KeyCreatedDialog.tsx` (deleted), `ui/src/api/virtual.ts`, `ui/src/components/interactions.test.tsx`, `ui/src/components/ToolPicker.tsx`, `ui/package.json`

  **Depends on:** U7

  **Checkpoint:** `cd ui && npm test && npm run test:components && npm run typecheck && npm run typecheck:test` and `cargo test --workspace` green before U9 starts.

## Phase 3: Proof

- [x] U9: Browser proof, geometry drive, feature doc, CHANGELOG, full gate

  **Does:** rewrites `.verify/drive/keys-and-mcp.mjs` for the new flow (empty state → Create with `90 days` + Echo grant → Created copy → token reaches `/mcp` → Edit name/preset → Rotate confirm → old token 401 → replacement lists the tool → Revoke) and adds `.verify/drive/virtual-keys-geometry.mjs` asserting 1440×900 and 390×844 numbers (64px top bar, 52px panel header, 64px rows, column starts aligned, key mask not a control, 212px menu, 560px Create, 540px Created, 175–181px card) with screenshots in `.verify/evidence/virtual-keys/`; maps both drives in `.verify/lib/smoke.sh` and `.verify/features/virtual-keys.md` + `.verify/features/README.md`; updates `CHANGELOG.md` `[Unreleased]`.

  **Done when:** `bash scripts/verify.sh` exits 0 with both new drives in the feature-map stage; the geometry drive fails on a wrong row height, menu width or dialog width and passes on the spec numbers; the feature doc names the driven sub-features and gotchas; `cargo fmt --check`, clippy and the architecture guard pass.

  **Proof:** `bash scripts/verify.sh`

  **Touches:** `.verify/drive/keys-and-mcp.mjs`, `.verify/drive/virtual-keys-geometry.mjs`, `.verify/lib/smoke.sh`, `.verify/features/virtual-keys.md`, `.verify/features/README.md`, `CHANGELOG.md`

  **Depends on:** U8
