# Constraints

## Goal

Admin FMCP can sign in with email + password or Google and can reset a forgotten password through screens that match the existing Straye/design-project FMCP design; this document records the limits that design must respect.

## Constraints

| Constraint | Kind (technical, organizational, legal, budget) | Source | What it forbids |
|---|---|---|---|
| Login and reset-password screens must follow the existing Straye/design-project specs: glass inputs, 512px desktop column, 390px mobile artboards, backdrop GIF, 3-step reset flow, independent visibility toggles, and the specified copy. | Organizational / technical | User issue + `design-project/docs/design/specs/login.md`, `specs/reset-password.md`, `specs/mobile.md` | Inventing new visual tokens/components, changing the Straye design, or treating dashboard/server/virtual-key/log pages as part of this design |
| Google sign-in is allowed only when the Google account's verified email matches an existing admin in `admin_users`; it must not create self-service accounts. | Technical | User answer to routing question (2026-12-23) | Open signup, domain-wide auto-provisioning, or creating an admin on first Google login |
| Admin accounts keep a password hash. Google is an alternate credential for the same admin; reset-password still applies to the local password. | Technical | User answer to routing question (2026-12-23) | Making password optional for existing admins or replacing local password auth with a hosted-only login |
| Reset-password emails are delivered through Resend's HTTPS email API. | Technical | User answer to routing question (2026-12-23) | Adding an SMTP mailer, a different email vendor, or relying on Auth0-hosted password-reset emails |
| Reset link is single-use and expires in 30 minutes; resend is disabled for 45 seconds with the countdown on the button; the new password is at least 12 characters with a number and a symbol. | Technical / product | `design-project/docs/design/specs/reset-password.md` + user answer "fixed" (2026-12-23) | Making these limits configurably weaker, showing a strength meter, or issuing reusable/long-lived reset links |
| The reset request response must never reveal whether an email belongs to an admin. | Technical (security) | `design-project/docs/design/specs/reset-password.md` ("What must not change") | "No account found" messages, timing differences that confirm account existence, or exposing the address on the sent step for unknown accounts |
| The flow must run in the existing single Rust binary on embedded SQLite; no external database or cache service is required for sessions or reset tokens. | Technical | `SPEC.md` (Tech Stack, Storage) | A design that requires Postgres/Redis or a separate auth service to hold FMCP sessions |
| The implementation must preserve the `fmcp_session` cookie contract and the existing admin REST API under `/api/*`; the design adds endpoints rather than replacing working password login/logout/me endpoints. | Technical | `crates/fmcp-server/src/handlers/admin.rs`, `crates/fmcp-server/src/state.rs`, `SPEC.md` | Breaking existing admin session cookie semantics or forcing a lockstep change to all existing admin pages |
| Out of scope for this design: dashboard, servers, virtual MCP, virtual keys, logs UI work; changing Straye/design-project files; and implementation code. | Organizational | User issue "Out of scope" | Redesigning or implementing other pages in this design; editing the source design files; shipping code as part of this design task |
| Provider choice must work on the free tier unless the owner explicitly approves a paid plan. | Budget | User routing question and answer (2026-12-23); Auth0 pricing page and Resend pricing page | Designs that require an unapproved paid Auth0 plan, custom-domain paid plan, or paid Resend plan |
| The owner (@IlmanNafi11) is the decider for provider and architecture choices. | Organizational | User answer to routing question (2026-12-23) | Treating an agent preference as an approved decision |
| The owner creates the Google Cloud OAuth client, holds its production client secret, sets `public_base_url` in Google Cloud, and verifies the sending domain in Resend. | Organizational (ownership) | User answer 2026-12-23 | Implementation assuming another operator provisions these, or the design treating credentials/domain verification as somebody else's handoff |

## Assumptions

