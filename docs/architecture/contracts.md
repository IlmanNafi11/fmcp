# Contracts: admin auth additions

All routes are on the existing axum admin router (`crates/fmcp-server/src/lib.rs`). Wire errors keep the existing shape `{"error":{"code","message"}}` (`crates/fmcp-server/src/api_error.rs`). Consumers are the FMCP React SPA (`ui/`) and the Google / Resend providers; no third-party API consumers exist. Existing operations (`POST /api/login`, `POST /api/logout`, `GET /api/me`) keep their shapes; this design is additive.

Consumers ignore unknown response fields; producers never reuse a field name with a new meaning. Adding a new `code` is breaking for a caller that switches exhaustively, so codes are additive and documented here.

## Existing contract constraints kept

- Session cookie: `fmcp_session=<id>`; HttpOnly, SameSite=Lax, Path=/, Max-Age = `session_ttl`, Secure per `cookie_secure` (`crates/fmcp-server/src/handlers/admin.rs`).
- `GET /api/me` → `{ "email": "...", "public_base_url": "..." | null }` unchanged.
- Login rate limiter `LoginThrottle` keyed by `(client ip, email)` unchanged; reset-request and reset-confirm reuse a throttle with the same public 429 body.
- Admin routes pass the existing Host/Origin guard; new unauthenticated auth routes sit beside `/api/login` inside that guard.

## Operations

### 1. `GET /api/auth/providers`

- **Intent:** the login page decides whether the Google button is shown.
- **Input:** none (unauthenticated).
- **Output:** `200 { "google": true | false }`; `google` is true iff Google client id, client secret and `public_base_url` are configured.
- **Failures:** `500 config_error` only when configuration parsing failed at boot (server should not start); caller shows the password form only.
- **Idempotency:** safe GET. **Timeout/retry:** local, < 10 ms; SPA may cache for the page lifetime.
- **Volume:** one call per login page view.

Example response: `{"google":true}`

### 2. `GET /api/auth/google/start`

- **Intent:** begin Google sign-in from the login page, preserving the `?next=` path.
- **Input:** query `next` optional, same-app path; sanitized with the server-side equivalent of `safeNextTarget` (same-app absolute path only, `/login` normalizes to `/`, default `/`). A `302` to Google.
- **Output:** `302` with `Location: https://accounts.google.com/o/oauth2/v2/auth?...` carrying `client_id`, `redirect_uri=<public_base_url>/api/auth/google/callback`, `response_type=code`, `scope=openid email`, `state`, `code_challenge` (S256), `code_challenge_method=S256`, `prompt=select_account`. Also sets `fmcp_google_state` cookie: `HttpOnly`, `SameSite=Lax`, `Path=/api/auth/google`, `Max-Age=600`, `Secure` per `cookie_secure`; value is `Crypto::encrypt_ctx({state, verifier, next, exp}, "google_oidc")` so it is tamper-evident and opaque.
- **Failures:** `404 not_found` `{code:"google_not_configured"}` when Google is disabled; caller hides the button (already from providers). `400 validation_error` never for `next` (invalid values fall back to `/`). Storage/crypto failure `500 internal_error`.
- **Idempotency:** safe to retry; each call overwrites the cookie and starts a new flow.
- **Timeout/retry:** < 50 ms, no external call. **Volume:** low; login attempts.

### 3. `GET /api/auth/google/callback`

- **Intent:** finish Google sign-in and issue the normal FMCP session.
- **Input:** query `code`, `state`, or `error` (Google denial); cookie `fmcp_google_state`.
- **Processing:** decrypt cookie; verify cookie `exp > now`, cookie `state == query state` in constant time; exchange `code` at `https://oauth2.googleapis.com/token` (`grant_type=authorization_code`, `code`, `client_id`, `client_secret`, `redirect_uri`, `code_verifier`) with a 10-second timeout and no redirects; require token response 200; call `https://openidconnect.googleapis.com/v1/userinfo` with `Authorization: Bearer <access_token>` over TLS; require `email` present and `email_verified == true` (boolean or the string "true" per Google claim); lowercase email; look up `admin_users` by email; if absent, fail. On success create session via existing `session::create` and set the normal `fmcp_session` cookie plus `Cache-Control: no-store`; clear the state cookie (`Max-Age=0`). Redirect `302` to `/workspace` + sanitized `next` (note: `next` was stored from `/api/auth/google/start`; the browser path is `${APP_BASENAME}${next}`; redirect target is `public_base_url`-relative path, never an external host).
- **Failure contract:** any failure (missing/invalid cookie, state mismatch, expired, Google `error`, token exchange failure, userinfo failure, unverified email, unknown admin) → clear state cookie and `302` to `${APP_BASENAME}/login?auth_error=google`; the login page shows a generic inline error above the button ("Could not sign in with Google. Try again.") and never says whether the admin exists. No session cookie is set on failure. Server logs reason at warning with no tokens or email.
- **Idempotency:** a code is single-use at Google; replaying the callback fails at step "token exchange" and takes the generic failure path.
- **Timeout/retry:** Google calls: 10 s total; no automatic retry inside the request (user retries the button). **Volume:** login attempts.
- **Failure codes (wire, on redirect only):** `auth_error=google`; the JSON error shape is not used because the browser is navigating.

