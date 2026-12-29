# 7. Keep `__<vmcp-slug>__<tool>` tool naming and omit the per-server namespace editor

- Status: accepted
- Date: 2026-12-24
- Deciders: @IlmanNafi11 (project owner)
- Related: [contracts.md](../contracts.md) §12–14, [data.md](../data.md) → Virtual MCP lifecycle, [building-blocks.md](../building-blocks.md), Straye `design-project/docs/design/specs/virtual-mcp.md` → Create dialog → Servers / Tool rules

## Context

The Straye Create dialog names a per-server Namespace: "derived from the server name (`canva`, `notion`), editable, unique; a collision is rejected on blur with 'Namespace already used by Canva'", and the tool list labels tools as `canva_list_designs`. The running gateway instead exposes virtual MCP tools as `__<vmcp-slug>__<tool>` (`crates/fmcp-core/src/grants.rs::visible_tools`, `ToolDef::exposed_name`), with VMCP-wins dedupe on that exposed name; `virtual_mcp_tools` has no namespace column, and `virtual_key_grants` already stores tool names by the gateway's exposed/raw conventions. Changing the prefix would change every tool a client calls through an existing virtual MCP and would require a schema column plus migration and a matcher change. The owner answered `namespace: keep_vmcp_slug` for this pass.

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| Keep `__<vmcp-slug>__<tool>`, omit namespace editor (chosen) | No schema or gateway naming change; dialogs show raw upstream tool names per attached server; a duplicate raw name across attached servers collapses to one exposed name (first attached server wins) with a dialog warning | None beyond recording the spec deviation and a duplicate-name warning | Straye's Namespace field and its validation copy are not built; two servers sharing a tool name show one callable tool | Yes; a later pass can add namespace if a real need appears |
| Add stored per-server namespace now | New column on `virtual_mcp_tools` (or a join table), editable unique-per-VMCP value, gateway prefix `<namespace>_<tool>` or `<namespace>__<tool>` | Migration, repo change, matcher change, UI field + validation, update of every existing rule row | Breaks existing clients that call `__<vmcp-slug>__<tool>`; duplicates must be backfilled from server slug; namespace collisions with server slugs or across VMCPs need rules | Hard once clients depend on the new names |
| Add namespace as display-only | Derive a per-server label in the dialog, never store or use it in the gateway | UI string only | Reader may assume the prefix is callable; misleading | Yes |

## Decision

Tool names keep the existing `__<vmcp-slug>__<tool>` form produced by `fmcp-core::grants::visible_tools`. The Create and View dialogs show each attached server's raw upstream tool names (the Straye copy's labels), and the namespace input, its uniqueness check and "Namespace already used by …" copy are not built in this pass. When two attached servers offer the same raw tool name, the VMCP exposes a single `__<vmcp-slug>__<tool>` (existing VMCP-wins dedupe keeps the first inserted/attached server) and the Create dialog warns; list and View counts use distinct exposed names so their sums still agree.

## Consequences

- Easier: no migration for tool naming, no compatibility break for callers of existing virtual MCPs, and list/View counts can reuse the existing matcher directly.
- Harder: the Straye Create dialog is not reproduced field-for-field; a reviewer comparing the two must read `constraints.md` → Resolved questions (owner, 2026-12-24) and this ADR. The dialog needs an extra duplicate-name warning that the spec does not draw, and the spec's namespace-collision edge case ("Two attached servers share a namespace") is replaced by "two attached servers share a raw tool name".
- Forbidden: changing `exposed_name` for virtual MCPs in this pass; adding a namespace column with no gateway effect; silently dropping a duplicate raw tool from counts in one place and keeping it in another.
- Check: matcher test covers two servers offering the same raw tool name inside one VMCP and asserts one exposed name + first-server tool source; handler test asserts `GET /api/virtual-mcp` `tools_exposed` equals `sum(included)` from `GET /api/virtual-mcp/{id}/view`; UI test asserts the Create dialog renders raw tool names and shows the duplicate warning (see `plan.md`).

## Rejected options

- **Stored per-server namespace now**: breaks every existing client's tool names and adds a migration for a capability no consumer has asked to change.
- **Display-only namespace**: suggests a callable prefix that does not exist; misleading in a developer-facing dialog.
- **Ignoring the difference**: leaves a reviewer unable to tell whether the Namespace field was forgotten or deliberately dropped.