| Assumption | If false, what changes | How to confirm |
|---|---|---|
| Production sets `public_base_url` to the external HTTPS origin, and that origin is registered with Google Cloud as the OAuth callback origin and with Resend for the sending domain. | Google callback URLs and reset-link URLs can be built and verified; if false, redirects and emails fail or need manual host configuration. | Confirmed by owner 2026-12-23 (owner owns `public_base_url`, Google Cloud client and Resend domain); verify the config value at implementation time. |
| The deployment can provision a Resend API key and verify a sending domain. | Without these, reset email cannot be sent; the design would need an operator-configured token delivery path. | Confirmed by owner 2026-12-23 (owner verifies domain and holds the API key); check domain status before implementation. |
| The Google provider is configured to require `email_verified=true` for login. | If false, the server must reject unverified Google emails; the admin matching invariant still holds but fewer users can sign in. | Verify the tokens returned by the selected provider in a spike/test; Google ID token includes `email_verified`. |
| Existing admins are the complete set of allowed accounts; no separate allowlist exists today. | If a non-admin allowlist is wanted later, the domain model gains an allowlist/auto-provisioning rule and `admin_users` design changes. | Confirm with owner when Google sign-in is implemented. |

## Open questions

| Question | Who can answer | Blocks which unit |
|---|---|---|
| None blocking. | — | — |

Resolved 2026-12-23 by owner: Google sign-in uses direct Google OpenID Connect (Auth0 cancelled); reset email uses Resend; the owner creates the Google Cloud OAuth client and holds the production client secret, sets `public_base_url` in Google Cloud, and verifies the sending domain in Resend. Recorded in ADR-001 and ADR-002.

## Deciders

| Name or role | What they can approve or refuse |
|---|---|
| @IlmanNafi11 (project owner) | Provider choice (direct Google OIDC and Resend, chosen 2026-12-23), scope, and any paid-tier exception |

## Servers page, catalog and endpoint URL constraints (2026-12-23)

