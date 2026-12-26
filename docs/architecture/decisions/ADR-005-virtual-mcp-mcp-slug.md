# 5. Serve virtual MCP endpoints under `/mcp/<slug>`

- Status: accepted
- Date: 2026-12-24
- Deciders: @IlmanNafi11 (project owner)
- Related: [ADR-003](ADR-003-unified-slug-registry.md), [contracts.md](../contracts.md) §10, §12–15, [constraints.md](../constraints.md) → Resolved questions (owner, 2026-12-24)

## Context

The Straye Virtual MCP spec (`design-project/docs/design/specs/virtual-mcp.md`) draws every row's Endpoint cell as `https://beta-fmcp.acitya.tech/virtual/<slug>` and lists "the endpoint host is `/virtual/<slug>`, not `/mcp/<slug>`" under "Must not change". The issue "Mekanisme baseurl" specifies `https://[public_base_url]/mcp` for the union and `https://[public_base_url]/mcp/[slug]` for a single MCP server or virtual MCP, with `https://[public_base_url]/mcp/design` given as the virtual MCP example. ADR-003 already made `endpoint_slugs` a single registry for both target kinds resolved by `/mcp/{slug}`, and the current `mount.rs` serves `/mcp/{slug}` from that registry. The SPA's `VirtualMcp` page currently prints only the bare slug, not a URL.

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| `/mcp/<slug>` for both targets (chosen) | One route and one registry serve servers and virtual MCPs; the console prints `<public_base_url>/mcp/<slug>` for both; `/virtual/<slug>` is not mounted | No server change beyond the UI; ADR-003 stays intact | Differs from the drawn Straye mock URL, so the spec's endpoint text and "Must not change" line must be recorded as overridden | Yes; an alias route could be added later if a real consumer appears |
| Keep `/virtual/<slug>` for virtual MCPs | Servers stay on `/mcp/<slug>`, virtual MCPs get a second prefix and a second resolver/route | New route, a second path builder, a second slug lookup path; contradicts ADR-003's single registry decision and the issue's explicit URL example | Two public path shapes to document and test; clients must know the target kind to pick a URL; existing `/mcp/<vmcp-slug>` consumers break | Medium; removing a mounted route breaks any client already using it |
| Serve both as aliases | Mount `/virtual/<slug>` as an alias of `/mcp/<slug>` for virtual MCPs | Two routes mapping one target; more route/middleware surface | Ambiguous "what is my endpoint URL?" in the console and docs; alias must be maintained forever | Yes for the alias, but clients may adopt it |

## Decision

Both MCP servers and virtual MCPs are reachable at `<public_base_url>/mcp/<slug>`, resolved through the existing `endpoint_slugs` registry; `<public_base_url>/mcp` remains the union endpoint. The Virtual MCP page prints and copies `<public_base_url>/mcp/<slug>` (derived from `public_base_url` or `resolveBaseUrl`), never `/virtual/<slug>`. Object names (`VirtualMcpView`, `virtual_mcps` table, `virtual_mcp_tools`) stay unchanged; only the public URL shape follows the issue. The Straye spec's `/virtual/<slug>` text is recorded in [constraints.md](../constraints.md) as an overridden deviation rather than edited in the design file.

## Consequences

- Easier: one public URL shape, one registry, one slug conflict rule; the issue's examples (`/mcp`, `/mcp/canva`, `/mcp/design`) are all valid and the console's existing Base URL pattern for servers is reused unchanged.
- Harder: the Straye Virtual MCP spec and artboards now disagree with the running product on the endpoint cell text; a reviewer must read constraints.md → Resolved questions (owner, 2026-12-24) to know which wins. Any doc or client snippet that copied `/virtual/<slug>` from the mock must be fixed in the same change.
- Forbidden: mounting `/virtual/<slug>` as a second public prefix; building the VMCP URL from a different origin setting than `public_base_url`; resolving `/mcp/<slug>` by target-specific tables outside `endpoint_slugs`.
- Check: route test asserts a granted VMCP is reachable at `/mcp/{vmcp.slug}` and that `/virtual/{vmcp.slug}` is not served (404 from the SPA/API router); UI test asserts the row and View strip show `https://<public_base_url>/mcp/<slug>` and never `/virtual/`; `grep -rn "/virtual/" ui/src` returns nothing after the page rewrite (see `plan.md`).

## Rejected options

- **Keep `/virtual/<slug>`**: contradicts the issue's explicit base URL examples and ADR-003's single registry, and adds a second public route to maintain and test.
- **Alias both prefixes**: doubles the URL contract forever and leaves the console unable to state one canonical endpoint.
- **Editing the Straye spec in place**: the issue places Straye/design-project out of scope; the override is recorded in the architecture constraints instead.
