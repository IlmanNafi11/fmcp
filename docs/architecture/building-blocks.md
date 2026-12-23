# Building blocks and dependencies

## Modules touched

| Module | Role | May depend on | Must not know about |
|---|---|---|---|
| `ui/src/pages/Login.tsx` | Renders the Straye login artboard (desktop 512px column, mobile 390px), Google button when `/api/auth/providers` says so, "Forgot your password?" link, glass inputs; posts to `/api/login` | `api/client.ts`, `lib/password.ts`, `lib/session.ts`, new reset page routes | Resend, Google token exchange, token hashes |
| `ui/src/pages/ResetPassword.tsx` (new) | Three routes matching the Straye reset artboards: email step, sent step (address chip + 45s disabled resend), password step (two independent toggles, helper line) | `api/client.ts`, router, `lib/password.ts` | Internal account existence, token generation internals |
| `fmcp-server` `handlers/admin.rs` (+ new `handlers/auth_google.rs`, `handlers/password_reset.rs`) | HTTP surface, cookie handling, redirects, origin guard | `fmcp-auth` services, `fmcp-store`, `reqwest` (Google + Resend), `fmcp-core::crypto` | UI layout, vendor SDKs beyond HTTP JSON |
| `fmcp-auth` | `AuthService` extended with: `complete_google_login(email_verified, email)`, `request_password_reset(email)`, `confirm_password_reset(token, new_password)`, `google_enabled()`/`reset_mailer` config presence | `fmcp-store`, `fmcp-core::crypto`, `time`/`uuid` | Axum, cookies, HTTP clients (mail transport is injected as a trait implemented in `fmcp-server` or a small `fmcp-auth` boundary) |
| `fmcp-store` | `insert_reset_token`, `latest_reset_token_for_admin`, `consume_reset_token`, `delete_unused_reset_tokens`, `delete_expired_reset_tokens`, `update_admin_password`, `delete_sessions_for_admin`, all transactional where noted | SQLite only | Passwords, email sending |
| `fmcp-core/src/config.rs` | New optional config: `google_client_id`, `google_client_secret`, `resend_api_key`, `reset_from_email` (file + env `FMCP_*`) | existing config pattern | provider logic |

## Direction rules

- UI → HTTP API only. No Google/Resend credentials or provider endpoints in the browser bundle.
- `fmcp-server` → `fmcp-auth` → `fmcp-store`. The mail sender and Google HTTP client are confined to `fmcp-server` and injected into the auth flow so `fmcp-auth` stays transport-free and testable with fakes (consistent with `UpstreamConnector` in `fmcp-mcp`).
- `fmcp-auth` never imports axum or reqwest (keeps `fmcp-auth` Cargo.toml small; admin auth stays unit-testable with SQLite tempdir).
- Existing `fmcp_session` cookie creation (`handlers/admin.rs::session_cookie_headers`) is the only session-issuing code; Google callback calls the same helper rather than duplicating cookie attributes.
- `fmcp-server` continues to own the Host/Origin guard and `LoginThrottle`; new public auth routes are mounted beside `/api/login` inside the guarded router.

## Call graph (runtime)

| Caller | Callee | Direction |
|---|---|---|
| Login page | `GET /api/auth/providers`, `GET /api/auth/google/start`, `POST /api/login` | UI → server |
| Reset pages | `POST /api/password-reset/request`, `POST /api/password-reset/confirm` | UI → server |
| Server | Google authorize/token/userinfo endpoints | server → Google (outbound HTTPS, 10 s timeout) |
| Server | `POST https://api.resend.com/emails` | server → Resend (outbound HTTPS, 10 s timeout) |
| Server handlers | `AuthService` | in-process |
| `AuthService` | `Store` | in-process SQLite |

No new crate boundary or dependency direction is created beyond optional `reqwest` use in `fmcp-server` (already a dependency there).
