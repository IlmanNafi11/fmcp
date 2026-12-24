# FMCP architecture index

Four passes over the same repository, all keeping the existing FMCP model and the Straye/design-project UI design: (1) admin authentication additions (Google sign-in and password reset); (2) the Servers page, its Catalogs dialog, optional server icons and the public MCP endpoint URL (`/mcp`, `/mcp/[slug]`); (3) the Virtual MCP page to the Straye spec, with its read-only View, Disable/Enable toggle and the same `/mcp/[slug]` public endpoint; (4) the Virtual Keys page to the Straye spec, with its empty default, atomic create/edit of preset + grants, View grants, immediate Rotate and hash-only storage.

## Artifacts

- [plan.md](./plan.md) — ordered units, each with a done condition and proof command
- [constraints.md](./constraints.md) — goal, hard limits (existing-admin-only Google, fixed reset constants, Resend delivery; Straye fidelity, empty Servers default, SVG/PNG/ICO icons, one slug namespace, kept legacy SSE), assumptions, open questions, resolved owner answers and deciders
- [quality-attributes.md](./quality-attributes.md) — measurable scenarios for latency, no account enumeration, token replay/expiry, session revocation, mail outage and UI fidelity, plus Servers page fidelity, empty default, catalog-as-picker, icon validation/serving, slug uniqueness and `/mcp/[slug]` routing; Virtual MCP fidelity, empty default, atomic create, count agreement, read-only View, toggle without reload and the disabled-endpoint 403
- [domain.md](./domain.md) — admin identity, session, sign-in methods, password reset and email delivery boundaries and invariants; MCP server, virtual MCP, endpoint slug, catalog entry, icon and gateway endpoint invariants; Virtual MCP lifecycle, base URL, public scope, tool name, attach order and view invariants
- [building-blocks.md](./building-blocks.md) — module responsibilities, allowed dependencies, runtime call graph and the Servers/catalog/icon/routing modules with their direction rules; the rewritten Virtual MCP page, its list, actions menu, form dialog, tool group and view dialog with the store/handler/mount changes
- [contracts.md](./contracts.md) — the five auth operations, the six Servers/catalog/icon/gateway operations (`/api/catalog`, `/api/mcp-servers*`, `/api/mcp-servers/{id}/icon`, `ANY /mcp` + `/mcp/{slug}`, `/api/virtual-mcp*`) and the four Virtual MCP operations (`GET /api/virtual-mcp[/{id}]` with `enabled`/`base_url`/counts, atomic `POST`/`PUT` with `tools` and partial `enabled`, `GET /api/virtual-mcp/{id}/view`, the disabled-endpoint gateway amendment) with inputs, outputs, failure codes, idempotency and examples
- [data.md](./data.md) — `password_reset_tokens` shape and the Servers data: icon columns, the `endpoint_slugs` registry, catalog shape, invariants, strong consistency, expand/contract migration with rollback, credential rules; the Virtual MCP `enabled` column, rule read order and its own expand/contract migration
- [technology.md](./technology.md) — weighted comparison choosing direct Google OpenID Connect and Resend, with five-year cost and exit paths
- [decisions/ADR-001-google-oidc.md](./decisions/ADR-001-google-oidc.md) — accepted 2026-12-23: use direct Google OpenID Connect for admin sign-in; Auth0 rejected
- [decisions/ADR-002-resend-mailer.md](./decisions/ADR-002-resend-mailer.md) — accepted 2026-12-23: send reset email through the Resend HTTPS API
- [decisions/ADR-003-unified-slug-registry.md](./decisions/ADR-003-unified-slug-registry.md) — accepted 2026-12-23: one `endpoint_slugs` registry for MCP server and virtual MCP slugs, resolved by `/mcp/{slug}`; VMCP-first shadowing and path prefixes rejected
- [decisions/ADR-004-server-icons-inline-sqlite.md](./decisions/ADR-004-server-icons-inline-sqlite.md) — accepted 2026-12-23: store optional square SVG/PNG/ICO icons (≤ 64 KB) as validated SQLite BLOBs served by an admin-only endpoint; files on disk and inline data URLs rejected
- [decisions/ADR-005-virtual-mcp-mcp-slug.md](./decisions/ADR-005-virtual-mcp-mcp-slug.md) — accepted 2026-12-24: virtual MCPs are public at `/mcp/<slug>` like servers; Straye's `/virtual/<slug>` and an alias prefix rejected
- [decisions/ADR-006-virtual-mcp-enabled-flag.md](./decisions/ADR-006-virtual-mcp-enabled-flag.md) — accepted 2026-12-24: disable with a persisted `enabled` flag that hides the endpoint from `/mcp` and answers the generic 403 on `/mcp/<slug>`; delete-on-disable and zero-tools rejected
- [decisions/ADR-007-vmcp-tool-naming.md](./decisions/ADR-007-vmcp-tool-naming.md) — accepted 2026-12-24: keep `__<vmcp-slug>__<tool>` tool naming and omit the per-server namespace editor; stored namespace and display-only namespace rejected
- [decisions/ADR-008-virtual-key-hash-only.md](./decisions/ADR-008-virtual-key-hash-only.md) — accepted 2026-12-24: keep virtual keys hash-only, remove the table copy action and keep copy in the one-time Created dialog; encrypted-at-rest and session-local plaintext rejected
- [decisions/ADR-009-virtual-key-rotate-immediate.md](./decisions/ADR-009-virtual-key-rotate-immediate.md) — accepted 2026-12-24: rotate by minting a replacement with copied grants and the same absolute expiry and revoking the old key immediately; 24-hour grace, in-place hash replacement and client-side orchestration rejected
- [decisions/ADR-010-virtual-key-atomic-create-edit.md](./decisions/ADR-010-virtual-key-atomic-create-edit.md) — accepted 2026-12-24: create and edit a virtual key with its expiry preset and grants in one atomic request and one dialog; two-step create-then-grants, client-only enforcement and the five-value issue preset list rejected
- [diagrams/flow-google-signin.svg](./diagrams/flow-google-signin.svg) — numbered flow: login button to Google to session or generic login error
- [diagrams/flow-password-reset.svg](./diagrams/flow-password-reset.svg) — numbered flow: email request to token confirmation to updated password or error branches
- [diagrams/flow-mcp-endpoint.svg](./diagrams/flow-mcp-endpoint.svg) — numbered flow: client call to host/key checks to registry lookup to server or VMCP grant to scoped or union proxy, with the 403/401 terminals
- [diagrams/flow-virtual-mcp-disable.svg](./diagrams/flow-virtual-mcp-disable.svg) — numbered flow: Disable/Enable in the row menu to the partial PUT, commit or 500, row patch, then the next gateway call with the union branch, the enabled+granted decision, the generic 403 and the composed-tools terminals
- [diagrams/flow-virtual-key-rotate.svg](./diagrams/flow-virtual-key-rotate.svg) — numbered flow: Rotate in the row menu to the confirm and POST, the Active check with its 409, the one-transaction revoke+replacement with its 500 rollback, the 201 no-store response, the Created dialog, then the next gateway call's old-key 401 and replacement-key 200 terminals

