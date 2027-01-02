# Domain model: admin identity and password reset

## Boundaries

| Domain concept | Owner | Invariant |
|---|---|---|
| Admin account | `fmcp-auth` (`AuthService`) over `admin_users` | An admin is identified by a unique, lowercased email; every admin has a password hash. Google sign-in never creates an admin; it authenticates an existing email. |
| Admin session | `fmcp-auth` (`session`) | A session is a random id whose SHA-256 is stored; it expires at a UTC timestamp; resetting the password revokes all sessions of that admin. |
| Sign-in method | `fmcp-auth` + `fmcp-server` handlers | Two methods prove an admin: local password (argon2) or Google (OIDC with `email_verified=true`, email matches `admin_users.email`). Both end in the same `fmcp_session`. |
| Password reset | `fmcp-auth` (service) over `password_reset_tokens` | A reset request always yields the same public answer; a token is single-use, 30-minute-lived, stored only as SHA-256, and only the most recent token per admin is active. |
| Email delivery | `fmcp-server` sender module | Only the server calls Resend; no domain data is stored in Resend; failure never changes the reset API's public response. |

## Language notes

- "Admin exists" is an account fact, never revealed by the reset request. "Email verified" is a claim from Google's userinfo response, not from the client.
- "Active link" means a token row with `used_at IS NULL` and `expires_at > now`. "Revoke" means deleting session rows; there is no soft-delete on sessions.
- There is no "pending admin" state, no invitation state, no Google-linked identity record.

## Upstream servers, virtual MCPs and endpoint slugs (2026-12-23)

| Domain concept | Owner | Invariant |
|---|---|---|
| MCP server (upstream) | `fmcp-store` (`McpServersRepo`) | A row in `mcp_servers` is an admin-configured upstream; `mcp_servers` has no rows until an admin adds one (catalog entries are templates, not rows). Its slug is its public endpoint segment. |
| Virtual MCP | `fmcp-store` (`VirtualRepo`) | A named composition of tool rules over upstream servers; shares the public slug namespace with MCP servers. |
| Endpoint slug | `fmcp-store` (`SlugRegistryRepo`, table `endpoint_slugs`) | A slug belongs to exactly one target: one MCP server or one virtual MCP. Reserved slugs `sse` and `messages` are never assignable. A target's slug and the registry row change in the same transaction. |
| Catalog entry | `fmcp-store` (`CATALOG`, read by `handlers/catalog.rs`) | Static template (slug, name, blurb, category, transport, auth method/detail, endpoint or command). It is a picker: choosing it opens Create server prefilled; nothing is stored until the admin saves. |
| Server icon | `fmcp-store` + `fmcp-server` handler | Optional bytes (SVG, PNG, ICO only, ≤ 64 KB, square) stored with mime and sha256 on the server row; absent icon means the UI falls back to the platform mark or a monogram. |
| Gateway endpoint | `fmcp-server` (`mount.rs`) | `/mcp` is the union of everything granted to the calling virtual key; `/mcp/[slug]` is exactly the server or virtual MCP that owns the slug, and the key must be granted that target to reach it. |

### Language notes

- "Grant" for a server slug means a direct `GrantTarget::Server(id)` grant on the key. A grant to a virtual MCP that happens to include the server does not open `/mcp/[server-slug]`; that key uses `/mcp/[vmcp-slug]` or the union `/mcp`.
- "Grant" for a virtual MCP slug means a `GrantTarget::Vmcp(id)` grant on the key.
- "Slug" is `[a-z0-9-]`, 1–40 chars, no leading/trailing dash, no double hyphen (`is_valid_slug`), unchanged; the new rules are cross-table uniqueness and the two reserved words.
- "Base URL" shown in the UI is the gateway endpoint (`[public_base_url]/mcp/[slug]`), never the upstream URL; copying it copies the gateway URL.

## Virtual MCP page, lifecycle and public endpoint (2026-12-24)

