# Quality attributes for admin auth changes

| Scenario | Stimulus | Expected response | Measure |
|---|---|---|---|
| Google sign-in latency | Admin clicks Google button and completes consent | Login completes and redirects to `/workspace` + next | p95 server-side callback processing < 1 s excluding Google's own latency; both Google HTTP calls capped at 10 s total |
| No account enumeration | Attacker requests reset for unknown email | Same HTTP status, body, and visible UI as a known email | Response status 202 and body `{"status":"accepted"}` identical in test for known/unknown/mailer-failure; no timing branch that skips hashing/inserting for known |
| Reset token strength | Attacker brute-forces confirm endpoint | Every invalid token returns the same `reset_token_invalid` and is throttled | Token = 32 random bytes base64url (256 bits); invalid attempts bounded by `LoginThrottle`-style per-IP/email limit; constant response body |
| Reset link safety | Link is used twice or after 30 minutes | Second use rejected; UI returns to email step with notice | Handler test: consume succeeds once, replay returns `reset_token_invalid`; expiry boundary test at 30 min ± 1 s |
| Password reset revokes access | Admin resets password while another browser has a session | Old session cookie is rejected by `/api/me` on next request | Handler test: reset deletes all sessions for the admin; `GET /api/me` with old cookie returns 401 |
| UI matches design | Reviewer compares `/login` and `/reset-password/*` against Straye artboards | Same layout tokens, copy, toggles, chip, countdown; no layout shift on error | Visual check at 1440×900 and 390×844 against `design-project/docs/design/specs/login.md`, `reset-password.md`, `mobile.md`; reserved helper line prevents shift |
| Accessibility | Keyboard/screen-reader user | All controls reachable, labels bound, errors announced, toggles have `aria-pressed` + per-field names, counts announced once | axe/WCAG 2.2 AA check; contrast pairs from the specs (≥ 4.5:1 text, ≥ 3:1 icons) |
| Mail provider outage | Resend returns 5xx or times out | Request still answers 202 accepted; error logged without secrets; user can retry after cooldown or contact operator | Sender timeout 10 s, failure logged, response unchanged; test with fake failing sender |
| Google misconfiguration | Missing client id/secret/public URL | Server starts; login page hides Google; password login works | `/api/auth/providers` returns `{"google":false}`; `GET /api/auth/google/start` returns 404 `google_not_configured` |
| Scope containment | Changing auth does not disturb other pages | Dashboard/servers/keys/logs endpoints and sessions still work | Existing admin handler tests and `cargo test --workspace` stay green; `sh scripts/check-arch.sh` passes |
