# FMCP architecture index

Admin authentication additions (Google sign-in and password reset) that keep the existing FMCP admin model and the Straye/design-project UI design.

## Artifacts

- [plan.md](./plan.md) — ordered units, each with a done condition and proof command
- [constraints.md](./constraints.md) — goal, hard limits (existing-admin-only Google, fixed reset constants, Resend delivery), assumptions, open questions and deciders
- [quality-attributes.md](./quality-attributes.md) — measurable scenarios for latency, no account enumeration, token replay/expiry, session revocation, mail outage and UI fidelity
- [domain.md](./domain.md) — admin identity, session, sign-in methods, password reset and email delivery boundaries and invariants
- [building-blocks.md](./building-blocks.md) — module responsibilities, allowed dependencies and runtime call graph
- [contracts.md](./contracts.md) — the five new operations (`/api/auth/providers`, `/api/auth/google/*`, `/api/password-reset/*`) with inputs, outputs, failure codes, idempotency and examples
- [data.md](./data.md) — `password_reset_tokens` shape, invariants, strong consistency, expand/contract migration and rollback, credential rules
- [technology.md](./technology.md) — weighted comparison choosing direct Google OpenID Connect and Resend, with five-year cost and exit paths
- [decisions/ADR-001-google-oidc.md](./decisions/ADR-001-google-oidc.md) — accepted 2026-12-23: use direct Google OpenID Connect for admin sign-in; Auth0 rejected
- [decisions/ADR-002-resend-mailer.md](./decisions/ADR-002-resend-mailer.md) — accepted 2026-12-23: send reset email through the Resend HTTPS API
- [diagrams/flow-google-signin.svg](./diagrams/flow-google-signin.svg) — numbered flow: login button to Google to session or generic login error
- [diagrams/flow-password-reset.svg](./diagrams/flow-password-reset.svg) — numbered flow: email request to token confirmation to updated password or error branches

## Decisions

| Number | Title | Status | Date |
|---|---|---|---|
| ADR-001 | Use direct Google OpenID Connect for admin sign-in | accepted | 2026-12-23 |
| ADR-002 | Use Resend HTTPS API for password reset email | accepted | 2026-12-23 |

## Scope note

This index links every artifact under `docs/architecture/`; the count difference with `find` is this file itself, which is not self-linked. Out of scope (per the issue): dashboard, servers, virtual MCP, virtual keys and logs UI changes; edits to Straye/design-project; implementation code.
