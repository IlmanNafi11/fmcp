# Admin auth (login/session)

## Sub-features
- Email+password login → `fmcp_session` HttpOnly cookie (`POST /api/login`).
- Identity echo (`GET /api/me`): email and `public_base_url` (normalized
  URL string, or `null` when unset/blank).
- Logout (`POST /api/logout`).
- Admin creation out-of-band: `fmcp admin create --email … --password-stdin`.
- Login throttling (per-`(client ip, lowercased email)` exponential
  backoff) and the Host/Origin guard that fronts every `/api` route.
- Google sign-in (opt-in): `GET /api/auth/providers` reports
  `{"google":bool}`; when true the login screen shows a link to
  `GET /api/auth/google/start?next=…`, which 302s to Google with PKCE
  and a state cookie. The callback only issues a normal session for a
  **verified** email that matches an existing admin (lowercased) and
  never creates one; every failure clears the state cookie and returns
  to `/workspace/login?auth_error=google`.
- Password reset by email: `POST /api/password-reset/request` answers
  `202 {"status":"accepted"}` identically for a known admin, an unknown
  address and a mailer failure (no enumeration). Mail goes to Resend
  behind the `ResetMailer` trait; without a key the request is still
  accepted and nothing is sent. The link is only built when
  `public_base_url` is non-blank
  (`<public_base_url>/workspace/reset-password/change?token=…`), works
  once and expires after 30 minutes.
  `POST /api/password-reset/confirm` sets the new password (≥ 12 chars,
  a digit, a symbol, not the old one), deletes every session for that
  admin and answers `200 {"status":"password_updated"}`; a used,
  expired or unknown token is `400 reset_token_invalid`. Both routes
  share the login throttler (`429 too_many_attempts`), keyed by
  `(ip, lowercased email)` for request and `(ip, "reset:" + sha256(token))`
  for confirm.

## How to get to it (user POV)
- Fresh deployment → `GET /` redirects to `/workspace` → the SPA shows the
  login form (`login-email-input`, `login-password-input`).
- CLI: `fmcp admin create` seeds the first admin.

Browser: `/workspace/login` shows the Straye artboard (backdrop GIF,
48px logo tile, 512px glass column, Google button only when providers
say true). The reset flow is reached unauthenticated at
`/workspace/reset-password`, `/workspace/reset-password/sent?email=…`
and `/workspace/reset-password/change?token=…`; the API client never
bounces those pages to login, so a stale token surfaces its own error.

Evidence for the redesign, the Google button and the three reset steps
(1440×900 and 390×844, measured geometry) is under
`.verify/evidence/auth/`.

## Driving it with the harness

`.verify/drive/auth.mjs` (runs first in `smoke.sh`, on the bare install):

```bash
VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE="$(cat target/verify-scratch/base)" \
  bun .verify/drive/auth.mjs
```

It asserts, at 1440×900: the reset page is reachable **without a
session** (the 401 bounce must not steal it); the login column is
512px, the logo tile and inputs 48px, radius 16, the backdrop image
applied, the title copy exact; the Google row is **absent** (the drive
checks the button is not rendered, without calling
`/api/auth/providers` directly); the eye toggle flips `type` to text
and `aria-pressed` true, and flips `type` back to password; a wrong
password shows `login-error` (`role="alert"`) and stays on the page;
the right one leaves `/login` and `/api/me` echoes the fixture email;
the reset email step posts and moves to the sent step, whose mono chip
echoes the address and whose resend is disabled reading `Resend in Ns`;
the change step's two eye toggles act independently, a mismatch and a
weak password are caught with their help copy and the layout stays
put, and a stale token returns to step 1 with the expired notice. Then
it repeats the login and reset-email screens at 390×844 (390px column,
24px gutters, no horizontal overflow). Evidence:
`.verify/evidence/auth/*.png`.

The Google-enabled path needs all three config values, so it is a
separate run, not part of the default smoke:

```bash
source .verify/lib/common.sh
bash .verify/lib/cleanup.sh
FMCP_GOOGLE_CLIENT_ID=test-client-id \
FMCP_GOOGLE_CLIENT_SECRET=test-client-secret \
FMCP_PUBLIC_BASE_URL=http://127.0.0.1:8080 \
  bash .verify/lib/launch.sh
EXPECT_GOOGLE=1 VERIFY_CHROME=… VERIFY_PUPPETEER=… \
BASE="$(cat target/verify-scratch/base)" bun .verify/drive/auth.mjs
bash .verify/lib/cleanup.sh
```

