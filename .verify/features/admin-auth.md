# Admin auth (login/session)

## Sub-features
- Email+password login → `fmcp_session` HttpOnly cookie (`POST /api/login`).
- Identity echo (`GET /api/me`): email, whether `public_base_url` is set.
- Logout (`POST /api/logout`).
- Admin creation out-of-band: `fmcp admin create --email … --password-stdin`.
- Login throttling (per-IP+email exponential backoff) and the Host/Origin
  guard that fronts every `/api` route.

## How to get to it (user POV)
- Fresh deployment → `GET /` redirects to `/workspace` → the SPA shows the
  login form (`login-email-input`, `login-password-input`).
- CLI: `fmcp admin create` seeds the first admin.

## Driving it with the harness
`launch.sh` creates the admin (`verify-admin@fmcp.test` /
`verify-pass-horse`) against the instance data dir. Drive:

```bash
source .verify/run/env
curl -H 'Host: fmcp-verify.example.com' -c .verify/run/cookies.txt \
  -d '{"email":"verify-admin@fmcp.test","password":"verify-pass-horse"}' \
  "$BASE/api/login"                     # 200, Set-Cookie
curl -H 'Host: fmcp-verify.example.com' -b .verify/run/cookies.txt "$BASE/api/me"
```

Assertions: login 200 + cookie; `/api/me` echoes the email; wrong host →
403 before auth; no cookie → 401.

## Gotchas
- The Host guard skips `/health` — probing with `/health` proves nothing
  about the guard; use `/api/catalog`.
- `cookie_secure` derives from `public_base_url`: any non-loopback origin
  marks the cookie Secure, and curl then drops it over plain HTTP. The
  harness config sets `cookie_secure = false` explicitly.
- `fmcp admin create` loads `./fmcp.toml` (none in the repo) plus
  `FMCP_*` env — launch pins `FMCP_DATA_DIR` to the instance dir.
