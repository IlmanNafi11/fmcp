# Feature: Servers

The upstream MCP registry ("Servers" page): add/edit/delete servers,
connect them, see their tools and status, authorize OAuth, disconnect
an account.

## Sub-features

- Add a server by hand (STDIO, Streamable HTTP, SSE) or from the catalog.
- Status per server: disabled / connecting / connected (n tools) /
  reconnecting / needs_reauth / failed (`ServerStatus` in
  `crates/fmcp-mcp/src/types.rs`).
- Tools dialog (the cached snapshot from `GET /api/mcp-servers/{id}/tools`;
  the view carries a `stale` flag and the dialog labels a cached snapshot
  "stale (served from cache)").
- Test connection, enable/disable toggle, edit, delete.
- **Disconnect account**: drops the stored credential (OAuth token or
  API key value) locally, keeps headers and OAuth client, reconnects so
  the server parks in `needs_reauth`.
- Authorize (OAuth2 code) — calls `POST …/oauth/authorize` and opens the
  in-page AuthorizeDialog, which offers an "Open sign-in page" link
  (`target=_blank`) plus a paste-URL fallback; nothing navigates this tab
  automatically. The provider round trip itself is driven by the
  redirect-policy smoke against the mock provider, see
  `oauth-authorization.md`.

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

REST side effects are also asserted by `drive/api.sh`, and the page's
geometry, the Catalogs/Create dialogs and the 390px layout by
`bun .verify/drive/servers-geometry.mjs` (evidence
`.verify/evidence/servers/1*.png`).

## Gotchas

- Status is asynchronous: wait for the row text to contain
  `connected`, never a fixed sleep.
- Radix menus/dialogs animate; a click can land on a closing overlay.
  `clickTestId` waits until the element is the hit target for ~300 ms.
  After Escape, wait for both the menu and the dialog to unmount.
- A leftover `ui-echo` from a failed run is deleted at drive start.
- A fresh install registers **no servers**: the catalog is a picker, and
  boot seeding was removed. The smoke fixture adds its own rows over the
  API.
- Onboarding a catalog entry needs real provider credentials, so the
  harness drives the picker (list, search, prefill, no write) and the
  manual form, not a live provider.
- Transport is the segmented radiogroup, not a Select menu:
  `clickTestId("server-form-transport-stdio")`, never `selectOption`.
- Measure geometry only after `getAnimations().finished`: Radix enters
  with a zoom-in, and a mid-animation read of the 212px row menu returns
  199px.
- Authorize needs a provider round trip: not driven here (see
  `.verify/README.md` Known limits).
