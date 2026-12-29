# 1. Use direct Google OpenID Connect for admin sign-in

- Status: accepted
- Date: 2026-12-23
- Deciders: @IlmanNafi11 (project owner)
- Related: [technology.md](../technology.md), [contracts.md](../contracts.md), [constraints.md](../constraints.md)

## Context

FMCP has one admin account model: `admin_users` with an argon2 password hash, and sessions issued as an HttpOnly `fmcp_session` cookie (`crates/fmcp-auth/src/lib.rs`, `crates/fmcp-server/src/handlers/admin.rs`). The issue adds Google sign-in. The login and reset screens must match the Straye/design-project artboards: login artboard 1440×900 and 390×844, reset flow with three URLs (email, sent, password), address chip, disabled resend countdown, and independent visibility toggles (`design-project/docs/design/specs/login.md`, `specs/reset-password.md`).

Auth0 docs show password reset is delivered to an Auth0-hosted page; page templates only wrap `{% auth0:page %}` and Auth0 warns widget HTML/CSS classes change between builds (`customize-templates.md`). ACUL can render a custom `reset-password` screen with `password-reset`/`re-enter-password` fields (`docs/libraries/acul/js-sdk/Screens/classes/ResetPassword.md`) but requires a custom domain and a separately deployed frontend on a CDN (`advanced-customizations.md`), and is a paid-plan feature per Auth0 Community. Auth0 `/authorize` accepts `connection=google-oauth2` to skip the widget, but email reset still remains Auth0-hosted. Resend's API can send our own link and preserves all three drawn steps.

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| Direct Google OpenID Connect | FMCP redirects to Google `/o/oauth2/v2/auth` with PKCE, exchanges the code at Google's token endpoint, reads `email` + `email_verified` via userinfo, matches an existing admin, creates the normal session | 1–2 days, $0 | Must correctly verify `email_verified` and state/PKCE; Google client secret in deployment config | Yes, delete two routes |
| Auth0 Free as Google broker | FMCP uses `/authorize?connection=google-oauth2`, exchanges the Auth0 code, matches an existing admin; reset stays local via Resend | 1–2 days + tenant setup, $0 | Extra tenant and Google connection to operate; requires own Google client keys for production | Yes |
| Auth0 ACUL for login + reset | Hosted Auth0 flow with custom React screens deployed to a CDN | 3–5 days, $35/month + custom domain | Cannot reproduce the exact three-route reset design; separate deploy pipeline | No, migration of users and UI |
| Keep password-only login | No Google button; fix only the design | 0 | Does not satisfy the issue | Yes |

## Decision

FMCP implements direct Google OpenID Connect as an alternate credential for existing admins. `/api/auth/google/start` creates a PKCE verifier and state in an encrypted, HttpOnly 10-minute cookie, redirects to Google with `scope=openid email`; `/api/auth/google/callback` verifies state, exchanges the code at Google's token endpoint, fetches the userinfo endpoint, requires `email_verified == true` and a case-insensitive match to an existing `admin_users` row, then creates a normal `fmcp_session`. No admin is created on Google login. Auth0 is not introduced. The owner (@IlmanNafi11) creates the Google Cloud OAuth client, holds the production client secret, and sets `public_base_url` in Google Cloud (confirmed 2026-12-23).

## Consequences

- Easier: no second user store, no tenant operations, no hosted auth pages; login and reset screens remain ours and follow the Straye design; sessions, logout, `/api/me` and the admin guard are unchanged.
- Harder: FMCP owns PKCE/state handling and the `email_verified` check; deployment must register the exact callback URL in Google Cloud and keep a client secret.
- Forbidden: self-service signup or domain auto-provisioning from Google; accepting an unverified Google email.
- Check: `docs/architecture/contracts.md` defines the two routes and failure codes; the implementation unit in `plan.md` must include handler tests for state mismatch, unverified email, unknown admin, and happy path. Existing admin tests (`crates/fmcp-auth/src/lib.rs`) must stay green.

## Rejected options

- **Auth0 broker**: adds a tenant and Google connection to run while still needing our own allowlist and session mapping; the owner selected direct Google and cancelled Auth0 (2026-12-23).
- **Auth0 ACUL**: paid plan, custom domain and separate CDN frontend required, and the drawn three-step reset flow cannot be hosted as designed.
- **Password-only**: fails the issue requirement for Google authentication.
- **Open Google signup**: violates the constraint that only existing admins may sign in.