`EXPECT_GOOGLE=1` asserts the row is present and its `href` starts with
`/api/auth/google/start`; without it the drive asserts the row is
absent. Neither run reaches Google: the start route 302s, and the
callback is covered by `cargo test -p fmcp-server --test auth_google_routes`
against a mock IdP.

API drive — the two harnesses differ. The feature-map fixture
(`.verify/lib/launch.sh`) seeds `verify-admin@example.invalid` /
`verify-password-1234` through `FMCP_ADMIN_EMAIL` / `FMCP_ADMIN_PASSWORD`
and is driven over loopback with no Host header (`drive/api.sh`). The
redirect-policy helper (`helpers/launch.sh`) creates
`verify-admin@fmcp.test` / `verify-pass-horse` through
`fmcp admin create --password-stdin` and sends
`Host: fmcp-verify.example.com` (allowlisted via `public_base_url`):

```bash
source .verify/run/env
curl -H 'Host: fmcp-verify.example.com' -c .verify/run/cookies.txt \
  -d '{"email":"verify-admin@fmcp.test","password":"verify-pass-horse"}' \
  "$BASE/api/login"                     # 200, Set-Cookie
curl -H 'Host: fmcp-verify.example.com' -b .verify/run/cookies.txt "$BASE/api/me"
```

Assertions in `drive/api.sh`: login 200 + cookie; wrong password 401;
`/api/me` echoes the email; no cookie → 401. The helper smoke asserts
login 200 and `/api/me` identity; neither drive asserts wrong-host 403
(the helper doctor covers the Host guard on `/api/catalog`).

### Console defects (`.verify/drive/console-defects.mjs`)

Runs last in `smoke.sh`, signed out first. It asserts the login-logo
finding from the console review: `auth-logo` is a 48px tile that holds an
`<svg>` with at least one `<rect>`, i.e. the same outlined mark the
sidebar brand draws — not a raster logo.

```bash
VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/console-defects.mjs
```

Evidence: `.verify/evidence/console-defects/10-login-logo.png`.

## Gotchas
- The login mark must be the same `<svg>` the sidebar brand renders; a
  passing screenshot with a different mark is not the assertion — the
  drive counts `rect` children and the 48px tile.
- The reset pages are public by design; if `ui/src/api/client.ts`'s
  `loginBounceUrl` stops exempting `/workspace/reset-password*`, the
  unauthenticated visitor is bounced to login and the drive's first
  check fails. That regression shipped once and was found by a browser
  run, not by the unit suite.
- The binary embeds `ui/dist` at COMPILE time. `scripts/verify.sh`
  rebuilds it before the smoke; a manual drive after editing UI source
  needs `(cd ui && npm run build) && cargo build -p fmcp --features embed-ui`
  or it drives stale screens (a `touch crates/fmcp-server/src/embed.rs`
  forces rust-embed to re-read `dist`).
- Backdrop images live at `ui/src/assets/` and the stylesheet at
  `ui/src/styles/auth.css`, so the CSS references them as
  `url("../assets/…")`. A `./assets/…` path builds fine and silently
  emits a 404 URL; the drive catches it by asserting the computed
  `background-image`.
- The Host guard skips `/health` — probing with `/health` proves nothing
  about the guard; use `/api/catalog`.
- `cookie_secure` derives from `public_base_url`: any non-loopback origin
  marks the cookie Secure, and curl then drops it over plain HTTP. The
  redirect-policy helper config sets `cookie_secure = false` explicitly;
  the feature-map launch sets neither `cookie_secure` nor
  `public_base_url`, so cookie_secure stays at its secure-by-default
  value there (the browser drive runs on loopback http).
- `fmcp admin create` loads `./fmcp.toml` (none in the repo) plus
  `FMCP_*` env — launch pins `FMCP_DATA_DIR` to the instance dir.
- Google sign-in needs all three of `FMCP_GOOGLE_CLIENT_ID`,
  `FMCP_GOOGLE_CLIENT_SECRET` and `FMCP_PUBLIC_BASE_URL`; with any one
  missing `/api/auth/providers` answers `{"google":false}` and the
  button is hidden (the harness instance therefore has no Google row
  unless you export all three before `launch.sh`).
