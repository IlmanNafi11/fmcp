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
