# 6. Disable a virtual MCP with a persisted flag that hides it from the gateway

- Status: accepted
- Date: 2026-12-24
- Deciders: @IlmanNafi11 (project owner)
- Related: [contracts.md](../contracts.md) §10, §12–15, [data.md](../data.md) → Virtual MCP lifecycle, [domain.md](../domain.md), [diagrams/flow-virtual-mcp-disable.svg](../diagrams/flow-virtual-mcp-disable.svg)

## Context

The issue asks for "mekanisme view dan disable/enable" on Virtual MCP. The Straye spec specifies a `Virtual MCP Actions Menu` item "Disable / Enable" that flips the endpoint's state in place, changes the row's status dot + label to `Disabled`/`Enabled`, empties the Tools cell on a disabled row, and keeps the item visible on every row. The `virtual_mcps` table has no enabled/disabled column (`crates/fmcp-store/migrations/0006_virtual_mcp.sql`), the gateway's `union_rules` and `slug_middleware` do not consult an enabled state for VMCPs, and the current page has no toggle. MCP servers already have an `enabled` column and the handler skips disabled servers in the union; the issue's owner answer for the VMCP case is "omitted from `/mcp` union; `/mcp/<slug>` returns the same generic `403 forbidden` as unknown/ungranted; grants remain and re-enabling restores access".

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| Persisted `enabled` column, disabled hidden from gateway (chosen) | Migration adds `virtual_mcps.enabled INTEGER NOT NULL DEFAULT 1`; toggle via partial `PUT`; union skips disabled VMCPs; `/mcp/<slug>` returns generic 403; slug/grants/rules kept | One migration + repo method + two gateway checks + UI menu item | Console and gateway must agree on the same bit; a missed gateway check would expose a "disabled" endpoint | Yes; dropping the column returns to always-enabled, and the default 1 means existing rows need no backfill |
| Delete the VMCP on Disable | Disable calls existing delete | No schema change | Destroys rules and grants; re-enable is impossible; Straye's label says Enable on a disabled row, not Restore | No |
| Accept but serve zero tools | Leave row reachable; disabled VMCP appears with `tools/list` empty | Small gateway change only | A client cannot distinguish disabled from an empty composition; contradict owner answer; endpoint still authenticates and consumes union requests | Medium |
| 404 on `/mcp/<slug>` for disabled | Return `404 not_found` | Small | Leaks existence of a slug and differs from the generic-403 rule for unknown/ungranted; contradict owner answer | Yes |

## Decision

Add `enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1))` to `virtual_mcps` (migration `0014`). `VirtualRepo` reads and writes it; create defaults to enabled; `PUT /api/virtual-mcp/{id}` with only `{"enabled": boolean}` flips it in one UPDATE. `mount.rs::union_rules` skips granted virtual MCPs whose `enabled = false`; `slug_middleware` on the VMCP branch checks `enabled` and returns the same generic `403 forbidden` body as an unknown or ungranted slug. Disabling never touches `endpoint_slugs`, `virtual_mcp_tools` or `virtual_key_grants`, so the slug stays owned and re-enabling restores access on the next request without re-granting.

## Consequences

- Easier: one toggle is visible immediately to the next gateway request; re-enable is lossless; the console's row state maps directly to one persisted bit; existing rows stay enabled through the migration default.
- Harder: two gateway paths (`union_rules` and `slug_middleware`) must both honour the bit, and tests must cover both; the console must patch the list row from the `PUT` response rather than assume success; the "Tools" count is defined as zero while disabled even though the stored rules and snapshots remain, so any code computing exposed counts must short-circuit on `enabled` consistently in list and View.
- Forbidden: releasing the slug or deleting grants on disable; returning 404 or a distinct error for a disabled slug; keeping a disabled VMCP in `/mcp` with zero tools; toggling via the full form save when only `enabled` changed (would require resending rules).
- Check: store test toggles false→true and asserts slug registry + rules + grants unchanged; route tests assert `/mcp/{disabled-slug}` body equals unknown-slug 403, `/mcp` union omits the disabled VMCP and re-enable restores it; handler test asserts `PUT {enabled:false}` returns `enabled:false, tools_exposed:0, tools_total:0` and a new target with the same slug gets `409 slug_taken` (see `plan.md`).

## Rejected options

- **Delete on disable**: destroys the composition and grants, making Enable impossible; conflicts with the Straye menu that swaps the label on the same row.
- **Reachable with zero tools**: hides the reason from clients and contradicts the owner answer.
- **404 for a disabled slug**: reveals slug existence and breaks the uniform generic-403 rule stated in ADR-003 and contracts §10.
