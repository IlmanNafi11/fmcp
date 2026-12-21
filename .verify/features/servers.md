# Feature: Servers

The upstream MCP registry ("Servers" page): add/edit/delete servers,
connect them, see their tools and status, authorize OAuth, disconnect
an account.

## Sub-features

- Add a server by hand (STDIO, Streamable HTTP, SSE) or from the catalog.
- Status per server: disabled / connecting / connected (n tools) /
  reconnecting / needs_reauth / failed.
- Tools dialog (live snapshot from the upstream).
- Test connection, enable/disable toggle, edit, delete.
- **Disconnect account**: drops the stored credential (OAuth token or
  API key value) locally, keeps headers and OAuth client, reconnects so
  the server parks in `needs_reauth`.
- Authorize (OAuth2 code) — opens the provider URL.

## How to get to it (user POV)

Sign in at `/workspace/login`, side nav "Servers" (`/workspace/servers`).
Row menu: the "…" button (`server-actions-<id>`, accessible name
"Actions for <name>").

## Driving it with the harness

`bun .verify/drive/servers.mjs` (env `BASE`, `ECHO_BIN`,
`VERIFY_CHROME`, `VERIFY_PUPPETEER`), against a launched instance
seeded by `smoke.sh`:

1. Add server form (`servers-add`) → slug `ui-echo`, transport STDIO,
   command = the echo fixture binary → submit; the row reaches
   `connected`.
2. `server-tools` → the Tools dialog lists `echo`.
3. `Disc` server (api_key, seeded over the API): `server-disconnect` →
   confirm dialog (`server-disconnect-confirm`) → confirm; then
   `GET /api/mcp-servers` shows `has_api_key:false` and `X-Tenant`
   still stored.

REST side effects are also asserted by `drive/api.sh`.

## Gotchas

- Status is asynchronous: wait for the row text to contain
  `connected`, never a fixed sleep.
- Radix menus/dialogs animate; a click can land on a closing overlay.
  `clickTestId` waits until the element is the hit target for ~300 ms.
  After Escape, wait for both the menu and the dialog to unmount.
- A leftover `ui-echo` from a failed run is deleted at drive start.
- Catalog entries are seeded disabled; onboarding one requires real
  provider credentials, so the harness only drives the manual form and
  the catalog list itself.
- Authorize needs a provider round trip: not driven here (see
  `.verify/README.md` Known limits).
