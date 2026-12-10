# Manual Acceptance — V1 (spec success criteria 1–2)

Automated proof lives in `crates/fmcp/tests/acceptance_v1.rs`
(`acceptance_v1_union_and_per_slug_scope`): the real `fmcp serve` binary,
two in-process echo mock upstreams, a virtual key granted to one server
plus a VMCP include subset, raw JSON-RPC over Streamable HTTP. This file
is the human checklist against a real upstream (GitHub) and a real client
(Claude Code).

## Prerequisites

- `fmcp serve` running (config with your listen address, admin created).
- Admin login in the UI or via `POST /api/login` (session cookie).
- GitHub MCP upstream reachable (catalog entry or custom server row).

## Steps

1. Register the GitHub upstream (catalog onboarding or custom REST row),
   confirm status `connected` and its tools appear in the server detail.
2. Create a virtual key (Admin → Virtual Keys → New). Copy the `fmk_…`
   token — it is shown **once**, in the create response only.
3. Grant the key exactly the GitHub server (mode `all`), save.
4. (Optional) Create a VMCP (e.g. `writing`) with an include subset of
   GitHub tools, grant the key that VMCP, and verify
   `GET /api/virtual-mcp/:id/preview-tools` matches what step 6 lists.
5. Connect Claude Code over Streamable HTTP with the key:

   ```bash
   claude mcp add --transport http fmcp http://<host>:<port>/mcp \
     --header "Authorization: Bearer fmk_…"
   ```

   For a VMCP-scoped endpoint, use `http://<host>:<port>/mcp/<vmcp-slug>`
   instead of `/mcp`.

6. In Claude Code, list tools: expected — **exactly** the granted tools,
   named `__<server-slug>__<tool>` (union) or `__<vmcp-slug>__<tool>`
   (per-slug). No other upstream's tools are visible.
7. Call a granted tool: expected — succeeds with the upstream result.
8. Call a tool from a non-granted upstream (by its exposed name):
   expected — JSON-RPC error `-32601` (method not found), no internal
   detail in the message.
9. Revoke the key in the UI, retry step 6/7: expected — `401`
   `invalid_api_key` with the identical body for revoked, expired,
   malformed, and unknown tokens.

## How to check logs

- Server logs: `serve` stderr (`tracing` lines; upstream error detail is
  logged server-side only — clients see fixed category messages).
- Admin UI Logs/Health page (plan 04): server status and recent events.
- `GET /api/mcp-servers/:id` → status reflects
  connected/reconnecting/needs_reauth/failed/disabled.
