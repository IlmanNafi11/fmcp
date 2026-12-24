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
