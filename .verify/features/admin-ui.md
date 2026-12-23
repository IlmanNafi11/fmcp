# Admin UI (embedded SPA)

## Sub-features
- Served by the binary itself (`--features embed-ui`): `GET /` → 303
  `/workspace`, `/workspace/*` → asset or SPA fallback; API 404s stay
  JSON (`not_found` fallback never swallowed).
- Pages: Login, Servers (incl. AuthorizeDialog), Virtual Keys, Virtual
  MCP, Logs.
- Component harness: bun + happy-dom (`ui/src/components/dom-harness`),
  drives real components by `data-testid`.

## How to get to it (user POV)
- Browser at `http://127.0.0.1:8080` (or the deployment origin): login →
  `/workspace/servers` etc.

## Driving it with the harness
- Real browser drives on a live instance (`smoke.sh`): `drive/auth.mjs`
  (login, reset pages, guarded routes), `drive/servers.mjs` (Servers
  page, dialogs, disconnect), `drive/servers-geometry.mjs` (layout
  measurements, Catalogs/Create dialogs, 390px cards),
  `drive/keys-and-mcp.mjs` (Virtual Keys page + grants).
- Workspace drives navigate through the side nav (`layout-nav-*`), not
  direct URLs, so a broken guard or link shows up as a failure; auth
  pages are reached directly (`login-*` ids, reset routes).
- The component suite stays the contract check for states a drive does
  not reach:

```bash
cd ui && npm run test:components
```

- Component drives assert behavior a user sees: paste field +
  loopback hint (`servers-authorize-loopback-hint`) when the server
  authorizes with a loopback redirect, callback copy, error alerts.

## Gotchas
- Two UI suites: `npm test` (node --test, api/lib only) and
  `npm run test:components` (bun, .tsx) — run both; `verify.sh` does.
- The binary embeds `ui/dist` at COMPILE time: after changing UI source,
  rebuild (`cargo build -p fmcp --features embed-ui`) or the served app
  is stale; `launch.sh` does not force it (cargo rebuilds on fingerprint).
- Login flow in a real browser needs `cookie_secure=false` (loopback
  http) or a TLS origin — the harness config sets it explicitly.