| Domain concept | Owner | Invariant |
|---|---|---|
| Virtual MCP lifecycle | `fmcp-store` (`VirtualRepo`, `virtual_mcps.enabled`) | A virtual MCP starts enabled. `enabled = false` keeps the row, its slug registry entry, its rules and every virtual-key grant, but removes it from the gateway until re-enabled. |
| Virtual MCP base URL | `fmcp-server` handlers (`VirtualMcpView.base_url`) | `<public_base_url>/mcp/<slug>`, or `null` when `public_base_url` is unset and the UI composes the origin via `resolveBaseUrl`. It is the same URL shape as an MCP server because both resolve through `endpoint_slugs` (ADR-005). |
| Virtual MCP public scope | `fmcp-server` (`mount.rs`) | `/mcp` is the union of granted enabled MCP servers and granted enabled virtual MCPs. `/mcp/<slug>` serves a granted enabled VMCP; a disabled, unknown or ungranted target answers the same generic `403 forbidden`, and the slug stays owned while disabled (ADR-006). |
| Virtual MCP tool name | `fmcp-core` (`visible_tools`) | Exposed name stays `__<vmcp-slug>__<tool>`. A raw tool name offered by two attached servers in the same VMCP collapses to one exposed name (first attached server wins) because no per-server namespace exists (ADR-007). |
| Virtual MCP attach order | `fmcp-store` (`virtual_mcp_tools`) | Rule rows are inserted in the order the Create form lists attached servers and read back in that order (rowid); there is no separate position column. |
| Virtual MCP view | `fmcp-server` (`GET /api/virtual-mcp/{id}/view`) | Read-only per-server breakdown: `included.length + excluded.length = tools_total`; the sum of included counts equals the list's `tools_exposed`; View never writes. |
| Virtual MCP empty default | UI over `GET /api/virtual-mcp` | A fresh database has zero `virtual_mcps` rows; the page shows the empty state and no table head until an admin creates one. |

### Language notes

