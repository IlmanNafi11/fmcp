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

## Servers page, catalog and endpoint routing building blocks (2026-12-23)

| Module | Role | May depend on | Must not know about |
|---|---|---|---|
| `ui/src/pages/Servers.tsx` (rewritten) | Straye Servers screen: 64px top bar (title + count, search, Catalogs, Add server), panel with 52px header + sort, 5-column table, empty state, row menu, 390px stacked cards | `api/servers.ts`, `lib/connect.ts`, `lib/session.ts`, new `views/servers/*` components | Upstream credentials, DB, endpoint routing internals |
| `ui/src/pages/views/servers/CatalogDialog.tsx` (new) | 1040px catalog dialog: search, desktop category pills, 4-col card grid (1-col on 390px), `Add` prefills Create server; close/Escape | `GET /api/catalog` shape, `ServerFormDialog` | Write endpoints; it never creates a server itself |
| `ui/src/pages/views/servers/ServerFormDialog.tsx` (new/adapted from `views/ServerForm.tsx`) | Create/edit dialog matching `specs/servers.md`: row 1 `40px 1fr 1fr` (Icon, Name, Slug), transport-segmented wiring, auth cards, custom headers/env, footer switch, validation copy | `api/servers.ts`, icon client encoding, `IconPicker` | Icon storage location or serving headers |
| `ui/src/pages/views/servers/IconPicker.tsx` (new) | 40×40 dashed tile, accepts SVG/PNG/ICO ≤ 64 KB square, client-side pre-check and preview, clear action | File API only | Server API |
| `ui/src/pages/views/servers/ServerIcon.tsx` (new) | Renders uploaded icon via `GET /api/mcp-servers/{id}/icon?v=[hash]`, else platform mark by slug (Simple Icons geometry, `assets.md`), else 11px monogram | Icon URL from `ServerView` | Raw bytes |
| `ui/src/pages/views/servers/RowActionsMenu.tsx` (new) | Straye dropdown menu with fixed dividers: Edit, Disable/Enable, Test connection, Tools, Authorize, Disconnect, Delete; flip-up near panel bottom; focus/keys | Existing mutations in `api/servers.ts` | Menu geometry internals |
| `fmcp-server` `handlers/mcp_servers.rs` | Adds `icon` input on create/update (`{ mime, data_base64 }` or `null`), `GET /api/mcp-servers/{id}/icon`, and `base_url` in `ServerView`; validates icon bytes/mime/square/64 KB; transactionally inserts registry slug | `fmcp-store`, `fmcp-core::crypto::sha256`/base64, `AppState.cfg.public_base_url` | UI layout; serving upstream URLs |
| `fmcp-server` `handlers/catalog.rs` | Serves the extended `CatalogView` (adds `category`, `auth_detail`, `endpoint`); no longer joins `configured` from a seeded table (still reports whether the slug is currently owned by a server) | `fmcp_store::catalog::CATALOG` | mcp_servers write path |
| `fmcp-server` `handlers/mount.rs` | `slug_middleware` resolves any slug through `endpoint_slugs`, then branches VMCP (VMCP rules) vs server (direct server grants); `union_middleware` unchanged in behaviour; reserved slugs enforced | `fmcp-store` (`SlugRegistryRepo`, `VirtualRepo`, `McpServersRepo`), `fmcp-mcp::inbound::ResolvedScope` | Upstream transport choice (STDIO/SSE/HTTP are proxied identically) |
| `fmcp-store` `endpoint_slugs` (new repo methods) | Single-writer slug registry: `claim_slug`, `release_slug`, `rename_slug`, `resolve_slug`; `create_server`/`update_server` and `create_vmcp`/`update_vmcp` use it inside one transaction | SQLite only | HTTP, UI |
| `fmcp-store` `catalog.rs` | Static `CATALOG` extended with `category`, `auth_detail`, `endpoint_label`; `CatalogSeeder::seed_catalog` removed from boot | existing types | Runtime state |
| `fmcp-core/src/grants.rs` / `fmcp-mcp/src/inbound/mod.rs` | `ResolvedScope::Slug` gains its target kind (`Vmcp` keeps VMCP-only filtering; `Server` keeps only direct server tools) so `/mcp/[server-slug]` lists that server's tools | existing matcher | DB |
| `fmcp-server/src/boot.rs` | No longer calls `seed_catalog`; existing seeded rows are removed by migration 0013 | — | UI |

### Direction rules

- UI renders the gateway endpoint from `ServerView.base_url` when present, otherwise `resolveBaseUrl(me.public_base_url, origin)` + `/mcp/[slug]`; it never renders the upstream `url` in the Base URL column.
- Icon bytes travel only inside create/update JSON (base64) and the authenticated `GET` endpoint; the list response carries only `{ has_icon, icon_version }`.
- The slug registry is the only authority for `/mcp/[slug]`; `mount.rs` must not query `virtual_mcps` directly for slug resolution anymore.
- `fmcp-store` owns all slug writes; handlers never `INSERT` into `endpoint_slugs` themselves.
- `fmcp-mcp` stays free of `fmcp-store`; scope filtering by target kind lives in `fmcp-mcp::inbound`.