| Constraint | Kind (technical, organizational, legal, budget) | Source | What it forbids |
|---|---|---|---|
| The Servers page must match the Straye/design-project specs `specs/servers.md` and `specs/servers-catalog.md`: 5-column desktop table (Name, Base URL, Transport, Status, Actions), 390px stacked card, empty state, row action menu, Create Server dialog with the Icon field in row 1, and the Catalogs dialog (1040px, cards, categories, search). | Organizational / technical | User issue + `design-project/docs/design/specs/servers.md`, `specs/servers-catalog.md`, `components.md` → Create Server Dialog | Inventing new tokens or layouts, changing the Straye design, or redesigning other console pages in this pass |
| The Servers page starts empty. The built-in catalog is a picker shown in the Catalogs dialog, never pre-inserted into `mcp_servers` at boot. | Technical / product | User issue + owner answer 2026-12-23 | Seeding `mcp_servers` at boot, or showing built-in entries in the table until an admin adds one |
| The catalog shape is extended in Rust `CATALOG` (category, blurb, auth detail, endpoint) and served by `/api/catalog`; each entry's auth mode follows the current implementation, not a 1:1 copy of the Straye mock data. | Technical | Owner answer 2026-12-23 | Moving catalog data into the UI bundle, or forcing an auth mode the gateway cannot execute today |
| Server icon upload accepts SVG, PNG or ICO only (spec wins over the issue's webp/svg/png list), max 64 KB, square, optional; stored as a BLOB (bytes + mime + sha256) on the server record and served by one admin-session endpoint. | Technical / security | Owner answer 2026-12-23 (`icon_formats: spec`, `icon_store: blob`) + `specs/servers.md` → Create Server dialog → Icon | WebP, non-square or oversized icons; files on disk; data URLs in list responses; public unauthenticated icon URLs |
| All public MCP endpoints follow `https://[public_base_url]/mcp` (union of every MCP server and virtual MCP granted to the virtual key) and `https://[public_base_url]/mcp/[slug]` (the one server or virtual MCP owning that slug). | Technical | User issue + owner answer 2026-12-23 | Per-transport public paths, or a `/mcp/{slug}` that only resolves virtual MCPs |
| A slug is unique across MCP servers and virtual MCPs: the same `[slug]` cannot exist in both tables; creation and update reject a collision. | Technical | Owner answer 2026-12-23 | VMCP-wins shadowing, slug-prefixed paths (`/mcp/servers/...`) |
| All three upstream transports (Streamable HTTP, SSE, STDIO) remain supported; the gateway's inbound transport selects streamable (`POST /mcp/[slug]`) or legacy SSE (`GET /mcp/[slug]/sse`, `POST /mcp/[slug]/messages`), independent of the upstream transport. | Technical | User issue + owner answer 2026-12-23 | Dropping SSE or STDIO support; tying the public URL shape to the upstream transport |
| Legacy SSE endpoints stay mounted; slugs `sse` and `messages` are reserved so they cannot collide with the SSE routes. | Technical | Best practice per owner answer 2026-12-23 | Letting a server or VMCP take a reserved route segment |
| Out of scope for this design: other pages (dashboard, virtual MCP, virtual keys, logs), edits to Straye/design-project, and implementation code. | Organizational | User issue "Out off Scope" | Implementing code or redesigning other pages in this pass |

### Resolved questions (owner, 2026-12-23)

- Icon formats/size: spec wins — SVG, PNG, ICO, ≤ 64 KB, square, optional.
- Icon storage: BLOB in `mcp_servers`, served through an admin-session `GET` endpoint.
- Catalog source: keep Rust `CATALOG` as source of truth, extend its shape; auth modes stay what FMCP actually supports (`AuthMode`), Straye auth rows are mock data.
- Slug namespace: one namespace across MCP servers and virtual MCPs; duplicates forbidden.
- Legacy SSE: keep for compatibility with best-practice handling; transports remain Streamable HTTP, SSE, STDIO; the public URL stays `/mcp` and `/mcp/[slug]`.

## Virtual MCP page, view, enable/disable and public endpoint constraints (2026-12-24)

| Constraint | Kind (technical, organizational, legal, budget) | Source | What it forbids |
|---|---|---|---|
| The Virtual MCP page must match `design-project/docs/design/specs/virtual-mcp.md` and `components.md` → Virtual MCP Actions Menu and Tool row: 64px top bar (title, `N of N`, 240×36 search, New virtual MCP), 52px panel header (`All virtual MCPs`, count badge, sort), 5-column desktop table (Name, Endpoint, Tools, Status, Actions), 390px endpoint cards, the specified empty states, the 212px actions menu (Update, View, Disable/Enable, rule, Delete), the 720×558 read-only View dialog and the 600px Create/Update dialog. | Organizational / technical | User issue + Straye specs `specs/virtual-mcp.md`, `components.md` | Inventing new visual tokens or layouts, redesigning the other console pages, or editing the Straye/design-project files |
| A fresh database starts with zero virtual MCPs. The list table appears only after an admin creates one; otherwise the empty state is shown (desktop and 390px). | Technical / product | User issue "Default/kondisi awal Halaman Virtual MCP adalah empty" + Straye `specs/virtual-mcp.md` | Seeding `virtual_mcps` at boot, mock rows, or showing the table with zero rows |
| The public endpoint for a virtual MCP is `<public_base_url>/mcp/<slug>` and the union endpoint is `<public_base_url>/mcp`; both resolve servers and virtual MCPs through the single `endpoint_slugs` registry. Straye's `/virtual/<slug>` mock URL is overridden. | Technical | User issue "Mekanisme baseurl" + Owner answer 2026-12-24 (`vmcp_url: mcp_slug`) + `ADR-003`, `ADR-005` | Serving `/virtual/<slug>`, printing `/virtual/` in the console, or using one path shape per target kind |
| A virtual MCP has a persisted `enabled` flag, default on. Disable/Enable flips it in place from the row's actions menu and the list updates without a reload. A disabled endpoint is omitted from the `/mcp` union and `/mcp/<slug>` answers the same generic `403 forbidden` as unknown/ungranted; its slug stays owned and its grants survive, so re-enabling restores access. | Technical / product | User issue "view dan disable/enable" + Owner answer 2026-12-24 (`disabled: omit_403`) + `ADR-006` | Deleting grants or releasing the slug on disable, distinguishing disabled from unknown with a 404, or keeping a disabled endpoint reachable with zero tools |
| Tool naming keeps `__<vmcp-slug>__<tool>`. The Straye per-server Namespace editor, its unique-on-blur validation copy and any namespace storage are out of this pass. Raw tool names are shown in the Create and View dialogs. If two attached servers expose the same raw tool name, the VMCP exposes one `__<vmcp-slug>__<tool>` (first attached server wins) and the dialog warns; counts sum distinct exposed names. | Technical / organizational | Owner answer 2026-12-24 (`namespace: keep_vmcp_slug`) + `ADR-007` | A namespace column, changing exposed tool names, or silently dropping a duplicate tool name |
| The View dialog is read-only: header, endpoint strip, one card per attached server with Included and Excluded columns, footer Close + Update. Per server, included + excluded equal the fetched tools; the table shows `<exposed> of <total>` and the dialog repeats the same numbers. Update from View opens the editable form. | Technical / product | Straye `specs/virtual-mcp.md` → View dialog | The View dialog writing anything, a server card silently disappearing, or the table and dialog reporting different counts |
| Out of scope for this pass: dashboard, virtual keys and logs pages; further Servers page work; edits to Straye/design-project; implementation code. | Organizational | User issue "Out off Scope" | Implementing code or redesigning the other pages in this design |

### Resolved questions (owner, 2026-12-24)

- **Public virtual MCP segment:** `/mcp/[slug]` for both MCP servers and virtual MCPs, union `/mcp`; Straye's `/virtual/[slug]` is recorded as an overridden spec deviation (ADR-005).
- **Redesign scope:** full `specs/virtual-mcp.md` — list, desktop and mobile empty states, actions menu, View dialog, Create dialog and 390px cards (Owner answer 2026-12-24: `scope: full`).
- **Per-server namespace:** keep existing `__<vmcp-slug>__<tool>` tool naming; omit the Straye Namespace editor and namespace storage for this pass (Owner answer 2026-12-24: `namespace: keep_vmcp_slug`, ADR-007).
- **Disabled endpoint behaviour:** omitted from `/mcp` union; `/mcp/[slug]` returns the generic `403 forbidden`; grants and slug are kept; re-enabling restores access (Owner answer 2026-12-24: `disabled: omit_403`, ADR-006).
- **Owner decisions on scope:** the Straye artboards remain the visual authority except for the two explicit overrides above (endpoint segment, omitted namespace field); `public_base_url` remains the single origin setting for built URLs.

## Virtual Keys page, create/edit, rotate and view constraints (2026-12-24)

| Constraint | Kind (technical, organizational, legal, budget) | Source | What it forbids |
|---|---|---|---|
| The Virtual Keys page must match `design-project/docs/design/specs/virtual-keys.md` and `components.md` → Virtual Key Actions Menu: 64px top bar (title, `<filtered> of <total>`, 240×36 search, `New key`), 52px panel header (`All virtual keys`, count badge, sort), 8-column desktop table (Name, Key, Created, Expires, Status, MCP servers, Virtual MCPs, Actions), 64px rows, the 390px key card (175–181px), the specified empty states, the 212px menu (View grants, Rotate, Edit, rule, Revoke) and the 560px Create and 540px Created dialogs. | Organizational / technical | User issue + Straye specs `specs/virtual-keys.md`, `components.md` → Virtual Key Actions Menu | Inventing tokens or layouts, editing the Straye/design-project files, or redesigning dashboard, servers, virtual MCP and logs pages in this pass |
| A fresh database starts with zero virtual keys. The table appears only after an admin creates one; otherwise the empty state (desktop and 390px) with `No virtual keys yet`, `Create your first key` and the hint `A key is shown once, right after you create it.` is shown. | Technical / product | User issue "Default/kondisi awal Halaman Virtual Keys adalah empty" + Straye `specs/virtual-keys.md` → Edge cases | Seeding `virtual_keys` at boot, mock rows, or showing the table head with zero rows |
| The plaintext key is stored only as a SHA-256 hash. No plaintext, ciphertext or token tail is persisted, and the table has no copy control: the Straye "copy copies nothing" rule wins over the issue's "copy from the data table". | Technical (security) / product | Owner answer 2026-12-24 (`copy_storage: create_only`) + `ADR-008` + Straye `specs/virtual-keys.md` → What must not change | A reveal endpoint, an encrypted-token column, storing the last 4 token characters, or a copy button in the table row |
| Copy works in the one-time Created dialog (`Copy`, `Copy and close`), which cannot be dismissed by Escape or scrim click until copied once. | Technical / product | Straye `specs/virtual-keys.md` → Created surface + Owner answer 2026-12-24 (`copy_storage: create_only`) | A toast-only warning, a dismissible warning callout, or a Created dialog that can be closed before the first copy |
| The mask is `fmk_` + 12 bullets + the first 4 characters of the UUID-derived `display_id`; search matches name and that label only. | Technical | Owner answer 2026-12-24 (`mask_suffix: uuid_label`) + migration `0010` | Reintroducing a token-derived suffix, or searching by mask |
| Expires is a select with exactly `30 days`, `90 days`, `1 year`, `Never`. The issue's 7/14/30/60/90-day list is overridden by the Straye spec. | Technical / product | Owner answer 2026-12-24 (`expiry_options: spec`) + Straye `specs/virtual-keys.md` → Create surface | A date picker, a free-form number of days, or the five-value issue list |
| Create and Edit are one dialog and one request: name, expiry preset and the two grant blocks (MCP servers, Virtual MCPs) are saved atomically; the API rejects a key with no grant. Grants are never granted after creation as a separate step. | Technical / product | User issue "Proses Grant Server/VMCP hanya dapat dilakukan setelah virtual keys dibuat" + Owner answer 2026-12-24 (`grant_required: server`) + `ADR-010` | A two-call create-then-grant flow, a standalone grants dialog for authoring, or a key row with zero grants |
| Rotate mints a replacement with the same name, preset, absolute `expires_at` and grants and revokes the old key immediately; there is no 24-hour grace window. | Technical / security | Owner answer 2026-12-24 (`rotate_grace: immediate`, `rotate_expiry: inherit_absolute`) + `ADR-009` | A grace column, keeping the old token valid after rotation, reusing the key id, or restarting the lifetime on rotate |
| View grants is read-only and shows the key's servers and virtual MCPs with their tool rules; Edit changes name, preset and grant membership, never the key value. | Technical / product | Straye `components.md` → Virtual Key Actions Menu + `specs/virtual-keys.md` → Blocks | A key-value editor, a reveal, or a View dialog that writes |
| The row menu follows the Straye visibility rules: View grants and Edit always, Rotate only on an Active key, Revoke on every non-revoked key (expired keys keep Revoke, drop Rotate), one rule above Revoke. The revoked artboard draws Rotate as a third item, but the same component's Items table says Rotate applies only when Active and not expired, and the rotate endpoint returns `409 key_not_active`; the Items table wins and the revoked menu shows View grants and Edit only (spec deviation recorded here). | Technical / product | Straye `components.md` → Virtual Key Actions Menu → Items + `specs/virtual-keys.md` → Edge cases | Rotating a revoked/expired key, deleting a revoked row, hiding Revoke on an expired key, or offering a menu item that always fails with 409 |
| Out of scope for this pass: dashboard, servers, virtual MCP and logs pages; edits to Straye/design-project; implementation code. | Organizational | User issue "Out off Scope" | Redesigning the other pages or shipping code as part of this design |

### Resolved questions (owner, 2026-12-24)

- **Copy source:** the Straye rule wins: hash-only storage, no copy in the table, copy only in the one-time Created dialog (Owner answer 2026-12-24: `copy_storage: create_only`, ADR-008).
- **Expires options:** the Straye select with `30 days`, `90 days`, `1 year`, `Never`; the issue's 7/14/30/60/90-day list is not used (Owner answer 2026-12-24: `expiry_options: spec`).
- **Rotate:** mint a replacement with the same name, expiry and grants and revoke the old key immediately; no 24-hour grace (Owner answer 2026-12-24: `rotate_grace: immediate`, ADR-009).
- **Rotation expiry:** the replacement keeps the old key's absolute `expires_at`; a never-expiring key stays never (Owner answer 2026-12-24: `rotate_expiry: inherit_absolute`).
- **Name meta / owner:** the key records the creating admin's email and the table meta shows `<owner email> · <rotation note>`; legacy rows read `migration · no owner` (Owner answer 2026-12-24: `owner_meta: admin_email`).
- **Mask suffix:** the 4 characters after the bullets are the first 4 of the UUID-derived `display_id`, not the token's last 4 (Owner answer 2026-12-24: `mask_suffix: uuid_label`).
- **Empty grants:** the API rejects a create or edit with no grants (`400 validation_error`); the Create dialog keeps the primary enabled and shows the message on submit (Owner answer 2026-12-24: `grant_required: server`).