- "Empty" for Virtual MCP means zero stored rows (`[]` from the list endpoint), not a filter with no match and not a seeded mock set.
- "Disable" flips one persisted bit; it is not delete, not revoke, and it never edits grants or the slug registry.
- "nothing checked" in a group means every fetched tool of that server is exposed; it is stored as an `include` rule with `tool_pattern = "*"` for that server, not as the absence of a rule.
- "View" shows raw upstream tool names (the Straye copy's tool labels); the gateway prefix `__<vmcp-slug>__<tool>` is the exposed callable name.
- "Total" is the sum of the attached servers' cached snapshot tool counts; "exposed" counts distinct exposed names actually admitted by the VMCP rules.

## Virtual keys: one-time credential, presets, grants and rotation (2026-12-24)

| Domain concept | Owner | Invariant |
|---|---|---|
| Virtual key credential | `fmcp-store` (`VirtualRepo`) + `fmcp-auth` (`VirtualKeyAuth`) | A key is `fmk_` + 43 base64url characters; only its SHA-256 hash is stored, and the plaintext exists only in the create/rotate response and the Created dialog. No other form of it is persisted (ADR-008). |
| Key status | `fmcp-server` (`VirtualKeyView.status`) | `revoked` when `revoked_at` is set, else `expired` when `expires_at <= now`, else `active`. One definition for the table, the menu and the auth path; colour is never the only signal. |
| Key lifetime | `fmcp-server` (preset → `expires_at`) | A key is created with one of `30 days`, `90 days`, `1 year`, `Never`; `never` means `expires_at IS NULL`. Saving the same preset again never moves `expires_at`; changing it on an Active key recomputes it. |
| Key owner | `fmcp-server` (`AuthedAdmin.email` → `created_by_email`) | The owner is the admin session that created or rotated the key, taken from the session and never from the request body. Legacy rows have no owner and read `migration · no owner`. |
| Key grant set | `fmcp-store` (`virtual_key_grants`) | A key reaches exactly its stored grants; a key with no grant cannot be created or saved. Grants are server targets or virtual MCP targets, never one merged list. |
| Key rotation | `fmcp-store` (`VirtualRepo::rotate_key`) | Rotation mints a new key with the same name, preset, absolute `expires_at` and grant rows, and revokes the old key in the same transaction. The old credential stops authenticating on the next call; there is no grace window (ADR-009). |
| Key lineage | `virtual_keys.rotated_from_id`, `rotation_count` | The old row stays for audit and reads `revoked`; the replacement points back to it. Rotating a revoked or expired key is impossible (`409 key_not_active`). |
| Empty key list | UI over `GET /api/virtual-keys` | A fresh database has zero `virtual_keys` rows; the page shows the empty state and no table head until an admin creates a key. |

### Language notes

- "Empty" for Virtual Keys means zero stored rows (`[]`), not a search with no match and not a seeded set; no migration or boot path inserts a key.
- "Mask" is `fmk_`, 12 bullets and the first 4 characters of `display_id` (UUID-derived). It is a label, not a recoverable fragment, and it is never a control.
- "Copy" exists only in the Created dialog (`Copy`, `Copy and close`); the table has no copy action.
- "Rotate" replaces the credential, not the lifetime: the replacement keeps the old key's absolute `expires_at`.
- "View grants" is read-only; it shows names, the endpoint or server kind, and `all` vs include/exclude patterns, and writes nothing.
- "Edit" changes name, expiry preset and the target membership of grants; tool-level patterns of a kept target are preserved, not re-authored.

## Dashboard, Logs and gateway telemetry (2026-12-25)

| Domain concept | Owner | Invariant |
|---|---|---|
| Event row (`events`) | `fmcp-store` (`EventsRepo`), written through `fmcp_core::events::EventSink` | One row is either a `lifecycle` event (supervisor/runtime) or a `gateway` request event (inbound MCP request). A gateway row always carries `virtual_key_id`, `virtual_key_display_id`, `endpoint`, `duration_ms` and `outcome`; a lifecycle row carries none of those and is never counted in `Requests today`. |
| Gateway request event | `fmcp-mcp` inbound handler + `fmcp-server` mount middleware | One row per authenticated MCP request (`initialize`, `tools/list`, `tools/call`) on `/mcp` or `/mcp/<slug>`, plus one per post-auth `403 forbidden`; `401 invalid_api_key` and host-rejected requests write none. Emission never changes the response status or body. |
| Event source (Logs SERVER cell) | Derived in `fmcp-store` / `fmcp-server` | A row has exactly one displayed source, in precedence order: `server:<server_id>` → `vmcp:<vmcp_id>` → `union` (arrival on `/mcp` with no server) → `gateway` (no source). The SERVER filter matches that same bucket, so a row's cell and its filter value never disagree. |
| Virtual key snapshot on an event | `fmcp-store` (`events.virtual_key_id`, `events.virtual_key_display_id`) | The snapshot is `virtual_key_display_id`, the UUID-derived `fmk_…xxxx` label copied at emit time; it is frozen across rotate/revoke/delete and is never token-derived. A revoked/deleted key keeps its mask; its filter row is dimmed but selectable. |
| Request metrics (Dashboard) | `fmcp-server` `GET /api/dashboard/summary` over `fmcp-store` | `Requests today` counts gateway rows in the current UTC day and nothing else; `p95_ms` is nearest-rank over their `duration_ms`; `errors` counts `outcome = 'error'`; `error_rate = errors / total` (0 when total is 0). Lifecycle rows are excluded. |
| Log retention | `fmcp-server` boot + `EventsRepo` cadence prune | Rows older than 30 days are deleted; no fixed row-count cap exists. The empty-state copy names the same 30 days. |
| Dashboard summary | `fmcp-server` `GET /api/dashboard/summary` | Every count equals what the corresponding list endpoint reports at the same moment: servers total = list rows, VMCP total/tools/upstreams = enabled VMCPs + cached snapshots, keys total = list rows, expiring-this-week = Active keys with `now < expires_at <= now + 7d`. |
| Connect configuration | `ui/src/lib/connect.ts` + Dashboard Connect panel | The base URL is `public_base_url` when set, else the page origin, with no override input; the four configs are exact template strings carrying only the `fmk_<your-virtual-key>` placeholder, and Copy copies that exact string. |
| Empty Logs default | Logs page | With zero events the screen shows `No events yet`, the three filter inputs and no table head; nothing seeds or backfills events. |

### Language notes

- "Source" of an event is the SERVER cell value and the Server filter bucket; it is the upstream server when one served the call, otherwise the virtual MCP, otherwise `Union` or `Gateway`.
- "Requests today" means authenticated gateway requests (`initialize`, `tools/list`, `tools/call`) in the current UTC calendar day — not lifecycle events, not rejected 401s.
- "Masked key" is `fmk_` + 12 bullets + the first 4 characters of `display_id` (the same `keyMask` helper the Virtual Keys table uses), never the whole key.
- "Today" is the UTC calendar day for both the Logs list window and the Dashboard request counts (assumption recorded in `plan.md`).
- "Server filter" is the Logs axis that filters every source kind (MCP server, virtual MCP, union, gateway) even though its label reads `Server`.
- "Empty" means no events exist at all; "no match" means events exist but the active filters match none. The first shows `No events yet`, the second `No events match these filters`.
- "Source snapshot" is the key label captured on the event row, distinct from the live `virtual_keys` row; the log never joins back to read a live name.

## Accounts (2027-01-01)

| Domain concept | Owner | Invariant |
|---|---|---|
| Account | `fmcp-store` (`AccountsRepo`, table `mcp_server_accounts`) | An account belongs to exactly one MCP server row and holds one credential set for an auth-bearing server (`api_key`, `oauth2_code`, `oauth2_client_credentials`, or stdio env). A server row owns 1..N accounts; a no-auth server owns exactly one primary account and rejects additional accounts. Legacy duplicate server rows stay separate and are never auto-merged. |
| Primary account | `fmcp-store` (`mcp_server_accounts.is_primary`) | Every server has exactly one primary account, created in the same transaction as the server row and never deleted while the server exists. Legacy grants, VMCP rules and OAuth rows migrate to the server's primary account. |
| Account handle | `fmcp-store` (`AccountsRepo`, derived from the account id) | A short immutable `[a-z0-9]` token unique per server, generated from the account id at insert and never editable; the admin-facing display `name` is required, and `email`/identity metadata is optional. The handle appears in canonical exposed tool names. |
| Account credential | `fmcp-store` (sealed columns on `mcp_server_accounts`) | Credential-bearing fields (API key config, OAuth client/token payload, stdio env) are AES-256-GCM sealed with an account-bound context (`account_auth:{account_id}`, `account_env:{account_id}`), never returned by admin APIs or logs; only `has_*` summaries and key names are exposed. |
| Per-account OAuth health | `fmcp-server` account view + `fmcp-mcp` supervisor state | OAuth health is per account: `Connected`, `NeedsReauth` or `Unavailable`. One account's refresh failure never marks another account or the server as `NeedsReauth`; the server aggregate reports degraded when any account is not connected. |
| Canonical exposed tool name | `fmcp-core` (`visible_tools`, A2 hybrid contract) | Direct single-account server: `__<server>__<tool>`. Direct multi-account server: `__<server>__<account>__<tool>`. Virtual MCP: `__<vmcp>__<server>__<tool>` plus the account segment when the server is multi-account. Names depend on server state (1 vs N accounts), never on the key's grant set or attach order. Target length ≤ 64 characters, hard limit 128; over-budget names are deterministically truncated with a short hash suffix. |
| Hidden legacy alias | `fmcp-core` + `fmcp-mcp` inbound handler | Legacy `__<server>__<tool>` and `__<vmcp>__<tool>` names are accepted on `tools/call` only and routed to the primary account or first attached server; they never appear in `tools/list` and never collide with a canonical listed name. |
| Account-scoped VMCP rule | `fmcp-store` (`virtual_mcp_tools.account_id`) + `VirtualRepo` | A VMCP rule targets one account; the server is derived from the account. A VMCP may attach several accounts of the same server, each with its own include/exclude rules; legacy server rule rows map to the server's primary account. |
| Account-scoped key grant | `fmcp-store` (`virtual_key_grants.account_id`) + `VirtualRepo` | Every grant row carries an explicit account id and per-account tool patterns; a VMCP-target grant narrows both account and tool inside the VMCP. A multi-account server selected without an account is rejected (`validation_error`); a single-account server uses its primary account implicitly. Accounts added later require an explicit grant. |
| Account addressing | `fmcp-server` (`mount.rs`) | Accounts have no public endpoint or nested path of their own; they are addressed only through their server slug (`/mcp/<server>`) or a virtual MCP slug (`/mcp/<vmcp>`) and selected by the canonical exposed tool name. `endpoint_slugs` stays the single slug authority. |
| Account identity on events | `fmcp-store` (`events.account_id`, `events.account_label`) | Gateway tool-call rows snapshot the selected account id and its display label at emit time; lifecycle rows carry null. The snapshot survives account rename or delete. |

### Language notes

- "Account" always means a credential identity under one MCP server row, not an admin user and not a virtual key.
- "Single-account server" is a server whose row currently owns one account; "multi-account server" owns two or more. The distinction is server state, not a stored flag, so adding a second account changes the canonical direct and VMCP names for that server while legacy unqualified names stay callable as hidden aliases.
- "Primary account" is the migration and legacy-alias target, not a privileged credential: every account is reachable directly and through a virtual MCP when granted.
- "Hidden alias" means accepted on `tools/call` and absent from `tools/list`; an alias never shadows a canonical name.
- "Handle" is immutable and derived from the account id; "name" is the admin-entered label shown in UI and event snapshots.
