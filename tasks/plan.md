# Plan: Virtual MCP page, read-only View, Disable/Enable and `/mcp/<slug>`

Design: `docs/architecture/` (ADR-005 `/mcp/<slug>`, ADR-006 `virtual_mcps.enabled`, ADR-007 tool naming; `contracts.md` §12–15, `data.md` → Virtual MCP lifecycle, `building-blocks.md` → Virtual MCP section, `diagrams/flow-virtual-mcp-disable.svg`).
Spec: `design-project/docs/design/specs/virtual-mcp.md`, `components.md` → Virtual MCP Actions Menu, Tool row, Dropdown Menu.
Tasks: `tasks/todo.md`. Previous Servers pass archived at `tasks/archive/2026-12-24-servers-page-baseurl/`.

## Approach

Risk-first on the data and gateway contract, then the screen that consumes it:

```
U1 migration 0014 + store (enabled, atomic create/update with rules)   ← risk-first: schema + one transaction
 └─ U2 handlers §12/§13 (VmcpView fields, POST/PUT with tools+enabled, partial toggle, 409 slug_taken)
     ├─ U3 handlers §14 (GET /{id}/view per-server breakdown)
     ├─ U4 gateway §15 (mount.rs: disabled VMCP omitted from /mcp, generic 403 on /mcp/<slug>)
     │   └─ [checkpoint: backend green]
     └─ U5 UI api layer (types, toggle patches cached row, view fetch)
         └─ U6 Virtual MCP page per Straye (list, empty states, 390px cards, actions menu)
             └─ U7 Create/Update dialog per Straye (600px, server rows, ToolGroup, footer Enable)
                 └─ U8 View dialog per Straye (720×558, per-server cards, Update from View)
                     └─ [checkpoint: UI green] U9 browser proof at 1440×900 and 390×844, feature doc, CHANGELOG, full gate
```

Order notes:

- **U1** carries the data risk: `0014` adds `enabled` with a default so existing rows stay served, and the store moves row + slug + rules + `enabled` into one `BEGIN IMMEDIATE` transaction (`data.md` invariant table). Every later unit assumes it.
- **U2** is the API contract `contracts.md` §12–13: `VmcpView` gains `enabled`, `base_url`, `server_count`, `tools_exposed`, `tools_total`; one `POST`/`PUT` carries `tools` and `enabled`; `{ "enabled": bool }` alone is the toggle; a cross-kind slug conflict answers `409 slug_taken`. `PUT /:id/tools` and `preview-tools` stay for the virtual-key grants editor.
- **U3** and **U4** are independent after U2; both are backend-only and verified by route tests.
- **U5** is the UI contract: types that mirror §12–14, and a toggle mutation that patches the cached list row from the `200` body (no refetch, no reload — `building-blocks.md` direction rule).
- **U6–U8** rewrite the page per `specs/virtual-mcp.md`: the two recorded overrides hold (endpoint cell prints `/mcp/<slug>`, no Namespace field). Legacy behaviour the virtual-key editor still calls (`preview-tools`, `GrantsEditor`, `VmcpServerOption`) is kept; `VmcpForm.tsx` is replaced by `VirtualMcpFormDialog.tsx` and its one remaining import (`VmcpServerOption`) moves with it.
- **U9** proves the surface in bundled Chrome at both breakpoints against the spec measurements, then runs the full gate.

## Risks

| Risk | Mitigation |
|---|---|
| Existing databases hold virtual MCPs that must stay served after `0014` | The column defaults to `1` with no backfill; store test opens a pre-0014-shaped fixture, runs migrations, asserts `enabled = 1` and `/mcp/<slug>` still serves |
| A partial `PUT {enabled:false}` accidentally resets name, slug or rules | Handler treats absent fields as keep; route test flips twice and asserts slug, name, description, rules and registry row unchanged |
| A failed create leaves a VMCP row or slug claim behind | Row, slug claim, rules and `enabled` share one `BEGIN IMMEDIATE`; store test forces a rule failure and asserts zero rows in `virtual_mcps`, `virtual_mcp_tools`, `endpoint_slugs` |
| Disabled VMCP leaks existence through a different error | `/mcp/<slug>` disabled branch returns the same `forbidden()` body as unknown and ungranted; test compares the three bodies byte for byte |
| Counts in the table disagree with the View dialog | Both paths call `fmcp-core::grants::visible_tools`; handler test asserts `sum(included) = tools_exposed` and each card's `included + excluded = tools_total` |
| "Nothing checked means all tools" contradicts an empty rule set | UI sends `{server_id, tool_pattern: "*", mode: "include"}` for a group with nothing checked (or all checked); handler test asserts one stored `*` rule and `/mcp/<slug>` lists every tool of that server |
| Rewriting the page breaks the virtual-key grants editor | `GrantsEditor` keeps `useVmcpPreview` and its `grant-*` ids; its component test and `drive/keys-and-mcp.mjs` run in the checkpoint and full gate |
| Straye fidelity regressions | Follow `specs/virtual-mcp.md` measurements (64px rows, 52px header, 240×36 search, 212px menu, 720×558 View, 600px Create, 101px mobile card) and assert them in `drive/virtual-mcp-geometry.mjs` |
| 390px has no Create/View dialog in the spec | Both open the desktop dialogs until a mobile form is designed (recorded assumption in `docs/architecture/plan.md`) |

## Out of scope

Dashboard, Virtual Keys and Logs page UI; Servers page changes; Straye/design-project edits; per-server namespace storage or a new tool prefix (ADR-007); a mobile-specific Create or View sheet; moving `enabled` out of `virtual_mcps`.
