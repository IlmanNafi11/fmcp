# Technology choices: admin Google sign-in and reset-password delivery

## Job statements

1. "Let an admin who already exists in `admin_users` prove possession of a Google account with a verified email and receive the standard `fmcp_session`, on a free tier, without maintaining a second user store."
2. "Deliver a single-use, 30-minute password reset link by email to an admin address, with no account enumeration, on a service whose API our single Rust binary can call."

## Criteria and weights

| Criterion | Weight | Why it matters | Source |
|---|---:|---|---|
| Fits the Straye reset/login design | 30 | The issue requires the three-step reset flow and the login artboard to match; a hosted page that replaces our screens fails the requirement | `constraints.md`; `design-project/docs/design/specs/login.md`, `specs/reset-password.md` |
| Free-tier fit | 20 | Owner requires a working free plan unless a paid tier is approved | `constraints.md`; user answer 2026-12-23 |
| Operational load / dependency footprint | 20 | FMCP is a single binary with SQLite; adding a runtime, external session store, or separate hosted frontend costs operations | `SPEC.md` Tech Stack; `CONSTRAINTS.md` |
| Security posture and identity proof | 20 | Admin access is privileged; the design must require a verified email and cope with forgot-password enumeration | `specs/reset-password.md` ("must not change"); `middleware.rs` admin guard |
| Exit cost | 10 | Provider change should not rewrite the admin data model or session mechanism | `admin_users`/`sessions` schema |

## Candidate comparison: Google sign-in

| Criterion (weight) | Direct Google OIDC (chosen) | Auth0 Free as Google broker | Auth0 ACUL full login/reset | Boring option: keep password-only login |
|---|---|---|---|---|
| Design fidelity (30) | **5** — our `/login` artboard and our reset routes stay; Google is only a redirect + callback that ends in our session cookie | **4** — login stays ours because `/authorize?connection=google-oauth2` skips the widget (Auth0 Support/Community); reset still hosted by Auth0 | **2** — Auth0 hosts the flow; ACUL requires custom domain and a separately deployed frontend on a CDN (`advanced-customizations.md`), and does not produce the three FMCP routes/chip/countdown as drawn | **2** — no Google button means the Straye login artboard is incomplete (Google button is drawn above the divider) |
| Free tier (20) | **5** — Google Cloud OAuth client has no fee; no auth vendor plan | **4** — Free $0 up to 25,000 MAU includes unlimited social connections and 1 custom domain (card required for custom domain) per `auth0.com/pricing`; production must use own Google client keys (developer keys are test-only, `devkeys.md`) | **1** — ACUL is a paid-plan feature (community answer: Essentials from $35/month) plus custom domain + CDN hosting | **5** — already in stack, $0 |
| Operational load (20) | **5** — one authorize URL, one code exchange and one userinfo GET using existing `reqwest`; no tenant to operate | **2** — an Auth0 tenant, Google social connection, callback URL allowlist and key rotation to operate, while FMCP still validates the returned identity | **1** — tenant + custom domain DNS/cert + CDN + separate frontend build/deploy pipeline | **5** — zero new operational surface |
| Security posture (20) | **4** — standard OIDC Authorization Code + PKCE; must explicitly check `email_verified` from Google (`developers.google.com/identity/openid-connect/openid-connect.md`) and match an existing lowercased admin | **5** — Auth0 handles social protocol details; FMCP still must check the returned email/verification and match an admin | **4** — hosted flow handles MFA/passkeys; much more integration surface and still requires our allowlist rule | **4** — local argon2 only, but no SSO convenience and no Google MFA assurance |
| Exit cost (10) | **5** — remove two handlers and config; `admin_users`/`sessions` unchanged | **3** — leave Auth0 tenant and connection; identity mapping remains email-only | **1** — leaving loses the hosted UI and requires rebuilding flows | **5** — nothing to exit |
| **Weighted score** | **4.80** | **3.60** | **1.90** | **3.70** |

