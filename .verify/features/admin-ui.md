# Admin UI (embedded SPA)

## Sub-features
- Served by the binary itself (`--features embed-ui`): `GET /` → 303
  `/workspace`, `/workspace/*` → asset or SPA fallback; API 404s stay
  JSON (`not_found` fallback never swallowed).
- Pages: Login, Reset Password, Dashboard (landing), Servers (incl.
  AuthorizeDialog), Virtual Keys, Virtual MCP, Logs.
- Component tests: bun `.tsx` suites under `ui/src/pages/`
  (`*.test.tsx`, plus `ui/src/components/*.test.tsx`) drive real
  components by `data-testid`; `npm run test:components` runs them.

## How to get to it (user POV)
- Browser at `http://127.0.0.1:8080` (or the deployment origin): login →
  `/workspace/servers` etc.

## Driving it with the harness
- Real browser drives on a live instance (`.verify/lib/smoke.sh`; the
  redirect-policy run is `.verify/helpers/smoke.sh`): `drive/auth.mjs`
  (login, reset pages, guarded routes), `drive/servers.mjs` (Servers
  page, dialogs, disconnect), `drive/servers-geometry.mjs` (layout
  measurements, Catalogs/Create dialogs, 390px cards),
  `drive/keys-and-mcp.mjs` (Virtual Keys page + grants),
  `drive/virtual-mcp.mjs` / `drive/virtual-mcp-geometry.mjs` (Virtual
  MCP page, View dialog, breakpoints), `drive/dashboard.mjs` (Dashboard
  on a fresh install: stat cards, Connect blocks, Copy),
  `drive/logs.mjs` (Logs page, filters, polling) and
  `drive/logs-dashboard-geometry.mjs` (both pages at 1440×900 and
  390×844).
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
- Login flow in a real browser needs a non-Secure cookie over loopback
  http; the helper config sets `cookie_secure=false` explicitly, and the
  feature-map config leaves `public_base_url` unset.
