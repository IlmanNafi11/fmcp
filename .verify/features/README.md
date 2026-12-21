# Feature map

One file per user-facing feature. Each answers: sub-features, how a user
reaches it, how to drive it with this harness, and gotchas. The map is the
maintained source of truth for verification; a proof that drives one entry
point is incomplete when the map lists others.

Files:

- `admin-auth.md` — admin login/session
- `server-catalog.md` — catalog-seeded server registration
- `oauth-authorization.md` — OAuth2 code flow with redirect-policy fallback
- `virtual-keys.md` — virtual key lifecycle
- `admin-ui.md` — the embedded React admin UI (SPA)
