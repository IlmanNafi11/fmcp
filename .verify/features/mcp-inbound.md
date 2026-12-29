# Feature: MCP inbound endpoint

What key holders connect their MCP client to: the union endpoint
`/mcp` (+ legacy `/mcp/sse`), per-slug `/mcp/<vmcp-slug>`, authenticated
by the virtual key, filtered by grants and VMCP rules.

## Sub-features

- Bearer / `x-api-key` auth; every failure is 401 `invalid_api_key`.
- Union view: granted servers plus granted VMCP views (VMCP wins on a
  duplicate exposed name).
- Per-slug view (`/mcp/<slug>`): the slug is resolved through the shared
  `endpoint_slugs` registry, so a slug names exactly one target — an MCP
  server or a virtual MCP. A server slug keeps only that server's direct
  tools; a VMCP slug keeps only that VMCP's rules, namespaced
  `__<slug>__<tool>`. An unknown slug and a slug the key has no grant for
  both answer the same generic `403` (the endpoint never reveals which
  slugs exist). `sse` and `messages` are reserved and cannot be claimed.
- `tools/list` cached; `tools/call`; errors as JSON-RPC (`-32601` for a
  hidden tool, no internal detail).
- VMCP rules narrow: an exclude cannot be undone by a key grant.
- STDIO / SSE transports on the same mount.

## How to get to it (user POV)

Any MCP client pointed at `http://<host>:<port>/mcp` with header
`Authorization: Bearer fmk_…` (or `fmcp stdio` bridging a STDIO client).

## Driving it with the harness

`bash .verify/drive/api.sh` (uses `lib/mcp_rpc.mjs`):

- union `tools/list` = exactly the granted tool; no ungranted name;
- granted `tools/call` echoes `ping`;
- hidden name → `-32601`;
- VMCP `preview-tools` equals the per-slug wire view, namespaced
  `__writing__echo`;
- a server's `/mcp/<server-slug>` serves only that server's direct tools,
  and an ungranted key gets the same `403` as an unknown slug;
- revoked key → 401 on `/mcp`.

## Gotchas
- Known product gap (2026-12-23): creating a **server** whose slug is
  reserved (`sse`, `messages`) is refused, but the store's `Storage`
  error surfaces as `500` instead of the contracted `400
  validation_error` (`contracts.md` §6, §10). Virtual MCP creation
  validates the reserved slug before the store and answers `400`. The
  drive asserts server refusal, not the status.
- A fresh install has zero servers: `/mcp` and `/mcp/<slug>` are only
  reachable after a drive creates its own targets (`api.sh` and
  `keys-and-mcp.mjs` both create their own).

- Handshake order matters: `initialize` → read `mcp-session-id` →
  `notifications/initialized` → request with the session header.
- Responses arrive as SSE `data:` lines even for single results; parse
  them, do not read the raw body as JSON.
- `Accept` must include both `application/json` and `text/event-stream`.
- Upstream discovery is asynchronous right after server creation; poll
  `tools/list` (bounded) instead of asserting immediately.
