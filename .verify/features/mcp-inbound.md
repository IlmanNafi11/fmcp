# Feature: MCP inbound endpoint

What key holders connect their MCP client to: the union endpoint
`/mcp` (+ legacy `/mcp/sse`), per-slug `/mcp/<vmcp-slug>`, authenticated
by the virtual key, filtered by grants and VMCP rules.

## Sub-features

- Bearer / `x-api-key` auth; every failure is 401 `invalid_api_key`.
- Union view: granted servers plus granted VMCP views (VMCP wins on a
  duplicate exposed name).
- Per-slug view: only that VMCP's rules, namespaced `__<slug>__<tool>`.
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
- revoked key → 401 on `/mcp`.

## Gotchas

- Handshake order matters: `initialize` → read `mcp-session-id` →
  `notifications/initialized` → request with the session header.
- Responses arrive as SSE `data:` lines even for single results; parse
  them, do not read the raw body as JSON.
- `Accept` must include both `application/json` and `text/event-stream`.
- Upstream discovery is asynchronous right after server creation; poll
  `tools/list` (bounded) instead of asserting immediately.
