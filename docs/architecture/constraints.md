# Constraints

## Goal

Admin FMCP can sign in with email + password or Google and can reset a forgotten password through screens that match the existing Straye/design-project FMCP design; this document records the limits that design must respect.

## Constraints

| Constraint | Kind (technical, organizational, legal, budget) | Source | What it forbids |
|---|---|---|---|
| Login and reset-password screens must follow the existing Straye/design-project specs: glass inputs, 512px desktop column, 390px mobile artboards, backdrop GIF, 3-step reset flow, independent visibility toggles, and the specified copy. | Organizational / technical | User issue + `design-project/docs/design/specs/login.md`, `specs/reset-password.md`, `specs/mobile.md` | Inventing new visual tokens/components, changing the Straye design, or treating dashboard/server/virtual-key/log pages as part of this design |
| Google sign-in is allowed only when the Google account's verified email matches an existing admin in `admin_users`; it must not create self-service accounts. | Technical | User answer to routing question (2026-12-23) | Open signup, domain-wide auto-provisioning, or creating an admin on first Google login |
| Admin accounts keep a password hash. Google is an alternate credential for the same admin; reset-password still applies to the local password. | Technical | User answer to routing question (2026-12-23) | Making password optional for existing admins or replacing local password auth with a hosted-only login |
| Reset-password emails are delivered through Resend's HTTPS email API. | Technical | User answer to routing question (2026-12-23) | Adding an SMTP mailer, a different email vendor, or relying on Auth0-hosted password-reset emails |
| Reset link is single-use and expires in 30 minutes; resend is disabled for 45 seconds with the countdown on the button; the new password is at least 12 characters with a number and a symbol. | Technical / product | `design-project/docs/design/specs/reset-password.md` + user answer "fixed" (2026-12-23) | Making these limits configurably weaker, showing a strength meter, or issuing reusable/long-lived reset links |
| The reset request response must never reveal whether an email belongs to an admin. | Technical (security) | `design-project/docs/design/specs/reset-password.md` ("What must not change") | "No account found" messages, timing differences that confirm account existence, or exposing the address on the sent step for unknown accounts |
| The flow must run in the existing single Rust binary on embedded SQLite; no external database or cache service is required for sessions or reset tokens. | Technical | `SPEC.md` (Tech Stack, Storage) | A design that requires Postgres/Redis or a separate auth service to hold FMCP sessions |
| The implementation must preserve the `fmcp_session` cookie contract and the existing admin REST API under `/api/*`; the design adds endpoints rather than replacing working password login/logout/me endpoints. | Technical | `crates/fmcp-server/src/handlers/admin.rs`, `crates/fmcp-server/src/state.rs`, `SPEC.md` | Breaking existing admin session cookie semantics or forcing a lockstep change to all existing admin pages |
| Out of scope for this design: dashboard, servers, virtual MCP, virtual keys, logs UI work; changing Straye/design-project files; and implementation code. | Organizational | User issue "Out of scope" | Redesigning or implementing other pages in this design; editing the source design files; shipping code as part of this design task |
| Provider choice must work on the free tier unless the owner explicitly approves a paid plan. | Budget | User routing question and answer (2026-12-23); Auth0 pricing page and Resend pricing page | Designs that require an unapproved paid Auth0 plan, custom-domain paid plan, or paid Resend plan |
| The owner (@IlmanNafi11) is the decider for provider and architecture choices. | Organizational | User answer to routing question (2026-12-23) | Treating an agent preference as an approved decision |
| The owner creates the Google Cloud OAuth client, holds its production client secret, sets `public_base_url` in Google Cloud, and verifies the sending domain in Resend. | Organizational (ownership) | User answer 2026-12-23 | Implementation assuming another operator provisions these, or the design treating credentials/domain verification as somebody else's handoff |

## Assumptions

| Assumption | If false, what changes | How to confirm |
|---|---|---|
| Production sets `public_base_url` to the external HTTPS origin, and that origin is registered with Google Cloud as the OAuth callback origin and with Resend for the sending domain. | Google callback URLs and reset-link URLs can be built and verified; if false, redirects and emails fail or need manual host configuration. | Confirmed by owner 2026-12-23 (owner owns `public_base_url`, Google Cloud client and Resend domain); verify the config value at implementation time. |
| The deployment can provision a Resend API key and verify a sending domain. | Without these, reset email cannot be sent; the design would need an operator-configured token delivery path. | Confirmed by owner 2026-12-23 (owner verifies domain and holds the API key); check domain status before implementation. |
| The Google provider is configured to require `email_verified=true` for login. | If false, the server must reject unverified Google emails; the admin matching invariant still holds but fewer users can sign in. | Verify the tokens returned by the selected provider in a spike/test; Google ID token includes `email_verified`. |
| Existing admins are the complete set of allowed accounts; no separate allowlist exists today. | If a non-admin allowlist is wanted later, the domain model gains an allowlist/auto-provisioning rule and `admin_users` design changes. | Confirm with owner when Google sign-in is implemented. |

## Open questions

| Question | Who can answer | Blocks which unit |
|---|---|---|
| None blocking. | — | — |

Resolved 2026-12-23 by owner: Google sign-in uses direct Google OpenID Connect (Auth0 cancelled); reset email uses Resend; the owner creates the Google Cloud OAuth client and holds the production client secret, sets `public_base_url` in Google Cloud, and verifies the sending domain in Resend. Recorded in ADR-001 and ADR-002.

## Deciders

| Name or role | What they can approve or refuse |
|---|---|
| @IlmanNafi11 (project owner) | Provider choice (direct Google OIDC and Resend, chosen 2026-12-23), scope, and any paid-tier exception |
