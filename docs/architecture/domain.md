# Domain model: admin identity and password reset

## Boundaries

| Domain concept | Owner | Invariant |
|---|---|---|
| Admin account | `fmcp-auth` (`AuthService`) over `admin_users` | An admin is identified by a unique, lowercased email; every admin has a password hash. Google sign-in never creates an admin; it authenticates an existing email. |
| Admin session | `fmcp-auth` (`session`) | A session is a random id whose SHA-256 is stored; it expires at a UTC timestamp; resetting the password revokes all sessions of that admin. |
| Sign-in method | `fmcp-auth` + `fmcp-server` handlers | Two methods prove an admin: local password (argon2) or Google (OIDC with `email_verified=true`, email matches `admin_users.email`). Both end in the same `fmcp_session`. |
| Password reset | `fmcp-auth` (service) over `password_reset_tokens` | A reset request always yields the same public answer; a token is single-use, 30-minute-lived, stored only as SHA-256, and only the most recent token per admin is active. |
| Email delivery | `fmcp-server` sender module | Only the server calls Resend; no domain data is stored in Resend; failure never changes the reset API's public response. |

## Language notes

- "Admin exists" is an account fact, never revealed by the reset request. "Email verified" is a claim from Google's userinfo response, not from the client.
- "Active link" means a token row with `used_at IS NULL` and `expires_at > now`. "Revoke" means deleting session rows; there is no soft-delete on sessions.
- There is no "pending admin" state, no invitation state, no Google-linked identity record.