**What won:** Direct Google OIDC, by 1.10 points over the boring password-only option and 1.20 over the Auth0 broker, driven by design fidelity for login, zero vendor operations, and free-tier fit. **What would flip it:** if the owner wants Auth0 to own Google client-secret rotation and social-protocol maintenance and accepts the tenant setup cost, the broker option becomes viable for login only; reset remains local via Resend. This matches the owner's 2026-12-23 answer (direct Google; Auth0 cancelled).

## Candidate comparison: email delivery for reset links

| Criterion (weight) | Resend HTTPS API (chosen) | SMTP relay | Auth0 `POST /dbconnections/change_password` | Boring option: operator prints link from CLI/log |
|---|---|---|---|---|
| Design fidelity (30) | **5** — our token, our 3-step routes, our 30-minute expiry; email only carries the link | **5** — same | **1** — Auth0 sends its email and hosts the reset page; cannot match the drawn flow (`password-change.md`, `change-password.md`) | **2** — the sent step and email delivery in the design are missing |
| Free tier (20) | **4** — Free $0, 3,000 emails/month (100/day); Pro $20/month 50,000 (`resend.com/pricing`) | **3** — depends on operator's SMTP provider; not guaranteed free | **3** — bundled with Auth0 Free, but tied to Auth0 login architecture | **5** — $0 |
| Operational load (20) | **5** — one HTTP POST with a bearer key; no new protocol stack, reuses `reqwest` | **3** — SMTP/TLS/auth config, bounce handling, new mailer dependency | **2** — requires Auth0 tenant and Google broker on the same identity store; conflicts with local password hashes | **5** — no vendor |
| Security posture (20) | **4** — API key in secret config; sender domain must be verified in Resend (`resend.com/docs/dashboard/domains/introduction`); rate limit 10 req/s per team (`api-reference/introduction`) | **4** — TLS SMTP credentials; common | **4** — Auth0 managed | **2** — operator sees live reset links and must deliver them out of band; no self-service |
| Exit cost (10) | **5** — email URL/es link format; swap sender function | **4** — SMTP config standard | **2** — tied to Auth0 database users and hashes; migration of password hashes needed | **5** — nothing to exit |
| **Weighted score** | **4.60** | **3.90** | **2.00** | **3.40** |

**What won:** Resend, matching the owner's instruction to use Resend when Auth0 does not meet the reset flow. **What would flip it:** an operator with an existing transactional SMTP relay could substitute SMTP later; the mailer sits behind one interface so the reset flow does not change.

## Five-year cost

| Item | Unit price | Assumed volume | 5-year licence | Notes |
|---|---|---:|---:|---|
| Google Cloud OAuth client (direct) | $0 | 1 client | $0 | Google sign-in itself is free; no vendor plan |
| Resend Free | $0 | ≤3,000 emails/month | $0 | 100 emails/day cap; enough for a small admin team (password resets are low volume) |
| Resend Pro (if volume grows) | $20/month | 50,000 emails/month | $1,200 | Overage $0.90/1,000 |
| Auth0 (rejected) | $0 Free / $35/month Essentials for ACUL | — | $0–$2,100 | Free requires card verification for custom domain; ACUL paid |
| Engineering | — | — | 1–2 days for direct Google + Resend handlers and UI | No server to operate |

## Exit path

- **Google direct OIDC**: leaving costs days, not months. No password data is stored in Google; deleting the OAuth client and the `/api/auth/google/*` routes leaves `admin_users.password_hash`, sessions, and the password login untouched. Only one config block (`google_client_id`, secret, redirect URI) leaves.
- **Resend**: leaving costs hours. The reset token schema is independent of the mailer; replace the `send_reset_email` implementation with SMTP or another HTTPS API. The `resend_api_key` secret leaves; no user data is held by Resend beyond delivery logs.

## Decision links

- [ADR-001: Use direct Google OpenID Connect for admin sign-in](decisions/ADR-001-google-oidc.md)
- [ADR-002: Use Resend HTTPS API for password reset email](decisions/ADR-002-resend-mailer.md)
