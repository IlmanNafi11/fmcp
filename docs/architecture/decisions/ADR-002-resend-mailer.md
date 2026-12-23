# 2. Use Resend HTTPS API for password reset email

- Status: accepted
- Date: 2026-12-23
- Deciders: @IlmanNafi11 (project owner)
- Related: [technology.md](../technology.md), [data.md](../data.md), [contracts.md](../contracts.md)

## Context

The reset flow needs an email carrying a one-time link to `<public_base_url>/workspace/reset-password/change?token=<opaque>`. The platform is a single Rust binary with SQLite (`SPEC.md`), and the existing workspace already depends on `reqwest` (`crates/fmcp-server/Cargo.toml`). The Straye spec requires that the sent step never confirms whether an address exists, and that the link is single-use with a 30-minute lifetime (`specs/reset-password.md`). Auth0's reset endpoint was evaluated and rejected with Auth0 itself (see ADR-001). Resend documents `POST https://api.resend.com/emails` with a bearer API key, a verified sending domain, and a Free tier of 3,000 emails/month (100/day) (`resend.com/docs/api-reference/emails/send-email`, `resend.com/docs/dashboard/domains/introduction`, `resend.com/pricing`).

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| Resend HTTPS API | Server sends JSON `{from,to,subject,text,html}` to Resend with API key | $0 free / $20 per month Pro; ~0.5 day | Requires verified domain and API key; vendor rate limit 10 req/s | Yes, swap one sender function |
| SMTP relay | Add a mailer library and SMTP config | Operator's relay cost; ~1 day | New Rust dependency and TLS/auth config; deliverability depends on relay | Yes |
| Auth0 reset email | Auth0 sends its own link to its hosted page | Needs Auth0 tenant | Fails the drawn three-step flow and ties accounts to Auth0 | No without user migration |

## Decision

FMCP sends password reset links through Resend's HTTPS API from a small server-side sender using the existing `reqwest` client. Configuration carries `resend_api_key` as a secret (never logged), `reset_from_email`, and the existing `public_base_url`; the reset token, URL layout, expiry and UI remain owned by FMCP. The owner (@IlmanNafi11) holds the API key and verifies the sending domain in Resend (confirmed 2026-12-23).

## Consequences

- Easier: no new mail protocol stack; the reset token table and routes are independent of the sender; a fake sender can be injected in tests.
- Harder: deployment must verify a Resend sending domain and hold an API key; Resend availability is on the reset path (the endpoint still returns its generic accepted response on provider failure, logs the error server-side, and never leaks it).
- Forbidden: putting the API key in UI code; sending reset emails from an unverified domain; exposing provider errors to the caller.
- Check: the sender unit test uses a mock HTTP transport and asserts `from`, recipient, link, and absence of the API key in logs; the reset endpoint test asserts identical response/status for known and unknown addresses (`plan.md`).

## Rejected options

- **SMTP relay**: no operator relay exists today and it adds a dependency for a low-volume flow; can replace Resend behind the same sender interface later.
- **Auth0 reset email**: hosted reset page cannot match the Straye three-step flow and was cancelled with Auth0.
- **Manual/CLI link only**: would not satisfy the email delivery step in the design.
