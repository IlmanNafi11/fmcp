# 3. Resolve public MCP endpoints through one slug registry

- Status: accepted
- Date: 2026-12-23
- Deciders: @IlmanNafi11 (project owner)
- Related: [contracts.md](../contracts.md) §10–11, [data.md](../data.md), [domain.md](../domain.md), [diagrams/flow-mcp-endpoint.svg](../diagrams/flow-mcp-endpoint.svg)

## Context

The public gateway must expose two URL shapes: `<public_base_url>/mcp` for the union of every MCP server and virtual MCP granted to the calling virtual key, and `<public_base_url>/mcp/<slug>` for exactly one MCP server or virtual MCP with that slug. Today `crates/fmcp-server/src/handlers/mount.rs` resolves `/mcp/{slug}` only through `VirtualRepo::get_vmcp_by_slug`; an MCP server slug is never matched, and `ResolvedScope::Slug` filters to VMCP tools only (`crates/fmcp-mcp/src/inbound/handler.rs:502`). Slugs are unique only inside each table (`idx_mcp_servers_slug_unique`, `idx_virtual_mcps_slug_unique`), so a server and a virtual MCP can share a slug. The Straye Servers spec already prints `<public_base_url>/mcp/<slug>` as every server row's Base URL, and the owner requires one namespace where duplicates are forbidden (answer 2026-12-23). Legacy SSE routes already occupy `/mcp/sse` and `/mcp/messages`.

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| One `endpoint_slugs` registry (chosen) | New table `(slug PK, target_kind, target_id)`, written transactionally by both repos; middleware looks up the registry, branches to server or VMCP scope; reserved slugs `sse`/`messages` | ~1 day; one migration + two repo write paths + middleware branch | Cross-table collisions present in existing databases need a rename before both resolve; must keep server-level grant semantics clear | Yes; slug columns stay in place, dropping the table returns to the old resolver |
| Resolve VMCP then server on collision | Keep store as-is; `mount.rs` tries VMCP, falls back to server | ~0.5 day; no schema | Server slug silently shadowed by a VMCP; can only repair by UI hint; no single answer for "who owns `design`" | Yes |
| Path-prefixed namespaces (`/mcp/servers/<slug>`, `/mcp/vmcp/<slug>`) | Separate routes per target kind | ~0.5 day; no schema | Breaks the Straye Base URL format `<public_base_url>/mcp/<slug>` shown in the spec and the issue | Yes |

## Decision

Add an `endpoint_slugs` table as the single authority for `/mcp/{slug}` ownership and uniqueness across `mcp_servers` and `virtual_mcps` (migration `0013`). Creating or renaming either target claims/releases its slug in the same SQLite transaction as the row write; collisions on either side return `409 slug_taken`; `sse` and `messages` are rejected (`400 validation_error`). `mount.rs::slug_middleware` resolves the slug through the registry, then requires a direct `GrantTarget::Server(id)` grant for a server target or `GrantTarget::Vmcp(id)` grant for a virtual MCP target; `ResolvedScope::Slug` carries the target kind so `/mcp/{server-slug}` filters to that server's direct tools while `/mcp/{vmcp-slug}` keeps VMCP-composed tools. `/mcp` union routing is unchanged. Unknown slug and ungranted slug both return the same `403 forbidden`. Legacy SSE endpoints stay mounted; the same middleware and registry serve them (`/mcp/{slug}/sse`, `/mcp/{slug}/messages`). All three upstream transports (Streamable HTTP, SSE, STDIO) stay proxied the same way behind the endpoint.

## Consequences

- Easier: one namespace and one lookup authority; the UI Base URL from `ServerView.base_url` is guaranteed routable; the same middleware serves streamable and legacy SSE; a slug is a single reusable word tied to a live target.
- Harder: both repos now participate in slug writes in one transaction (insert/update/delete/rename paths for servers and virtual MCPs), and the existing `update_by_slug` route must resolve through the registry. Existing databases can contain a server/VMCP slug collision or a reserved slug: migration backfills servers first and registers only non-colliding VMCPs, and such rows stay unreachable by slug until renamed — the upgrade query lists them.
- Forbidden: resolving `/mcp/{slug}` by querying `virtual_mcps` alone; letting one table's slug shadow the other; changing the public URL shape away from `/mcp/{slug}` — `public_base_url` never enters the routing decision.
- Check: route tests create an MCP server and a virtual MCP, then assert `/mcp/{server-slug}` lists only that server's tools (HTTP, SSE and STDIO upstreams), `/mcp/{vmcp-slug}` lists only the VMCP's tools, a duplicate slug returns `409 slug_taken`, a reserved slug returns `400 validation_error`, and a key without the grant gets the same `403 forbidden` as an unknown slug (see `plan.md`).

## Rejected options

- **VMCP-then-server fallback**: hidden shadowing and no single ownership authority; rejected because the owner requires slugs to be unique across both kinds.
- **Path-prefixed namespaces**: breaks the Straye Base URL shape and every client config snippet that already prints `/mcp/<slug>`.
- **Only documenting the collision**: leaves `/mcp/<slug>` ambiguous and the Servers Base URL column lying for colliding rows.