### 4. `POST /api/password-reset/request`

- **Intent:** ask for a reset email for an address, without revealing whether the address has an admin account.
- **Input:** JSON `{ "email": string }` (trimmed, lowercased; invalid/empty email still follows the generic success path after basic length cap).
- **Output:** `202 { "status": "accepted" }` — identical body, status and timing budget for known admin, unknown address, or configured-mailer failure. If a known admin already has a token created less than 45 seconds ago, no new email is sent but the same `202` is returned (cooldown enforced server-side; the UI's disabled countdown is not the only guard).
- **Processing (known admin):** in one transaction delete prior unused tokens for the admin, insert a new token (`id`, `admin_id`, `sha256(token)`, `created_at`, `expires_at = created_at + 30 min`, `used_at NULL`); after the transaction, send email via Resend `POST https://api.resend.com/emails` with `from=reset_from_email`, `to=[email]`, subject `Reset your FMCP password`, text + HTML containing `<public_base_url>/workspace/reset-password/change?token=<token>`. Sender failure is logged server-side and the response stays `202`.
- **Failures:** `429 too_many_attempts` `{code:"too_many_attempts"}` when the IP/email throttle is exhausted (same response regardless of account existence); `500` only for storage failure (not for unknown email). `400 validation_error` only for malformed JSON, not for an unknown account.
- **Idempotency:** repeated calls inside the 45-second window return `202` and do not send; repeats after cooldown invalidate the previous unused link.
- **Timeout/retry:** handler awaits mail send with a 10 s timeout before returning; reset request volume is low. **Volume:** login-page humans; tolerate bursts via throttle.

Example request: `{"email":"alan.turing@example.com"}`
Example response: `{"status":"accepted"}`

### 5. `POST /api/password-reset/confirm`

- **Intent:** set a new password from a reset link token.
- **Input:** JSON `{ "token": string, "password": string, "confirm_password": string }`.
- **Output:** `200 { "status": "password_updated" }`; clears `fmcp_session` (`Max-Age=0`) on the response because all of the admin's sessions are deleted; `Cache-Control: no-store`.
- **Processing:** validate `password == confirm_password` (client checks too; server rechecks), password policy (≥ 12 chars, digit, symbol), load token by hash, reject if absent/used/expired with one code, load admin, verify new password differs from old hash, then in a transaction: update `admin_users.password_hash`, set `used_at`, delete other reset tokens for the admin, delete all sessions for the admin. Log admin id only.
- **Failures:** `400 validation_error` with fields when password policy fails; `400 reset_token_invalid` `{code:"reset_token_invalid"}` for missing/used/expired/unknown token (same code for all, caller replaces the form with the email step and a notice); `400 password_reused` when the new password matches the current hash (caller shows the error under the first field); `429 too_many_attempts` when throttle exhausted; `500 storage_error`.
- **Idempotency:** not idempotent on success (second use returns `reset_token_invalid`); callers must not retry after a timeout without checking. **Timeout/retry:** < 200 ms local; argon2 dominates.
- **Volume:** low; login-page humans.

Example request: `{"token":"<opaque>","password":"Correct-Horse-42!","confirm_password":"Correct-Horse-42!"}`
Example response: `{"status":"password_updated"}`

## Breaking change rule and check

Producers never remove/rename a response field or change a code's meaning; adding a new code is a documented additive change. The SPA `api()` client already ignores unknown response fields and branches on `error.code` (`ui/src/api/client.ts`). A contract check in the implementation PR should run the handler tests for these operations plus `ui` type checks; no schema-diff tool exists in the repo, so the executable contract is the Rust handler tests listed in `plan.md`. One real past change classified: adding `public_base_url` to `GET /api/me` was additive (old UI ignored it) — not breaking.
