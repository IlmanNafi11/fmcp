# Plan: Virtual Keys page, atomic create/edit, View grants, Rotate and empty default

Design: `docs/architecture/` (`contracts.md` §16–22, `data.md` → Virtual keys, `domain.md` → Virtual key pass, `building-blocks.md` → Virtual Keys page, ADR-008 hash-only, ADR-009 immediate rotate, ADR-010 atomic create/edit, `diagrams/flow-virtual-key-rotate.svg`).
Spec: `design-project/docs/design/specs/virtual-keys.md`, `components.md` → Virtual Key Actions Menu.
Tasks: `tasks/todo.md`. Previous Virtual MCP pass archived at `tasks/archive/2026-12-24-virtual-mcp-page/`.

## Approach

Risk-first on the data and API contract, then the screen that consumes it:

```
U1 migration 0015 + store (columns, atomic create/update/rotate, summaries)  ← risk-first: schema + one transaction
 └─ U2 handlers §16–22 (list view, atomic create, detail, view, atomic edit, rotate, remove grants routes)
     └─ [checkpoint: cargo test --workspace + check-arch]
     └─ U3 UI api layer (§16–21 types, hooks, polling; legacy hooks stay until cutover)
         ├─ U4 KeyFormDialog (560px create/edit: name, expiry select, two grant blocks, summary)
         ├─ U5 KeyCreatedDialog + View grants dialog
         │   └─ [checkpoint: UI unit tests + typecheck]
         ├─ U7 page cutover (VirtualKeys.tsx, list, 390px cards, empty states, ActionsMenu, revoke/rotate confirm)
         ├─ U8 remove legacy grants editor, old Created dialog, old hooks and dead tests
         └─ [checkpoint: UI tests + typecheck + npm test]
             └─ U9 browser drive + geometry drive at 1440×900 and 390×844, feature doc, CHANGELOG, full gate
```

Order notes:

- **U1** carries all the risk: migration `0015` is additive and nullable so legacy rows keep working; create, edit and rotate each write the key row and its grant rows in one `BEGIN IMMEDIATE` transaction; rotate is a conditional revoke plus replacement insert, so a failure leaves the old key active. The new `NewKey` shape touches the key-creation fixtures across crates in the same commit so the workspace keeps compiling.
- **U2** is the contract `contracts.md` §16–22. `POST /api/virtual-keys` becomes breaking (required `expiry_preset` and non-empty `grants`), `GET/PUT /{id}/grants` are removed, and the REST `.verify` scripts (`drive/api.sh`, `helpers/smoke.sh`) move to the new body in the same commit. `DELETE /{id}` is unchanged.
- **U3–U6** add the new UI contract and the three new dialog components without touching the old page, so every intermediate UI unit typechecks and tests green. The legacy `KeyCreatedDialog`, `GrantsEditor` and grants hooks stay until the cutover deletes them; the new create hook is `useCreateKey` so the old `useCreateVirtualKey` keeps compiling until U8.
- **U7** is the single screen cutover: `VirtualKeys.tsx` and its `views/virtual-keys/*` components replace the old table, create modal and grants editor, wiring every action: View grants, Rotate (Active only), Edit, Revoke, and Create → Created. Legacy test ids listed in the feature doc are replaced here; `.verify/drive/keys-and-mcp.mjs` is rewritten in U9.
- **U8** deletes the legacy UI (`GrantsEditor.tsx`, `views/KeyCreatedDialog.tsx`, `useCreateVirtualKey`, `useKeyGrants`, `useSetGrants`, `keyStatusLabel`, old `CreateKeyInput`, old component tests) and updates the component-test map.
- **U9** proves the surface in bundled Chrome at 1440×900 and 390×844 against the spec measurements and runs the full gate.

Transitional window: between U2 and U7 the old page still sends the pre-§17 create body and calls the removed grants routes, so the browser smoke stage is red until U9; each unit's scoped proof stays green, the first full gate is the final checkpoint. This is accepted because the SPA and API ship in one binary (contracts §22).

## Risks

| Risk | Mitigation |
|---|---|
| Legacy keys read the new columns wrongly or lose behavior | `0015` adds nullable/defaulted columns only; store test opens a legacy-shaped fixture and asserts `expiry_preset = null`, `created_by_email = null`, `rotation_count = 0`, `rotated_from_id = null`, and that auth/grants still work |
| Save silently extends a lifetime | Store test creates with `90d`, updates with the same preset after a clock shift, asserts byte-identical `expires_at`; a different preset on Active recomputes; a non-Active change returns conflict |
| A failed create/edit leaves key without grants or grants without key | Create/update share one transaction; store test forces a grant insert failure and asserts neither table has rows for the key |
| Concurrent rotates mint two replacements | Conditional `UPDATE … WHERE revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now)`; test races two rotates and asserts one row revoked and one replacement, and the second returns `409 key_not_active` |
| Rotate failure revokes the old key anyway | Revoke and insert share one transaction; test forces the insert to fail and asserts the old key stays Active |
| Empty grants accepted through the API | Handler returns `400 {"error":{"code":"validation_error","message":"validation error: grants: at least one server or virtual mcp"}}`; test asserts no key row and no grant row is written |
| Scoped grants (migration `0011`) silently widened by checkbox Edit | Dialog keeps a checked target's stored grant rows, writes `all` only for new targets; route test and form test assert a scoped row survives an edit that keeps the target |
| Grants disappear from a deleted target in View grants | `GET /{id}/view` reports a missing target with `name: null`, `slug: null`, `enabled: false` and keeps it in the list |
| Status differs between table and menu | One server-computed `status`; handler test asserts revoked beats expired beats active at the boundary; UI never parses timestamps for status |
| Straye fidelity regressions | Follow `specs/virtual-keys.md` numbers (64px top bar, 52px panel header, 64px rows, 212px menu, 560px Create, 540px Created, 175–181px mobile card); assert them in `drive/virtual-keys-geometry.mjs` |
| Removing grants routes breaks the virtual MCPs page or other tests | Only the old keys page and `.verify` scripts used them; `admin_routes.rs` and `.verify/drive/api.sh` are updated in U2; grep for `/grants` in the cutover checkpoint |
| 390px has no Create/Created/menu artboard | Dialogs open the desktop surfaces at 390px as recorded in `docs/architecture/plan.md` assumptions; menu/card geometry is measured from the 390px list artboard |

## Out of scope

Dashboard, Servers, Virtual MCP and Logs pages; Straye/design-project edits; a 24-hour rotate grace window (ADR-009); storing or revealing key material (ADR-008); per-tool scoped grant authoring in the key dialog; a mobile-specific Create/Created sheet.
