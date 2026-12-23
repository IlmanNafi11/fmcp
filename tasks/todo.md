# Login redesign, Google sign-in, password reset - Task List

Design: `docs/architecture/` (`contracts.md`, `data.md`, `building-blocks.md`, ADR-001, ADR-002).
Plan: `tasks/plan.md`. Specs: `design-project/docs/design/specs/{login,reset-password,mobile}.md`.

Rules: `CONSTRAINTS.md` not weakened; no suppression/stub comments; rmcp only in `fmcp-mcp`
(`sh scripts/check-arch.sh`); secrets/tokens never logged.

Status: **all units done; `bash scripts/verify.sh` exits 0** (2026-12-23). Browser evidence
in `.verify/evidence/auth-ui/`.

## Phase 1: Data + service

- [x] U1: Config, migration 0012, reset-token store methods

  **Done:** `Config` parses `google_client_id`, `google_client_secret`, `resend_api_key`,
  `reset_from_email` from file and `FMCP_*` env; `0012_password_reset_tokens.sql` creates
  the table and the partial unique index `WHERE used_at IS NULL`; `Store` exposes
  `insert_reset_token`, `active_reset_token_for_admin`, `consume_reset_token`,
  `delete_unused_reset_tokens`, `delete_expired_reset_tokens`, `update_admin_password`,
  `delete_sessions_for_admin`.

  **Proof:** `cargo test -p fmcp-core config:: && cargo test -p fmcp-store reset_tokens`

  **Touches:** `crates/fmcp-core/src/config.rs`, `crates/fmcp-store/migrations/0012_password_reset_tokens.sql`, `crates/fmcp-store/src/reset_tokens.rs`, `crates/fmcp-store/src/lib.rs`

- [x] U2: Auth service: reset + Google identity

  **Done:** `complete_google_login(email_verified, email)` returns a session only for a
  verified email matching an existing lowercased admin and never inserts;
  `request_password_reset` enforces the 45 s cooldown and 30 min TTL, replaces the prior
  unused token in one transaction, returns plaintext only for a known admin;
  `confirm_password_reset` validates ≥12 chars + digit + symbol, refuses the old password,
  consumes the token once, updates the hash and deletes all sessions in one transaction.
  Transport-free: no axum/reqwest in `fmcp-auth`.

  **Proof:** `cargo test -p fmcp-auth`

  **Touches:** `crates/fmcp-auth/src/lib.rs`, `crates/fmcp-auth/src/reset.rs`

## Phase 2: HTTP surface

- [x] U3: Google sign-in routes

  **Done:** `GET /api/auth/providers` reports `{"google":bool}`; `GET /api/auth/google/start`
  302s to Google with PKCE + state and sets an encrypted HttpOnly state cookie;
  `GET /api/auth/google/callback` exchanges the code and reads userinfo through the
  injected `GoogleClient`, requires a verified email matching an admin, sets `fmcp_session`
  and 302s to the sanitized `next`; every failure clears the state cookie and returns to
  `/login?auth_error=google` without a session.

  **Proof:** `cargo test -p fmcp-server --test auth_google_routes`

  **Touches:** `crates/fmcp-server/src/handlers/auth_google.rs`, `crates/fmcp-server/tests/auth_google_routes.rs`, `crates/fmcp-server/src/state.rs`, `crates/fmcp-server/src/lib.rs`

- [x] U4: Password-reset routes, Resend mailer, boot cleanup

  **Done:** `POST /api/password-reset/request` answers `202 {"status":"accepted"}`
  identically for known admin, unknown address and mailer failure;
  `POST /api/password-reset/confirm` returns `200 {"status":"password_updated"}` and clears
  `fmcp_session`, or `400 reset_token_invalid` for missing/used/expired tokens; both share
  the login throttle (`429 too_many_attempts`); Resend POST carries `{from,to,subject,text,html}`
  with the link `<public_base_url>/workspace/reset-password/change?token=…`; boot prunes
  expired tokens.

  **Proof:** `cargo test -p fmcp-server --test password_reset_routes && cargo test -p fmcp-server --test boot`

  **Touches:** `crates/fmcp-server/src/handlers/password_reset.rs`, `crates/fmcp-server/tests/password_reset_routes.rs`, `crates/fmcp-server/src/state.rs`, `crates/fmcp-server/src/boot.rs`, `crates/fmcp-server/src/lib.rs`

## Phase 3: Screen

- [x] U5: Login page per Straye artboard + Google button

  **Done:** backdrop GIF (with a first-frame poster under `prefers-reduced-motion`),
  48px logo tile, 512px glass column with 124px top padding, Google button only when
  providers say true, "or" divider, glass inputs, "Forgot your password?" link, inline
  `auth_error=google` message. Measured at 1440×900: column 512px at x 464, logo y 124,
  title y 196, inputs 48px / radius 16; Google row at y 254 with the divider 24px below
  and the email group 24px below that. 390×844: full-width column, 24px gutters, radius 14.
  Existing test ids (`login-email-input`, `login-password-input`, `login-submit-button`,
  `login-password-toggle`) preserved for the browser harness.

  **Proof:** `cd ui && npm run typecheck && npm run test:components`

  **Touches:** `ui/src/pages/Login.tsx`, `ui/src/pages/login.test.tsx`, `ui/src/components/AuthChrome.tsx`, `ui/src/styles/auth.css`, `ui/src/styles.css`, `ui/src/assets/backdrop-login.gif`, `ui/src/assets/backdrop-login-poster.png`

- [x] U6: Reset-password three-step routes + public route guard

  **Done:** `/reset-password` (email), `/reset-password/sent` (address chip, 45 s disabled
  resend with counting-down label, "Use a different email"), `/reset-password/change`
  (two fields, independent `aria-pressed` eye toggles, mismatch on the re-type field,
  policy helper line, expired token returns to the email step with a notice, success goes
  to login). All three render unauthenticated; the API client never bounces them to login.

  **Proof:** `cd ui && npm run typecheck && npm run typecheck:test && npm run test:components && npm test`

  **Touches:** `ui/src/pages/ResetPassword.tsx`, `ui/src/pages/reset-password.test.tsx`, `ui/src/App.tsx`, `ui/src/api/client.ts`, `ui/src/api/client.test.ts`, `ui/src/lib/password.ts`, `ui/src/lib/password.test.ts`, `ui/package.json`

## Phase 4: Proof

- [x] U7: Browser proof, CHANGELOG, full gate

  **Done:** driven in bundled Chrome at 1440×900 and 390×844 against a real `fmcp serve`;
  screenshots + measured geometry in `.verify/evidence/auth-ui/`; no page errors, no
  horizontal overflow; seeded admin still logs in; reset request through the UI lands on
  the sent step with the address chip. CHANGELOG `[Unreleased]` and
  `.verify/features/admin-auth.md` describe the change in user terms.

  **Proof:** `bash scripts/verify.sh` (exit 0, all stages)
