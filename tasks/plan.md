# Plan: login redesign, Google sign-in, password reset

Design: `docs/architecture/` (ADRs 001 direct Google OIDC, 002 Resend; contracts, data, constraints, specs `design-project/docs/design/specs/login.md`, `reset-password.md`, `mobile.md`).
Tasks: `tasks/todo.md`. Previous plan archived at `tasks/archive/2026-12-21-oauth-credential-lifecycle/`.

## Approach

Bottom-up from the schema to the screen, each unit a vertical slice that ends in a green check:

```
U1 store (0012 + reset-token methods)
 └─ U2 auth service (reset + google login)
     ├─ U3 Google routes (PKCE/state cookie, mock IdP test)
     └─ U4 reset routes + Resend mailer + boot cleanup
         └─ U5 Login page (artboard + Google button)
             └─ U6 Reset pages (3 routes + public route guard)
                 └─ U7 browser proof, CHANGELOG, full gate
```

Order notes:

- **U1** is risk-first for the data model: the partial unique index, single-use consume and session revocation are the invariants every later unit depends on.
- **U2** keeps `fmcp-auth` transport-free (`fmcp-auth` must not import axum/reqwest, `docs/architecture/building-blocks.md`): reset tokens, cooldown, policy and Google identity matching live there; the Google HTTP exchange and Resend POST live in `fmcp-server` and are injected as a trait.
- **U3** and **U4** are independent after U2; built sequentially because both touch `fmcp-server/src/lib.rs` and `state.rs`.
- **U5/U6** consume only the contract from `contracts.md`; the login screen replaces the shadcn Card with the Straye artboard (backdrop GIF, 512px column, glass controls, independent eye toggle) while preserving `login-email-input`, `login-password-input`, `login-submit-button`, `login-password-toggle` test ids the browser harness drives.
- **U7** proves the visual surface in a real browser at 1440×900 and 390×844 against the specs, then runs the full gate.

## Risks

| Risk | Mitigation |
|---|---|
| Google callback needs an outbound HTTPS call; tests must not hit Google | Endpoints are config-overridable only in tests via injected `GoogleClient` / `ResetMailer` traits on `AppState` (`AppStateBuilder`), production uses fixed Google URLs |
| Account enumeration through reset request timing/text | Handler returns one `202 {"status":"accepted"}` body for known/unknown/mailer failure; test asserts byte-identical body and status |
| Reset token replay / session reuse | Consume is conditional `UPDATE ... WHERE used_at IS NULL AND expires_at > ?`; password change and session deletion in one transaction; tests cover replay, expiry ±1 s, and `/api/me` 401 after reset |
| Browser harness breaks on the redesigned login | Existing test ids kept; `.verify/lib/browser.mjs` unchanged |
| Bundle size / CSP | No external assets: the backdrop GIF is imported from `ui/src/assets`, Google glyph is inline SVG; CSP `img-src 'self' data:` already permits it |
| Secrets in logs | Client secret / Resend key / reset token are never logged; unit tests assert the redaction |

## Out of scope

Dashboard, servers, virtual MCP, virtual keys and logs UI; changes to `design-project/`; Auth0; SMTP.
