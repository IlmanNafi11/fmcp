# 10. Create and edit a virtual key with its expiry preset and grants in one atomic request

- Status: accepted
- Date: 2026-12-24
- Deciders: @IlmanNafi11 (project owner)
- Related: [contracts.md](../contracts.md) §17, §20, [data.md](../data.md) → Virtual keys, Straye `specs/virtual-keys.md` → Create surface, `components.md` → Virtual Key Actions Menu → Edit

## Context

Today `POST /api/virtual-keys` takes only `name` and an optional absolute `expires_at`; grants are written later by `PUT /api/virtual-keys/{id}/grants`, and the UI opens a separate Grants dialog. The issue names this as a defect: granting a server or virtual MCP only works after the key exists, so the admin clicks more than necessary, and the grant decision belongs in the Create dialog. The Straye Create dialog draws two grant blocks (`MCP servers` and `Virtual MCPs`) with checkbox rows, counts and a summary line, plus a fixed Expires select (`30 days`, `90 days`, `1 year`, `Never`). The owner answered `grant_required: server` (the API must reject a key with no grants) and `expiry_options: spec` (the four Straye options, overriding the issue's 7/14/30/60/90 list).

Two details from the running code shape the contract. Existing grants can be scoped (`include`/`exclude` tool patterns, `server_id` scope from migration `0011`); the Straye dialog only ticks whole servers/endpoints. And an Edit dialog must not silently re-time an existing key: re-sending a preset must not extend its lifetime on every save.

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| Atomic key + grants + preset (chosen) | `POST /api/virtual-keys` takes `name`, `expiry_preset` (`30d|90d|1y|never`) and `grants` (≥ 1); `PUT /api/virtual-keys/{id}` takes optional `name`, `expiry_preset`, `grants` and replaces them in one transaction; one Create/Edit dialog; checkbox membership preserves existing scoped grant rows for kept targets and writes `all` for newly added targets | New request fields, breaking change to `POST`, remove the grants endpoints and the pattern editor UI | Existing scoped grants are not editable at tool level in this dialog (they are preserved and shown in View grants); legacy custom expiries need a "keep current" option | Yes for the preset/UI; the API break is one SPA consumer |
| Keep two-step create then grants | UI calls create, then grants editor | No backend change | The issue's "more clicks" defect remains; a failure between calls leaves an ungranted key; empty-grant keys remain possible | Yes |
| Client-only enforcement | Create dialog blocks submit with no grants; API unchanged | Cheaper | Any other caller can create an unusable key; owner chose server-side (`grant_required: server`) | Yes |
| Accept the issue's five presets (7/14/30/60/90 days) | Dropdown with seven options incl. Never | Diverges from Straye artboard | Design rule says the Straye design is authoritative; owner chose `expiry_options: spec` | Yes |

## Decision

Creating or editing a virtual key is one atomic request that carries its full definition. `POST /api/virtual-keys` accepts `{ name, expiry_preset: "30d" | "90d" | "1y" | "never", grants: GrantInput[] }`, requires at least one grant, computes `expires_at` from the preset (never → `NULL`), records `created_by_email` from the admin session, and inserts the key and its grant rows in one transaction. `PUT /api/virtual-keys/{id}` accepts optional `name`, `expiry_preset` and `grants` (a full replacement when present, non-empty), commits the row update and grant replacement in one transaction, and changes expiry only while the key is Active; re-sending the same preset keeps the existing absolute `expires_at`. The Create and Edit dialogs are one component: Name, Expires select with exactly `30 days`, `90 days`, `1 year`, `Never`, and the two grant blocks; an Edit on a key with a legacy custom expiry seeds a "Keep current expiry (<date>)" choice. Checkbox membership preserves the stored grant rows of targets that stay checked, writes an `all` grant for newly checked targets, and removes all rows of unchecked targets; tool-level scoping is read-only and visible in View grants. `GET/PUT /api/virtual-keys/{id}/grants` are superseded by `GET/PUT /api/virtual-keys/{id}` and removed in the same change.

## Consequences

- Easier: a key can never exist without a grant; create/edit is one round trip and one transaction; the Expires control matches the Straye artboard; the Straye grant blocks are the only grant editor.
- Harder: `POST /api/virtual-keys` is a breaking contract change (old bodies lack `grants`/`expiry_preset`), so the SPA and the `.verify` drives are updated in the same implementation change; the per-tool scoped grant editor (`GrantsEditor.tsx`) is retired and scoped grants can only be preserved or viewed, not authored at tool level in this UI; a legacy non-preset expiry cannot be represented as a preset and needs the "Keep current" option.
- Forbidden: a key row with zero grants, a two-call create path in the UI, recomputing `expires_at` when the same preset is saved again, dropping stored scoped grants for a target that stays checked, and accepting a client-supplied owner email.
- Check: route/store tests assert a create with grants writes key + grants in one transaction, an empty `grants` returns `400 validation_error` and writes nothing, `PUT` with name + preset + grants is idempotent for the same body, `PUT` extending an expired key returns `409 key_not_active`, and a broken grant insert rolls back the key row; UI test asserts one request per Create/Edit and the four expiry labels; `plan.md` lists the proof command.

## Rejected options

- **Keep two-step create then grants**: leaves the issue's extra-click and partial-failure defects in place.
- **Client-only "at least one grant"**: owner chose the server rule (`grant_required: server`); a second caller would still create unusable keys.
- **The issue's 7/14/30/60/90 presets**: owner chose the Straye spec (`expiry_options: spec`); the artboard is the visual authority.
- **Replacing the whole stored grant set from checkbox state with `all` grants**: would silently widen a scoped key to every tool on save; preserving kept targets' rows avoids that.