## Decisions

| Number | Title | Status | Date |
|---|---|---|---|
| ADR-001 | Use direct Google OpenID Connect for admin sign-in | accepted | 2026-12-23 |
| ADR-002 | Use Resend HTTPS API for password reset email | accepted | 2026-12-23 |
| ADR-003 | Resolve public MCP endpoints through one slug registry | accepted | 2026-12-23 |
| ADR-004 | Store server icons as validated BLOBs in SQLite | accepted | 2026-12-23 |
| ADR-005 | Serve virtual MCP endpoints under `/mcp/<slug>` | accepted | 2026-12-24 |
| ADR-006 | Disable a virtual MCP with a persisted flag that hides it from the gateway | accepted | 2026-12-24 |
| ADR-007 | Keep `__<vmcp-slug>__<tool>` tool naming and omit the per-server namespace editor | accepted | 2026-12-24 |
| ADR-008 | Keep virtual keys hash-only and remove the table copy action | accepted | 2026-12-24 |
| ADR-009 | Rotate a virtual key by minting a replacement and revoking the old key immediately | accepted | 2026-12-24 |
| ADR-010 | Create and edit a virtual key with its expiry preset and grants in one atomic request | accepted | 2026-12-24 |

## Scope note

This index links every artifact under `docs/architecture/`; the count difference with `find` is this file itself, which is not self-linked. Out of scope for the Servers pass (per the issue): dashboard, virtual keys and logs UI changes; edits to Straye/design-project; implementation code; the Servers page itself, its Catalogs dialog, its icon upload and the public MCP endpoint URL are in scope there. Out of scope for the Virtual Keys pass: dashboard, servers, virtual MCP and logs pages, edits to Straye/design-project and implementation code; the Virtual Keys page to `specs/virtual-keys.md`, its empty default, the one-dialog Create/Edit with the four-option expiry select and atomic grants, the read-only View grants, the row menu's Edit and immediate Rotate, the table mask without any copy control, the Created-dialog-only copy and the new key API operations (§16–22) are in scope there, with the recorded deviations (no table copy, the revoked menu showing View grants and Edit only, the four-option expiry select). Out of scope for the Virtual MCP pass: dashboard, virtual keys and logs pages, further Servers work, edits to Straye/design-project and implementation code; the Virtual MCP page to `specs/virtual-mcp.md`, its read-only View, its Disable/Enable toggle and its `/mcp/<slug>` endpoint are in scope there, with the two recorded overrides of the Straye spec (endpoint segment, omitted per-server Namespace) in `constraints.md` → Resolved questions (owner, 2026-12-24).
