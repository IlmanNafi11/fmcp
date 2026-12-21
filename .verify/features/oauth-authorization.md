# OAuth authorization (code + PKCE, redirect-policy fallback)

## Sub-features
- Begin flow (`POST /api/mcp-servers/:id/oauth/authorize`) →
  `{ authorize_url }`; DCR-issues a client when none is stored.
- Redirect-policy fallback (the fix this map verifies): providers such as
  Canva accept any URI at registration then refuse non-loopback redirects
  at authorize with 400. FMCP registers the deployment callback AND
  `http://127.0.0.1/api/oauth/callback` (RFC 8252 §7.3, portless), probes
  the provider authorize endpoint, and uses whichever is accepted.
- Legacy repair: a stored public-only client (pre-fix rows) is refused on
  both; FMCP re-registers and replaces it (public clients only).
- Browser callback (`GET /api/oauth/callback`) and paste fallback
  (`POST /api/oauth/complete` {url}) — same completion path.
- UI: AuthorizeDialog (`servers-authorize-open`,
  `servers-authorize-paste-url`, `servers-authorize-loopback-hint`).

## How to get to it (user POV)
- Servers page → row menu → **Authorize** on an `oauth2_code` server →
  "Open sign-in page" → sign in → the tab may land on an unreachable
  `127.0.0.1` URL → copy it → paste → Complete.

## Driving it with the harness
The smoke drives the whole journey against the mock provider (loopback
redirects only; public → 400, unregistered loopback → 500):

```bash
source .verify/run/env
# 1. begin: assert loopback redirect_uri present
curl -b jar -X POST "$BASE/api/mcp-servers/$ID/oauth/authorize"
# 2. consent as the browser would (follow authorize_url; mock 302s with
#    code+state onto http://127.0.0.1/api/oauth/callback)
# 3. paste completion (URL the address bar would show)
curl -b jar -d '{"url":"http://127.0.0.1/api/oauth/callback?code=mock-code-1&state=<STATE>"}' \
  "$BASE/api/oauth/complete"
# 4. side effects: mock token log carries the same redirect_uri; row → connected
```

## Gotchas
- The probe treats ONLY 400 as refusal (401/403 = bot challenge = no
  verdict) — a drive that stubs the provider must reproduce exactly that.
- Completion requires the flow initiator's session; pasting from another
  admin is a generic 400 (never leaks flow existence).
- The authorize URL carries state + PKCE challenge; never log it (the
  harness keeps it in evidence files only).
- On a REAL hosted deployment (no listener on 127.0.0.1) the loopback
  sign-in tab always fails to load — that is the designed UX, the dialog
  explains it and completion rides the paste field.
