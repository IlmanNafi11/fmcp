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
- API-level drives (the smoke) cover the same endpoints the SPA calls;
  the UI contract itself is driven by the component suite:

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
