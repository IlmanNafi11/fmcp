# Contracts: admin auth additions

All routes are on the existing axum admin router (`crates/fmcp-server/src/lib.rs`). Wire errors keep the existing shape `{"error":{"code","message"}}` (`crates/fmcp-server/src/api_error.rs`). Consumers are the FMCP React SPA (`ui/`) and the Google / Resend providers; no third-party API consumers exist. Existing operations (`POST /api/login`, `POST /api/logout`, `GET /api/me`) keep their shapes; this design is additive.

Consumers ignore unknown response fields; producers never reuse a field name with a new meaning. Adding a new `code` is breaking for a caller that switches exhaustively, so codes are additive and documented here.

## Existing contract constraints kept

- Session cookie: `fmcp_session=<id>`; HttpOnly, SameSite=Lax, Path=/, Max-Age = `session_ttl`, Secure per `cookie_secure` (`crates/fmcp-server/src/handlers/admin.rs`).
- `GET /api/me` → `{ "email": "...", "public_base_url": "..." | null }` unchanged.
- Login rate limiter `LoginThrottle` keyed by `(client ip, email)` unchanged; reset-request and reset-confirm reuse a throttle with the same public 429 body.
- Admin routes pass the existing Host/Origin guard; new unauthenticated auth routes sit beside `/api/login` inside that guard.
- SPA shell routes (embed-ui feature, `crates/fmcp-server/src/lib.rs`): `GET /` → `303 /workspace`; `GET /workspace`, `GET /workspace/` and `GET /workspace/{*path}` all serve the SPA shell (embedded file when it exists under `assets/*`, else `index.html`). `/workspace/` is an explicit alias for `/workspace`, not a 404: matchit treats the trailing-slash path as a separate route from `/workspace`, and `/workspace/{*path}` needs a non-empty tail. Removing the alias would regress trailing-slash deep links to the JSON `not_found` fallback; it is pinned by `workspace_serves_spa_shell` in `crates/fmcp-server/tests/embed_ui.rs`.

## Operations

### 1. `GET /api/auth/providers`

- **Intent:** the login page decides whether the Google button is shown.
- **Input:** none (unauthenticated).
- **Output:** `200 { "google": true | false }`; `google` is true iff Google client id, client secret and `public_base_url` are configured.
- **Failures:** `500 config_error` only when configuration parsing failed at boot (server should not start); caller shows the password form only.
- **Idempotency:** safe GET. **Timeout/retry:** local, < 10 ms; SPA may cache for the page lifetime.
- **Volume:** one call per login page view.

Example response: `{"google":true}`

### 2. `GET /api/auth/google/start`

- **Intent:** begin Google sign-in from the login page, preserving the `?next=` path.
- **Input:** query `next` optional, same-app path; sanitized with the server-side equivalent of `safeNextTarget` (same-app absolute path only, `/login` normalizes to `/`, default `/`). A `302` to Google.
- **Output:** `302` with `Location: https://accounts.google.com/o/oauth2/v2/auth?...` carrying `client_id`, `redirect_uri=<public_base_url>/api/auth/google/callback`, `response_type=code`, `scope=openid email`, `state`, `code_challenge` (S256), `code_challenge_method=S256`, `prompt=select_account`. Also sets `fmcp_google_state` cookie: `HttpOnly`, `SameSite=Lax`, `Path=/api/auth/google`, `Max-Age=600`, `Secure` per `cookie_secure`; value is `Crypto::encrypt_ctx({state, verifier, next, exp}, "google_oidc")` so it is tamper-evident and opaque.
- **Failures:** `404 not_found` `{code:"google_not_configured"}` when Google is disabled; caller hides the button (already from providers). `400 validation_error` never for `next` (invalid values fall back to `/`). Storage/crypto failure `500 internal_error`.
- **Idempotency:** safe to retry; each call overwrites the cookie and starts a new flow.
- **Timeout/retry:** < 50 ms, no external call. **Volume:** low; login attempts.

### 3. `GET /api/auth/google/callback`

- **Intent:** finish Google sign-in and issue the normal FMCP session.
- **Input:** query `code`, `state`, or `error` (Google denial); cookie `fmcp_google_state`.
- **Processing:** decrypt cookie; verify cookie `exp > now`, cookie `state == query state` in constant time; exchange `code` at `https://oauth2.googleapis.com/token` (`grant_type=authorization_code`, `code`, `client_id`, `client_secret`, `redirect_uri`, `code_verifier`) with a 10-second timeout and no redirects; require token response 200; call `https://openidconnect.googleapis.com/v1/userinfo` with `Authorization: Bearer <access_token>` over TLS; require `email` present and `email_verified == true` (boolean or the string "true" per Google claim); lowercase email; look up `admin_users` by email; if absent, fail. On success create session via existing `session::create` and set the normal `fmcp_session` cookie plus `Cache-Control: no-store`; clear the state cookie (`Max-Age=0`). Redirect `302` to `/workspace` + sanitized `next` (note: `next` was stored from `/api/auth/google/start`; the browser path is `${APP_BASENAME}${next}`, with home `next="/"` emitted as `/workspace` without a trailing slash; `/workspace/` still serves the SPA shell through the explicit alias above, so a trailing-slash deep link does not hit the JSON `not_found` fallback; redirect target is `public_base_url`-relative path, never an external host).
- **Failure contract:** any failure (missing/invalid cookie, state mismatch, expired, Google `error`, token exchange failure, userinfo failure, unverified email, unknown admin) → clear state cookie and `302` to `${APP_BASENAME}/login?auth_error=google`; the login page shows a generic inline error above the button ("Could not sign in with Google. Try again.") and never says whether the admin exists. No session cookie is set on failure. Server logs reason at warning with no tokens or email.
- **Idempotency:** a code is single-use at Google; replaying the callback fails at step "token exchange" and takes the generic failure path.
- **Timeout/retry:** Google calls: 10 s total; no automatic retry inside the request (user retries the button). **Volume:** login attempts.
- **Failure codes (wire, on redirect only):** `auth_error=google`; the JSON error shape is not used because the browser is navigating.

### 4. `POST /api/password-reset/request`

- **Intent:** ask for a reset email for an address, without revealing whether the address has an admin account.
- **Input:** JSON `{ "email": string }` (trimmed, lowercased; invalid/empty email still follows the generic success path after basic length cap).
- **Output:** `202 { "status": "accepted" }` — identical body, status and timing budget for known admin, unknown address, or configured-mailer failure. If a known admin already has a token created less than 45 seconds ago, no new email is sent but the same `202` is returned (cooldown enforced server-side; the UI's disabled countdown is not the only guard).
- **Processing (known admin):** in one transaction delete prior unused tokens for the admin, insert a new token (`id`, `admin_id`, `sha256(token)`, `created_at`, `expires_at = created_at + 30 min`, `used_at NULL`); after the transaction, send email via Resend `POST https://api.resend.com/emails` with `from=reset_from_email`, `to=[email]`, subject `Reset your FMCP password`, text + HTML containing `<public_base_url>/workspace/reset-password/change?token=<token>`. Sender failure is logged server-side and the response stays `202`.
- **Failures:** `429 too_many_attempts` `{code:"too_many_attempts"}` when the IP/email throttle is exhausted (same response regardless of account existence); `500` only for storage failure (not for unknown email). `400 validation_error` only for malformed JSON, not for an unknown account.
- **Idempotency:** repeated calls inside the 45-second window return `202` and do not send; repeats after cooldown invalidate the previous unused link.
- **Timeout/retry:** handler awaits mail send with a 10 s timeout before returning; reset request volume is low. **Volume:** login-page humans; tolerate bursts via throttle.

Example request: `{"email":"alan.turing@example.com"}`
Example response: `{"status":"accepted"}`

### 5. `POST /api/password-reset/confirm`

- **Intent:** set a new password from a reset link token.
- **Input:** JSON `{ "token": string, "password": string, "confirm_password": string }`.
- **Output:** `200 { "status": "password_updated" }`; clears `fmcp_session` (`Max-Age=0`) on the response because all of the admin's sessions are deleted; `Cache-Control: no-store`.
- **Processing:** validate `password == confirm_password` (client checks too; server rechecks), password policy (≥ 12 chars, digit, symbol), load token by hash, reject if absent/used/expired with one code, load admin, verify new password differs from old hash, then in a transaction: update `admin_users.password_hash`, set `used_at`, delete other reset tokens for the admin, delete all sessions for the admin. Log admin id only.
- **Failures:** `400 validation_error` with fields when password policy fails; `400 reset_token_invalid` `{code:"reset_token_invalid"}` for missing/used/expired/unknown token (same code for all, caller replaces the form with the email step and a notice); `400 password_reused` when the new password matches the current hash (caller shows the error under the first field); `429 too_many_attempts` when throttle exhausted; `500 storage_error`.
- **Idempotency:** not idempotent on success (second use returns `reset_token_invalid`); callers must not retry after a timeout without checking. **Timeout/retry:** < 200 ms local; argon2 dominates.
- **Volume:** low; login-page humans.

Example request: `{"token":"<opaque>","password":"Correct-Horse-42!","confirm_password":"Correct-Horse-42!"}`
Example response: `{"status":"password_updated"}`

## Breaking change rule and check

Producers never remove/rename a response field or change a code's meaning; adding a new code is a documented additive change. The SPA `api()` client already ignores unknown response fields and branches on `error.code` (`ui/src/api/client.ts`). A contract check in the implementation PR should run the handler tests for these operations plus `ui` type checks; no schema-diff tool exists in the repo, so the executable contract is the Rust handler tests listed in `plan.md`. One real past change classified: adding `public_base_url` to `GET /api/me` was additive (old UI ignored it) — not breaking.

## Servers page, catalog, icons and inbound endpoint operations (2026-12-23)

New operations are additive on the existing admin router (`crates/fmcp-server/src/lib.rs`) and the existing inbound mount (`crates/fmcp-server/src/handlers/mount.rs`). Error shape stays `{"error":{"code","message"}}` (`ApiError`). Consumers: the FMCP SPA (servers/admin pages), virtual-key MCP clients (Claude Code, Cursor, VS Code, Codex, or any MCP client). No third-party API consumer exists. Consumers ignore unknown fields; producers never reuse a field name with a new meaning.

### 6. `GET /api/catalog`

- **Intent:** render the Catalogs dialog and prefill Create server from one static, authoritative catalog served by the backend.
- **Input:** none (admin session). Optional query `category` filters server-side; the UI may filter client-side instead.
- **Output:** `200` JSON array; each entry is `{ slug, name, description, blurb, category, transport, url, command, args, auth_mode, auth_detail, endpoint, doc_url, verified_at, configured }`. `category` ∈ `code | docs | design | issues | search`; `auth_detail` is the display string describing the implemented auth mode (e.g. `OAuth 2.1 · per user`, `API key · header CONTEXT7_API_KEY`, `None`), never a value; `endpoint` is the display line (URL, or `command args` for STDIO); `configured` is true when the slug is currently owned in `endpoint_slugs` (server or VMCP). No secrets.
- **Failures:** `500 config_error` if the static catalog failed to initialize (should not happen); caller shows the dialog error with retry. `401 invalid_credentials` when the session is missing.
- **Idempotency:** safe GET. **Timeout/retry:** local SQLite lookup per entry, < 50 ms; the SPA caches for the page lifetime and refetches after create/delete.
- **Volume:** one call per Catalogs open; 8 entries today.

Example request: `GET /api/catalog`
Example response: `[{"slug":"canva","name":"Canva","description":"Design tools: create, edit, and export Canva designs.","blurb":"Design tools: create, edit, and export Canva designs.","category":"design","transport":"streamable_http","url":"https://mcp.canva.com/mcp","command":null,"args":[],"auth_mode":"oauth2_code","auth_detail":"OAuth 2.1 · per user","endpoint":"https://mcp.canva.com/mcp","doc_url":"https://www.canva.dev/docs/apps/mcp","verified_at":"2026-12-09T00:00:00Z","configured":false}]`

### 7. `GET /api/mcp-servers` and `GET /api/mcp-servers/{id}`

- **Intent:** list or read servers for the Straye Servers screen with gateway Base URL, icon reference and live status.
- **Input:** admin session; `{id}` path for one row.
- **Output:** unchanged `ServerView` fields plus `base_url: string | null` (gateway endpoint `<public_base_url>/mcp/<slug>` when `public_base_url` is configured, else null) and `icon_url: string | null` (`<APP_BASENAME>/api/mcp-servers/<id>/icon?v=<sha256-12>` when an icon exists, else null). `auth` remains a secret-free summary. The list never carries icon bytes.
- **Failures:** `401 invalid_credentials`; `404 not_found` for unknown id; `500 storage_error` on DB failure (caller shows load error with retry).
- **Idempotency:** safe GET. **Timeout/retry:** local, < 50 ms for the 5-row list; SPA polls every 5 s.
- **Volume:** one list poll per open Servers page per 5 s; one get per edit open.

Example request: `GET /api/mcp-servers`
Example response: `[{"id":"6f0f6f2e-…","slug":"canva","name":"Canva","transport":"streamable_http","url":"https://mcp.canva.com/mcp","command":null,"args":[],"env_keys":[],"auth_mode":"oauth2_code","auth":{"auth_mode":"oauth2_code","has_api_key":false,"api_key_location":null,"api_key_header":null,"has_oauth_client_secret":false,"oauth_client_id":null,"header_names":[]},"enabled":true,"created_at":"2026-12-23T09:00:00Z","updated_at":"2026-12-23T09:00:00Z","verified_at":null,"status":{"status":"connected","tools":24,"since":"2026-12-23T09:00:10Z"},"base_url":"https://beta-fmcp.acitya.tech/mcp/canva","icon_url":null}]`

### 8. `POST /api/mcp-servers` and `PUT /api/mcp-servers/{id}` (also `PUT /api/mcp-servers/by-slug/{slug}`)

- **Intent:** create or edit an MCP server, including its optional icon, and atomically claim its public endpoint slug.
- **Input:** existing `ServerInput` fields plus `icon?: { mime: "image/svg+xml" | "image/png" | "image/x-icon", data_base64: string } | null`. On create: absent or null = no icon; on update: absent = keep stored icon, `null` = clear icon, object = replace. `slug` `[a-z0-9-]`, 1–40, no leading/trailing dash, no double hyphen, not in reserved set `{sse, messages}`, and not owned by any MCP server or virtual MCP. `icon` decoded bytes ≤ 65536, magic bytes match `mime`, and dimensions square (SVG: square `width`/`height` or square `viewBox`, no `<!DOCTYPE`, no `<script>`, no `on*` attribute, no `foreignObject`, no external `href`/`xlink:href`).
- **Output:** `201` on create / `200` on update with the `ServerView` of §7 including `base_url` and `icon_url`. `PUT by-slug` resolves the current server by its current slug and applies the same body semantics.
- **Failures:** `400 validation_error` with field in the message (`slug`, `name`, `url`, `command`, `auth`, `icon`) for bad syntax, reserved slug (`slug: reserved endpoint segment`), oversized/non-square/non-whitelisted icon (`icon: must be a square SVG, PNG or ICO up to 64 KB`); `409 slug_taken` `{"error":{"code":"slug_taken","message":"`<slug>` is already used by another server."}}` when the slug is owned by an MCP server or a virtual MCP; `404 not_found` for unknown id/slug on update; `500 saved_not_applied` when the DB write succeeded but supervisor notify failed (caller asks retry/restart); `500 storage_error`. Caller shows the message under the slug or icon field, keeps the dialog open.
- **Idempotency:** create is not idempotent (a retry after a lost response returns `409 slug_taken`; caller treats it as already created if the row matches). Update is idempotent for the same body; the slug claim and record write are in one SQLite transaction so a failed write claims nothing.
- **Timeout/retry:** < 100 ms local (SQLite transaction); no automatic retry; caller lets the admin re-submit.
- **Volume:** low; admin edits, a handful per hour.

Example request: `POST /api/mcp-servers`
```json
{"slug":"canva","name":"Canva","transport":"streamable_http","url":"https://mcp.canva.com/mcp","auth_mode":"oauth2_code","auth":{"oauth2":{"client_id":"","client_secret":null,"scopes":[],"authorize_url":null,"token_url":null}},"enabled":true,"icon":{"mime":"image/png","data_base64":"iVBORw0KGgo…"}}
```
Example response (201): `{"id":"6f0f6f2e-…","slug":"canva","name":"Canva","transport":"streamable_http","url":"https://mcp.canva.com/mcp","enabled":true,"status":{"status":"connecting"},"base_url":"https://beta-fmcp.acitya.tech/mcp/canva","icon_url":"/workspace/api/mcp-servers/6f0f6f2e-…/icon?v=9f2c1a7b3e40"}`

### 9. `GET /api/mcp-servers/{id}/icon`

- **Intent:** serve the uploaded icon bytes to the authenticated console only.
- **Input:** admin session; `{id}` path; optional `v` cache-buster ignored server-side.
- **Output:** `200` with the stored bytes, `Content-Type` equal to the stored mime, `ETag: "<sha256>"`, `Cache-Control: private, max-age=31536000, immutable`, `X-Content-Type-Options: nosniff`, and `Content-Security-Policy: default-src 'none'; sandbox` so an SVG cannot run script in the console origin. `304` with matching `If-None-Match`.
- **Failures:** `401 invalid_credentials`; `404 not_found` when the server does not exist or has no icon (caller falls back to platform mark/monogram); `500 storage_error`.
- **Idempotency:** safe GET, immutable per sha. **Timeout/retry:** local, < 10 ms for ≤ 64 KB; browser caches by ETag.
- **Volume:** one fetch per visible server row with an icon after a cache miss; ≤ 64 KB each.

Example request: `GET /api/mcp-servers/6f0f6f2e-…/icon`
Example response: `200`, `Content-Type: image/png`, body = PNG bytes.

### 10. `ANY /mcp` and `ANY /mcp/{slug}` (public inbound gateway)

- **Intent:** expose every granted MCP server and virtual MCP through one union endpoint (`/mcp`), or exactly one by its slug (`/mcp/{slug}`), with the same virtual-key authentication for all upstream transports.
- **Input:** `Authorization: Bearer fmk_…` virtual key; MCP JSON-RPC over Streamable HTTP (`POST /mcp`, `POST /mcp/{slug}`) or legacy SSE (`GET /mcp/sse`, `POST /mcp/messages`, `GET /mcp/{slug}/sse`, `POST /mcp/{slug}/messages`); optional `Mcp-Session-Id` header on follow-up requests.
- **Routing:** host must pass the DNS-rebinding allowlist; key must authenticate; `/mcp` resolves the union of every direct server grant and every granted virtual MCP's rules; `/mcp/{slug}` resolves `slug` through `endpoint_slugs`, then requires a direct `GrantTarget::Server(id)` grant for a server target or a `GrantTarget::Vmcp(id)` grant for a virtual MCP target; a slug in the reserved set cannot exist; target kind selects tool filtering (server: only that server's direct tools; VMCP: only that VMCP's composed tools). Upstream `transport` (`streamable_http`, `sse`, `stdio`) is irrelevant to the public URL: any upstream server is reachable at `/mcp/{slug}` over Streamable HTTP or legacy SSE.
- **Output:** MCP protocol response from the matched tools; a request to `/mcp/{slug}` sees only tools that belong to that target; `tools/list` on `/mcp` returns the union.
- **Failures:** `403 forbidden` (generic) when the host is not allowed, the slug is unknown/ungranted, or the key lacks the target grant — the response never distinguishes "missing" from "ungranted"; `401 invalid_api_key` when the key is missing/invalid/revoked/expired; `403 forbidden` when a session id belongs to another key. Caller fixes the URL or key; no retry on 401/403.
- **Idempotency:** `initialize` and `tools/list` are safe; `tools/call` follows the advertised tool's semantics and may not be idempotent. Session id is bound to the key that created it.
- **Timeout/retry:** auth + slug resolution local, < 10 ms; upstream call bounded by the existing per-call policy; client retry only for transport errors.
- **Volume:** every MCP client request; at most one registry lookup per request.

Example request: `POST /mcp/canva` with `Authorization: Bearer fmk_live_…` and `{"jsonrpc":"2.0","id":1,"method":"tools/list"}`
Example response: `200` with `{"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"__canva__list_designs",…}]}}`; the same request with a key lacking the Canva grant returns `403 {"error":{"code":"forbidden","message":"Forbidden."}}`.

### 11. `POST /api/virtual-mcp` and `PUT /api/virtual-mcp/{id}`

- **Intent:** create or edit a virtual MCP while honouring the shared slug namespace and reserved words.
- **Input:** existing `VmcpInput` (`slug`, `name`, `description`); `slug` must pass `is_valid_slug`, not be in `{sse, messages}`, and not be owned by any virtual MCP or MCP server.
- **Output:** `201`/`200` with the existing `VmcpView`; the slug claim is written in the same SQLite transaction as the row.
- **Failures:** `400 validation_error` for malformed or reserved slug; `409 slug_taken` when an MCP server or another virtual MCP owns the slug; `404 not_found` for unknown id; `500 storage_error`. Caller shows the message under the slug field.
- **Idempotency:** create is not idempotent (retry → `409 slug_taken`); update is idempotent for the same body; failed writes claim nothing.
- **Timeout/retry:** < 50 ms local; no automatic retry.
- **Volume:** low; admin edits.

Example request: `POST /api/virtual-mcp` with `{"slug":"design","name":"Design","description":"Design tools"}`
Example response (201): `{"id":"0a1b…","slug":"design","name":"Design","description":"Design tools","created_at":"2026-12-23T09:10:00Z","updated_at":"2026-12-23T09:10:00Z","tools":[]}`; reusing `canva` returns `409 {"error":{"code":"slug_taken","message":"`canva` is already used by another server."}}`.

## Virtual MCP page, view and lifecycle operations (2026-12-24)

Additive on the same admin router (`crates/fmcp-server/src/lib.rs`). Error shape unchanged (`ApiError`). Consumers: the FMCP SPA (`ui/`) and virtual-key MCP clients. Existing `preview-tools` stays for the virtual-key grants editor. `VmcpView` gains fields only; `enabled`, `base_url`, `server_count`, `tools_exposed`, `tools_total` are additive and old callers ignore them.

### 12. `GET /api/virtual-mcp` and `GET /api/virtual-mcp/{id}`

- **Intent:** list or read virtual MCPs for the Straye Virtual MCP screen with endpoint URL, enabled state, attached-server count and tool counts.
- **Input:** admin session; optional `{id}` path for one row.
- **Output:** `VmcpView` (existing `id`, `slug`, `name`, `description`, `created_at`, `updated_at`, `tools`) plus `enabled: boolean`, `base_url: string | null` (`<public_base_url>/mcp/<slug>` when `public_base_url` is configured, else null), `server_count: integer` (distinct `server_id` in rules; `0` when none), `tools_exposed: integer` (distinct exposed tool names admitted by the VMCP rules across attached servers with a cached snapshot; `0` when disabled), `tools_total: integer` (sum of the attached servers' cached snapshot tool counts; `0` when disabled or snapshot absent). `tools` keeps insertion order of the attached servers; `tools` entries are unchanged.
- **Failures:** `401 invalid_credentials`; `404 not_found` for unknown id; `500 storage_error` (caller shows load error with retry).
- **Idempotency:** safe GET. **Timeout/retry:** local, < 100 ms for 50 rows; SPA polls the list every 5 s while the page is open.
- **Volume:** one list poll per open Virtual MCP page per 5 s; one get per row menu open.

Example request: `GET /api/virtual-mcp`
Example response: `[{"id":"0a1b…","slug":"design","name":"Design and docs","description":"Docs and design tools","created_at":"2026-12-23T09:10:00Z","updated_at":"2026-12-23T09:10:00Z","enabled":true,"base_url":"https://beta-fmcp.acitya.tech/mcp/design","server_count":2,"tools_exposed":41,"tools_total":55,"tools":[{"server_id":"6f0f…","tool_pattern":"*","mode":"include"},{"server_id":"7a1c…","tool_pattern":"*","mode":"include"}]}]`

### 13. `POST /api/virtual-mcp` and `PUT /api/virtual-mcp/{id}` (with atomic rules and partial enable/disable)

- **Intent:** create or edit a virtual MCP, claim/release its slug, save its attached-server rules and enable state in one transaction; or flip `enabled` alone.
- **Input:** `VmcpInput` = `slug?`, `name?`, `description?`, `enabled?: boolean` (default `true` on create; absent keeps stored value on update), `tools?: [{ server_id, tool_pattern, mode: "include" | "exclude" }]` (present = replace the full rule set in the order listed; absent = keep existing rules; `[]` = remove all rules). `slug` passes `is_valid_slug`, is not in `{sse, messages}`, and is not owned by any virtual MCP or MCP server. `tools` entries must reference existing `mcp_servers` rows and have a valid `Pattern` (`*` is the "every fetched tool" include). A partial toggle sends exactly `{ "enabled": boolean }`.
- **Output:** `201` on create / `200` on update with the `VmcpView` of §12. The row write, slug claim/rename, rule replacement and `enabled` update commit in one SQLite transaction; a failure rolls all of them back.
- **Failures:** `400 validation_error` with field in message (`slug`, `name` missing or blank, `description` > 200 chars, `enabled`, `tools`, `server_id`, `tool_pattern`, `mode`; reserved slug `slug: reserved endpoint segment`); `409 slug_taken` `{"error":{"code":"slug_taken","message":"`<slug>` is already used by another server."}}` when owned by either target kind; `404 not_found` for unknown id on update; `500 storage_error`. Caller shows `slug_taken` under the Slug field and `validation_error` under the matching field, keeps the dialog open; a toggle failure restores the previous row state and announces it.
- **Idempotency:** create is not idempotent (retry → `409 slug_taken`; caller treats matching row as created); update is idempotent for the same body; `{enabled: b}` is idempotent for the same `b`; a failed write leaves no partial state (slug, row, rules all unchanged).
- **Timeout/retry:** < 100 ms local (one SQLite transaction); no automatic retry; the toggle re-reads the row on failure.
- **Volume:** low; admin edits and row toggles (handful per hour).

Example request (create): `POST /api/virtual-mcp` with `{"slug":"design","name":"Design and docs","description":"Docs and design tools","enabled":true,"tools":[{"server_id":"6f0f…","tool_pattern":"*","mode":"include"},{"server_id":"7a1c…","tool_pattern":"*","mode":"include"}]}`
Example response (201): `{"id":"0a1b…","slug":"design","name":"Design and docs","description":"Docs and design tools","created_at":"2026-12-24T09:10:00Z","updated_at":"2026-12-24T09:10:00Z","enabled":true,"base_url":"https://beta-fmcp.acitya.tech/mcp/design","server_count":2,"tools_exposed":41,"tools_total":55,"tools":[…]}`.
Example request (disable): `PUT /api/virtual-mcp/0a1b…` with `{"enabled":false}`
Example response (200): `{"id":"0a1b…","slug":"design","name":"Design and docs","enabled":false,"tools_exposed":0,"tools_total":0,…}`. Reusing `canva` returns `409 {"error":{"code":"slug_taken","message":"`canva` is already used by another server."}}`.

### 14. `GET /api/virtual-mcp/{id}/view` (read-only per-server breakdown)

- **Intent:** feed the Straye View dialog: one card per attached server with the tools included and excluded by the VMCP rules, without re-running the matcher in the browser.
- **Input:** admin session; `{id}` path.
- **Output:** `{ vmcp: VmcpView, servers: [{ server_id, server_slug, server_name, status: "ready" | "unavailable", tools_total: integer, included: [raw tool names], excluded: [raw tool names] }] }`. One entry per distinct attached server in attach order. `included` and `excluded` are the upstream's raw tool names, sorted by name; `included.length + excluded.length = tools_total` for `ready` servers; `unavailable` servers carry `included: []`, `excluded: []`, `tools_total: 0` and keep `status: "unavailable"` so the card renders with a retry hint. The sum of `included` across `ready` servers equals §12 `tools_exposed`; every card's `tools_total` sums to §12 `tools_total`.
- **Failures:** `401 invalid_credentials`; `404 not_found` for unknown virtual MCP (caller closes View and shows the list error); `500 storage_error`. A server with no cached snapshot is a `200` with `status: "unavailable"`, not a 500.
- **Idempotency:** safe GET; never writes. **Timeout/retry:** local, < 100 ms for 12 attached servers; the View dialog retries only on explicit user action.
- **Volume:** one GET per View open or per card "Retry".

Example request: `GET /api/virtual-mcp/0a1b…/view`
Example response: `{"vmcp":{"id":"0a1b…","slug":"design","name":"Design and docs","enabled":true,"base_url":"https://beta-fmcp.acitya.tech/mcp/design","server_count":2,"tools_exposed":41,"tools_total":55,"tools":[…]},"servers":[{"server_id":"6f0f…","server_slug":"canva","server_name":"Canva","status":"ready","tools_total":24,"included":["list_designs","…14 names"],"excluded":["delete_design","…10 names"]},{"server_id":"7a1c…","server_slug":"notion","server_name":"Notion","status":"ready","tools_total":31,"included":["search_pages","…27 names"],"excluded":["archive_page","…4 names"]}]}`

### 15. `ANY /mcp` and `ANY /mcp/{slug}` — disabled virtual MCP amendment to §10

- **Intent:** make a disabled virtual MCP unreachable on the public gateway while keeping its slug and grants.
- **Input:** unchanged from §10. Additionally, `/mcp/{slug}` resolving to a `vmcp` target whose `virtual_mcps.enabled = false` is treated as unavailable; `/mcp` skips granted virtual MCPs with `enabled = false` when composing the union.
- **Output:** `/mcp` lists only tools from granted enabled virtual MCPs and granted enabled servers; a disabled VMCP contributes zero tools but does not fail the union. `/mcp/{slug}` for a disabled VMCP returns the same generic body as unknown/ungranted.
- **Failures:** `403 forbidden` `{"error":{"code":"forbidden","message":"Forbidden."}}` for a disabled VMCP on `/mcp/{slug}`, indistinguishable from unknown slug, ungranted key or disabled server; `401 invalid_api_key` unchanged; a disabled VMCP never returns `404`. Re-enabling restores `/mcp/{slug}` and union membership on the next request without re-granting.
- **Idempotency / Timeout / Volume:** unchanged from §10; one `get_vmcp` row read already performed during resolution now also checks `enabled`.

Example request: `POST /mcp/design` with `Authorization: Bearer fmk_live_…` and `{"jsonrpc":"2.0","id":1,"method":"tools/list"}` while `design` is disabled
Example response: `403 {"error":{"code":"forbidden","message":"Forbidden."}}`. After `PUT /api/virtual-mcp/0a1b…` with `{"enabled":true}`, the same request returns `200` with the VMCP's composed tools in `result.tools`.

## Virtual Keys page, create/edit, rotate and view operations (2026-12-24)

Additive on the same admin router (`crates/fmcp-server/src/lib.rs`), except the one breaking change called out in §17 (create now requires grants and an expiry preset) and the removal of `GET/PUT /api/virtual-keys/{id}/grants` (§22). Error shape unchanged (`ApiError`). Consumers: the FMCP SPA (`ui/src/pages/VirtualKeys.tsx`), the `.verify` drives (`.verify/drive/keys-and-mcp.mjs`) and the route/acceptance tests. There is no third-party consumer. Consumers ignore unknown response fields; producers never reuse a field name with a new meaning. `VirtualKeyView` gains fields only; `display_id` keeps its UUID-derived, non-secret meaning (ADR-008).

### 16. `GET /api/virtual-keys`

- **Intent:** render the Straye Virtual Keys table: name with meta, mask, created, expires, status, the two grant summaries and the row menu, from one list call.
- **Input:** admin session, no parameters.
- **Output:** `200` JSON array of `VirtualKeyView`: existing `id`, `name`, `display_id`, `created_at`, `expires_at`, `revoked_at`, `last_used_at` plus `status: "active" | "expired" | "revoked"` (computed server-side, one definition for table and menu: `revoked` when `revoked_at` is set, else `expired` when `expires_at <= now`, else `active`), `expiry_preset: "30d" | "90d" | "1y" | "never" | null` (`null` for a pre-`0015` custom expiry), `created_by_email: string | null`, `rotation_count: integer`, `rotated_from_id: string | null`, and `grants_summary: { server_ids: string[], vmcp_ids: string[], scoped_rows: integer }` (distinct targets; `scoped_rows` counts stored grants with a `server_id` scope or a `tool_pattern`). The response never carries a token, a token tail or any hash.
- **Failures:** `401 invalid_credentials`; `500 storage_error` (caller shows the load error with retry).
- **Idempotency:** safe GET. **Timeout/retry:** local SQLite, < 50 ms for 200 rows; the SPA polls every 5 s while the page is open.
- **Volume:** one poll per open Virtual Keys page per 5 s.

Example request: `GET /api/virtual-keys`
Example response: `[{"id":"4d9a…","name":"Design ops","display_id":"fmk_…4f2a","created_at":"2026-12-10T08:00:00Z","expires_at":"2027-03-10T08:00:00Z","revoked_at":null,"last_used_at":"2026-12-24T07:12:00Z","status":"active","expiry_preset":"90d","created_by_email":"alan@example.com","rotation_count":0,"rotated_from_id":null,"grants_summary":{"server_ids":["6f0f…"],"vmcp_ids":["0a1b…"],"scoped_rows":0}}]`

### 17. `POST /api/virtual-keys` (atomic key + expiry preset + grants)

- **Intent:** create a usable key in one request, the way the Straye Create dialog collects it: name, how long it lives, and what it may reach.
- **Input:** JSON `{ "name": string, "expiry_preset": "30d" | "90d" | "1y" | "never", "grants": [{ "target_kind": "server" | "vmcp", "target_id": string, "server_id"?: string, "tool_pattern"?: string, "mode": "all" | "include" | "exclude" }] }`. `name` trimmed, 1–60 chars. `expiry_preset` maps to `expires_at = now + 30 days | 90 days | 1 year` (UTC, computed server-side) or `null` for `never`. `grants` must hold at least one valid entry and is validated exactly as §22's old `PUT .../grants` validated it (target exists, server target scopes only to itself, VMCP scope is a member server, `mode` and `tool_pattern` valid). The owner email is taken from the session (`AuthedAdmin.email`), never from the body.
- **Output:** `201` `{ …VirtualKeyView, "token": "fmk_…" }` with `Cache-Control: no-store`. The key row, its `expiry_preset`, its owner and every grant row are written in one `BEGIN IMMEDIATE` transaction.
- **Failures:** `400 validation_error` with the field in the message (`name`, `expiry_preset`, `grants` empty or invalid, `target_id` unknown server/virtual mcp, `server_id` scope, `mode`, `tool_pattern`); `401 invalid_credentials`; `500 storage_error` with no key row and no grant rows written. Caller shows the message under the matching field and keeps the dialog open.
- **Idempotency:** not idempotent; a retry after a lost response creates a second key. The UI disables `Create key` while the request is in flight and never retries automatically. **Timeout/retry:** < 100 ms local, one transaction.
- **Volume:** low; admin creates, a handful per hour.

Example request: `POST /api/virtual-keys` with `{"name":"Design ops","expiry_preset":"90d","grants":[{"target_kind":"server","target_id":"6f0f…","server_id":"6f0f…","mode":"all"},{"target_kind":"vmcp","target_id":"0a1b…","mode":"all"}]}`
Example response (201): `{"id":"4d9a…","name":"Design ops","display_id":"fmk_…4f2a","created_at":"2026-12-24T09:00:00Z","expires_at":"2027-03-24T09:00:00Z","revoked_at":null,"last_used_at":null,"status":"active","expiry_preset":"90d","created_by_email":"alan@example.com","rotation_count":0,"rotated_from_id":null,"grants_summary":{"server_ids":["6f0f…"],"vmcp_ids":["0a1b…"],"scoped_rows":0},"token":"fmk_…"}`. The same body with `"grants":[]` returns `400 {"error":{"code":"validation_error","message":"validation error: grants: at least one server or virtual mcp"}}` and writes nothing.

### 18. `GET /api/virtual-keys/{id}` (detail with the stored grant rows)

- **Intent:** seed the Edit dialog with what is actually stored (name, preset, owner, expiry) and hand the stored grant rows to the read-only View grants dialog, replacing `GET .../grants`.
- **Input:** admin session; `{id}` path.
- **Output:** `200` `{ "key": VirtualKeyView, "grants": StoredGrant[] }`. `StoredGrant` keeps the existing read-back shape (`target: { "Server": id } | { "Vmcp": id }`, optional `server_id`, `tool_pattern: string | null`, `mode`), so the UI mapper `grantWireToGroups` reads it unchanged.
- **Failures:** `401 invalid_credentials`; `404 not_found` for an unknown id (caller closes the dialog and shows the list error); `500 storage_error`.
- **Idempotency:** safe GET. **Timeout/retry:** local, < 50 ms.
- **Volume:** one per Edit or View grants open.

Example request: `GET /api/virtual-keys/4d9a…`
Example response: `{"key":{"id":"4d9a…","name":"Design ops","status":"active","expiry_preset":"90d","rotation_count":0,"…":""},"grants":[{"target":{"Server":"6f0f…"},"server_id":"6f0f…","tool_pattern":null,"mode":"all"},{"target":{"Vmcp":"0a1b…"},"tool_pattern":"search_*","mode":"include"}]}`

### 19. `GET /api/virtual-keys/{id}/view` (read-only View grants)

- **Intent:** answer the menu's View grants with names and reach, never with a write, and never with a token.
- **Input:** admin session; `{id}` path.
- **Output:** `200` `{ "key": VirtualKeyView, "servers": [{ "id", "name", "slug", "enabled": boolean, "tools": { "all": boolean, "include": [string], "exclude": [string] } }], "vmcps": [{ "id", "name", "slug", "enabled": boolean, "tools": { … } }] }`. One entry per distinct granted target in first-seen grant order; `tools.all = true` when the target carries a pattern-less `all` grant and both lists are empty. Names and slugs resolve through `fmcp-store`; a target row that no longer exists is reported as `name: null`, `slug: null`, `enabled: false` and kept, so a stale grant is visible instead of silently vanishing.
- **Failures:** `401 invalid_credentials`; `404 not_found`; `500 storage_error`.
- **Idempotency:** safe GET, never writes. **Timeout/retry:** local, < 100 ms for 50 targets.
- **Volume:** one per View grants open.

Example request: `GET /api/virtual-keys/4d9a…/view`
Example response: `{"key":{"id":"4d9a…","name":"Design ops","status":"active"},"servers":[{"id":"6f0f…","name":"Canva","slug":"canva","enabled":true,"tools":{"all":true,"include":[],"exclude":[]}}],"vmcps":[{"id":"0a1b…","name":"Design and docs","slug":"design","enabled":true,"tools":{"all":false,"include":["search_*"],"exclude":[]}}]}`

### 20. `PUT /api/virtual-keys/{id}` (atomic edit)

- **Intent:** edit name, expiry preset and grants of one key from the same dialog that created it.
- **Input:** JSON with any of `name`, `expiry_preset`, `grants` (full replacement of the stored set when present, at least one entry). Absent field = keep stored value. `expires_at` is recomputed only when the key is Active **and** `expiry_preset` differs from the stored preset; re-sending the stored preset keeps the existing absolute `expires_at` (a save never extends a lifetime). The server replaces the grant rows with the sent set; the UI keeps the stored rows of a target that stays checked (see `ADR-010`).
- **Output:** `200` `VirtualKeyView` (no token). Row update and grant replacement commit in one transaction.
- **Failures:** `400 validation_error` (`name`, `expiry_preset`, `grants` invalid or empty); `404 not_found`; `409 key_not_active` `{"error":{"code":"key_not_active","message":"This key is expired or revoked; its expiry and grants cannot be edited."}}` when `name`/`expiry_preset`/`grants` would change on a non-Active key (the caller keeps the dialog open and offers Create or Rotate); `401`; `500 storage_error` with nothing changed.
- **Idempotency:** idempotent for the same body. **Timeout/retry:** < 100 ms local.
- **Volume:** low; admin edits.

Example request: `PUT /api/virtual-keys/4d9a…` with `{"name":"Design ops (laptop)","expiry_preset":"1y","grants":[{"target_kind":"server","target_id":"6f0f…","server_id":"6f0f…","mode":"all"}]}`
Example response (200): `{"id":"4d9a…","name":"Design ops (laptop)","expires_at":"2027-12-24T09:00:00Z","expiry_preset":"1y","status":"active","grants_summary":{"server_ids":["6f0f…"],"vmcp_ids":[],"scoped_rows":0},"…":""}`

### 21. `POST /api/virtual-keys/{id}/rotate` (replacement, old key revoked immediately)

- **Intent:** replace a live credential in one action: mint a key with the same name, expiry and grants, then revoke the old one at once (ADR-009).
- **Input:** admin session; `{id}` path; empty body. The key must be `active`.
- **Processing:** one `BEGIN IMMEDIATE` transaction: conditional `UPDATE virtual_keys SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)` (one winner under concurrency, otherwise `409`); insert the replacement with the same `name`, `expiry_preset` and absolute `expires_at` (never → `NULL`), `created_by_email = session email`, `rotation_count = old + 1`, `rotated_from_id = old.id`, a fresh `generate_virtual_key()` token and its SHA-256 hash; copy every `virtual_key_grants` row of the old key to the replacement.
- **Output:** `201` `{ …VirtualKeyView, "token": "fmk_…" }` with `Cache-Control: no-store`. The old row stays listed as `revoked`; its `rotated_from_id` stays `null` and the replacement points back through `rotated_from_id`.
- **Failures:** `404 not_found`; `409 key_not_active` when the key is revoked or expired; `401 invalid_credentials`; `500 storage_error` with the old key still active (rollback). Caller shows the message and keeps the row unchanged.
- **Idempotency:** not idempotent; a retry rotates the replacement again. The UI never retries automatically and asks for confirmation before the first call. **Timeout/retry:** < 100 ms local, one transaction.
- **Volume:** low; admin rotates a leaked or lost key.

Example request: `POST /api/virtual-keys/4d9a…/rotate`
Example response (201): `{"id":"8b21…","name":"Design ops","display_id":"fmk_…8b21","expires_at":"2027-03-10T08:00:00Z","expiry_preset":"90d","status":"active","rotation_count":1,"rotated_from_id":"4d9a…","grants_summary":{"server_ids":["6f0f…"],"vmcp_ids":["0a1b…"],"scoped_rows":1},"token":"fmk_…"}`. A second call on `4d9a…` returns `409 {"error":{"code":"key_not_active","message":"This key is expired or revoked; its expiry and grants cannot be edited."}}`.

### 22. `DELETE /api/virtual-keys/{id}` (unchanged) and the removed grants routes

- **Intent:** revoke in place, keeping the row for audit, as today.
- **Input / Output / Failures:** unchanged: `204` on success, `404 not_found` for an unknown id, `401 invalid_credentials`, `500 storage_error`. Revoking an already revoked key is `204` and keeps the first `revoked_at` (idempotent).
- **Removed:** `GET /api/virtual-keys/{id}/grants` and `PUT /api/virtual-keys/{id}/grants` are superseded by §18 (read) and §20 (write). This is a breaking removal for the SPA, the `.verify` drives and the route tests, which are updated in the same implementation change; no third-party consumer exists (the admin router is session-guarded and only the SPA calls it).
- **Breaking-change classification:** `POST /api/virtual-keys` gaining required `expiry_preset` and `grants` is breaking (old bodies are rejected); `GET /api/virtual-keys` gaining fields is additive; removing the grants routes is breaking for the same SPA-only consumer set. Both are accepted because the producer and consumer ship in one binary.

## Dashboard, Logs and gateway telemetry operations (2026-12-25)

### 23. `GET /api/events` (Logs list, totals, facets and gateway fields)

- **Intent:** feed the Straye Logs screen in one call: newest-first rows for one UTC day, exact totals and cross-filtered facet counts for the three filter menus. Zero rows is a normal `200` envelope, never an error or a populated table.
- **Input:** admin session. Query: `limit` (default 100, clamped to 1..1000; `0` or non-numeric → 400), `level` (`debug|info|warn|error`), `source` (`server:<id>`, `vmcp:<id>`, `union`, `gateway`), `virtual_key_id` (key id string), `day` (optional `YYYY-MM-DD`, default the current UTC day). Legacy `server_id=<id>` is accepted and equals `source=server:<id>`; when both `source` and `server_id` are given and disagree → `400 invalid_filter`. Unknown query params are ignored.
- **Output (200):**
  `{ "day": "2026-12-25", "total": 10, "filtered_total": 10, "items": [EventView], "facets": { "level": {"debug":0,"info":4,"warn":2,"error":4}, "source": [{"source":"server:<id>","count":3}], "virtual_key": [{"id":"<key id>","display_id":"fmk_…4f2a","count":5}] } }`
  - `EventView`: `{ id, at, level, kind, server_id, vmcp_id, endpoint, virtual_key_id, virtual_key_display_id, duration_ms, outcome, message, detail }`; `level` ∈ `debug|info|warn|error`, `kind` ∈ `lifecycle|gateway`, `endpoint` ∈ `server|vmcp|union|null`, `outcome` ∈ `ok|error|null`.
  - `items`: rows of `day` matching every active filter, newest first (`at DESC, id DESC`), capped at `limit`. `filtered_total`: count of rows matching every active filter in `day` (before `limit`). `total`: count of rows in `day` with no filters.
  - `facets.level`: all four keys always present (0 when none), each counting rows in `day` matching `source`, `virtual_key_id` and `day` (ignores the level filter).
  - `facets.source`: the option set is every source present in `day` (all rows, any filter); each count is rows in `day` matching `level`, `virtual_key_id` (ignores the source filter). Source bucket precedence: `server:<id>` when `server_id` non-null; else `vmcp:<id>` when `vmcp_id` non-null; else `union` when `endpoint='union'`; else `gateway`.
  - `facets.virtual_key`: options are every distinct `virtual_key_id` present in `day` (rows with a key), with its `display_id` (the newest row's snapshot for that id); counts match `level`, `source` (ignores the key filter). Rows without a key are not an option (`All keys` covers them).
  - The label is `virtual_key_display_id` only; no token, hash or tail appears anywhere in the response.
  - Client-side search is not a server filter: the SPA narrows `items` by message text, and the top-bar count reads `<shown> of <filtered_total>`.
- **Failures:** `400 invalid_level` (`level must be one of: debug, info, warn, error.`), `400 invalid_limit`, `400 invalid_day` (`day must be YYYY-MM-DD.`), `400 invalid_source` (`source must be server:<id>, vmcp:<id>, union or gateway.`), `400 invalid_filter`, `401 unauthorized`, `500 storage_error`.
- **Idempotency:** safe, read-only `GET`; polling is idempotent.
- **Timeout and retry:** local SQLite; target < 50 ms for a 20k-row day and 1000-row limit. SPA polls every 10 s (5 s while Live is on); a timeout leaves the last rows and retries on the next tick.
- **Volume:** one poll per open Logs tab; four aggregate queries per poll (items, totals, three facet queries) covered by `idx_events_kind_at` / `idx_events_at`.
- **Example request:** `GET /api/events?level=error&limit=100`
- **Example response:** `{"day":"2026-12-25","total":10,"filtered_total":2,"items":[{"id":42,"at":"2026-12-25T14:02:31Z","level":"error","kind":"gateway","server_id":"srv-canva","vmcp_id":null,"endpoint":"union","virtual_key_id":"key-1","virtual_key_display_id":"fmk_…4f2a","duration_ms":312,"outcome":"error","message":"tools/call failed: upstream returned 502","detail":null}],"facets":{"level":{"debug":0,"info":4,"warn":2,"error":2},"source":[{"source":"server:srv-canva","count":0},{"source":"server:srv-notion","count":2}],"virtual_key":[{"id":"key-1","display_id":"fmk_…4f2a","count":2}]}}`

### 24. `GET /api/dashboard/summary` (four stat cards)

- **Intent:** fill the Straye Dashboard stat cards from live registry state and today's gateway telemetry without the browser loading every row or summing paginated events.
- **Input:** admin session; no parameters.
- **Output (200):**
  `{ "servers": {"total":12,"healthy":10,"degraded":2}, "virtual_mcp": {"total":3,"tools":27,"upstreams":5}, "virtual_keys": {"total":4,"expiring_this_week":1}, "requests_today": {"total":18402,"p95_ms":38,"errors":4,"error_rate":0.0002} }`
  - `servers`: `total` = rows in `mcp_servers`; `healthy` = rows whose supervisor status is `Connected`; `degraded = total - healthy` (includes disabled, connecting, reconnecting, needs_reauth and failed).
  - `virtual_mcp`: `total` = rows in `virtual_mcps`; `tools` = sum of exposed tools across enabled virtual MCPs from cached tool snapshots (disabled contribute 0); `upstreams` = number of distinct MCP servers attached by rules of enabled virtual MCPs.
  - `virtual_keys`: `total` = rows in `virtual_keys` (all statuses); `expiring_this_week` = Active keys with `now < expires_at <= now + 7 days` (keys with `expires_at = NULL` never count).
  - `requests_today`: gateway rows (`kind = 'gateway'`) with `at` in the current UTC day: `total` = count; `p95_ms` = nearest-rank p95 of `duration_ms` rounded to the nearest integer ms (`null` when `total = 0`); `errors` = `outcome = 'error'`; `error_rate` = `errors / total` (0 when `total = 0`). Lifecycle rows never count.
  - Server `p95_ms` is `null` when there are no requests. UI formats: value `18,402` (locale comma), meta `p95 38ms · 0.02% errors` (`p95 — · 0.00% errors` when null).
- **Failures:** `401 unauthorized`, `500 storage_error`.
- **Idempotency:** safe, read-only `GET`.
- **Timeout and retry:** local SQLite + in-memory supervisor maps; target < 100 ms. SPA polls every 10 s; a failed poll keeps the last values and shows an inline retry on the next tick.
- **Volume:** one poll per open Dashboard tab; no per-request write.
- **Example request:** `GET /api/dashboard/summary`
- **Example response (empty install):** `{"servers":{"total":0,"healthy":0,"degraded":0},"virtual_mcp":{"total":0,"tools":0,"upstreams":0},"virtual_keys":{"total":0,"expiring_this_week":0},"requests_today":{"total":0,"p95_ms":null,"errors":0,"error_rate":0}}`

### 25. `ANY /mcp` and `ANY /mcp/{slug}` — gateway telemetry amendment to §10 and §15

- **Intent:** record one gateway request event per authenticated MCP request so the Logs VIRTUAL KEY column and the Dashboard `Requests today` card read real, key-attributed traffic. Status codes, headers, bodies and transports are unchanged.
- **Recorded:** for every authenticated `initialize`, `tools/list` and `tools/call` handled on `/mcp` (union) or `/mcp/{slug}` (server or virtual MCP) — streamable or legacy SSE — exactly one row with `kind = 'gateway'`, `virtual_key_id`, `virtual_key_display_id` (the key's `display_id` snapshot), `endpoint` (`server|vmcp|union`), target ids (`server_id` for the server that served the call or the endpoint; `vmcp_id` for a VMCP-originated path/rejection), `duration_ms` measured around the method body, `outcome` (`ok`/`error`), `level`, and `message`:
  | Method / result | Level | Outcome | Message |
  |---|---|---|---|
  | `initialize` ok | debug | ok | `initialize` |
  | `tools/list` ok (n tools) | debug | ok | `tools/list (<n> tools)` |
  | `tools/call` ok | info | ok | `tools/call <exposed-name> completed` |
  | `tools/list` / `tools/call` fails upstream (`client_rpc_error`) | error | error | `tools/list failed: <category>` / `tools/call failed: <category>` where category is the stable `UpstreamError` class (`upstream unavailable`, `upstream authorization required`, `upstream protocol error`, `upstream configuration error`) — never raw upstream text |
  | `tools/call` name not visible on `/mcp` or `/mcp/{server}` | warn | error | `tool not listed: <requested-name>` |
  | `tools/call` name not visible on `/mcp/{vmcp}` and the VMCP's rules excluded or don't include it | warn | error | `tool excluded by rules: <requested-name>` with `vmcp_id` = the VMCP |
  | post-auth `403 forbidden` (slug unknown, ungranted, disabled VMCP) | warn | error | `request rejected: forbidden`, `server_id`/`vmcp_id` as resolved if any |
- **Not recorded:** `401 invalid_api_key` (no trusted key identity), host-not-allowed rejections, and aborted/disconnected SSE reads. `405`/`404` transport errors are not MCP requests.
- **Delivery:** emission uses the bounded queue (`try_send`, capacity 1024) and is never awaited by the request path; a full queue drops the event, increments a counter and logs a warning. A failed write never changes the MCP response.
- **Failures added:** none on the wire; the only observable effect under pressure is a dropped telemetry row.
- **Idempotency:** one request produces one row; MCP retries produce their own rows.
- **Timeout and retry:** emission adds no await on the response; the writer retries the batch on the next tick after a SQLite error.
- **Volume:** one row per MCP request; at 20k requests/day ~16 MB/day of rows before retention pruning.
- **Example:** a `tools/call` `__design__list_designs` through `/mcp/design` served by server `srv-canva` returns 200 and writes `{"kind":"gateway","level":"info","server_id":"srv-canva","vmcp_id":null,"endpoint":"vmcp","virtual_key_id":"key-1","virtual_key_display_id":"fmk_…4f2a","duration_ms":41,"outcome":"ok","message":"tools/call __design__list_designs completed"}`; the next `GET /api/events` for the day returns it and `facets.virtual_key` counts it under `key-1`.

### 26. `GET /api/me` and the client origin rule (UI-only amendment; no wire change)

- **Intent:** make `public_base_url` the sole deployment origin authority in the client and remove the base URL override from the UI.
- **Input:** admin session, unchanged (`GET /api/me`). The response keeps `{ "email": ..., "public_base_url": string | null }`; no override field exists or is added.
- **Output / client rule:** the SPA resolves the origin once as `trimEnd(public_base_url ?? window.location.origin)`; there is no input, query parameter, localStorage key or function argument that can override it. Every endpoint cell, OAuth callback preview and Connect panel snippet uses that resolved origin.
- **Connect configuration contract:** the Dashboard Connect panel renders exactly four blocks with these shapes against `<base>` = resolved origin: Claude Code (`shell`, `claude mcp add --transport http 'fmcp' '<base>/mcp' --header "Authorization: Bearer fmk_<your-virtual-key>"`), Cursor (`~/.cursor/mcp.json`, JSON `mcpServers.fmcp` with `url` + `headers.Authorization`), VS Code (`.vscode/mcp.json`, JSON `servers.fmcp` with `type: "http"`, `url`, `headers.Authorization`), Codex (`~/.codex/config.toml`, TOML `[mcp_servers.fmcp]` with `url` and `bearer_token_env_var = "FMCP_TOKEN"` plus the two export comment lines). The placeholder `fmk_<your-virtual-key>` is part of the copied text; no real token is ever inserted.
- **Failures:** unchanged (`401` when unauthenticated); clipboard write failure shows `Copy failed` without altering the code text or layout width.
- **Idempotency / timeout / volume:** unchanged; one `/api/me` read per session as today.
- **Breaking-change classification:** `GET /api/events` changing from a bare array to the envelope in §23 is breaking for its only consumer, the bundled SPA, and ships in the same binary; `level` values are additive (`debug`); §24 is additive; §25 and §26 change no wire shape; removing the `override` argument from `resolveBaseUrl` is internal UI cleanup covered by the typecheck and the call-site grep.

## Multi-account account operations (2027-01-01)

New operations are additive on the existing admin router and inbound mount. Error shape stays `{"error":{"code","message"}}` (`ApiError`); `validation_error` messages name the offending field. Account views never carry sealed credentials: only `has_*` summaries and `env_keys`. Consumers ignore unknown fields; producers never reuse a field name with a new meaning. Existing `/mcp` and `/mcp/<slug>` paths, session cookies, hash-only keys and the single `endpoint_slugs` registry are unchanged.

### 27. `GET /api/mcp-servers/{id}/accounts` and `GET /api/mcp-servers/{id}/accounts/{account_id}`

- **Intent:** list or read the accounts of one MCP server for the Servers Accounts dialog and account grant/rule pickers.
- **Input:** admin session; server `{id}`; optional `{account_id}` path.
- **Output:** `200` array (list) or single `AccountView`: `{ id, server_id, name, handle, email, is_primary, enabled, status, oauth, created_at, updated_at }` where `status` ∈ `connected | connecting | reconnecting | needs_reauth | unavailable | disabled`, `oauth` is `null` or `{ configured: true, client_id: string | null, has_client_secret: bool, authorize_url: string | null, token_url: string | null, scopes: string[] }` (never a secret value, access token or refresh token). `email` is `null` when absent. List order is primary first then `created_at, id`.
- **Failures:** `401 invalid_credentials`; `404 not_found` for an unknown server or an account not belonging to that server; `500 storage_error`.
- **Idempotency:** safe GET. **Timeout/retry:** local SQLite + supervisor map, < 50 ms; SPA refetches after account mutations and on the 5 s server poll.
- **Volume:** one call per Accounts dialog open and per account picker load.
- **Example request:** `GET /api/mcp-servers/6f0f6f2e-…/accounts`
- **Example response:** `[{"id":"a1b2c3d4-…","server_id":"6f0f6f2e-…","name":"Canva work","handle":"k7m2p9x4","email":"work@example.com","is_primary":true,"enabled":true,"status":"connected","oauth":{"configured":true,"client_id":"canva-client-1","has_client_secret":true,"authorize_url":null,"token_url":null,"scopes":[]},"created_at":"2027-01-01T08:00:00Z","updated_at":"2027-01-01T08:00:00Z"}]`

### 28. `POST /api/mcp-servers/{id}/accounts`

- **Intent:** add a credential identity to an existing auth-bearing server; the first vertical slice an admin uses.
- **Input:** admin session; `{id}` server; JSON `{ name: string, email?: string | null, enabled?: bool, auth?: AuthConfig, env?: Record<string,string> }`. `name` is required and non-empty after trim; `handle` is never accepted (server-derived); `auth`/`env` are sealed into the account row and never echoed back. A server whose `auth_mode` is `none` rejects a second account; api_key, oauth2_code, oauth2_client_credentials and stdio env servers accept up to N accounts.
- **Output:** `201 AccountView` with `is_primary: false`, a generated immutable handle and `status: connecting` (or `disabled` when `enabled: false`). No secret appears in the body. Server create/update keeps the primary account's sealed `auth`/`env` mirrored from the legacy fields during the expand phase.
- **Failures:** `400 validation_error` with field in the message (`name` missing/empty; `auth` invalid for the server's auth mode; `account: no-auth servers support a single account`); `401 invalid_credentials`; `404 not_found` for an unknown server; `500 storage_error`; `500 saved_not_applied` when the row is saved but the supervisor notification fails.
- **Idempotency:** not idempotent (each call creates a new account with a new id/handle). **Timeout/retry:** < 100 ms local; no automatic retry.
- **Volume:** low; admin edits.
- **Example request:** `POST /api/mcp-servers/6f0f6f2e-…/accounts` `{"name":"Canva personal","email":"me@example.com","auth":{"api_key":"sk-live-…","header_name":"Authorization","location":"header"}}`
- **Example response (201):** `{"id":"b7c8d9e0-…","server_id":"6f0f6f2e-…","name":"Canva personal","handle":"q3w8r2t6","email":"me@example.com","is_primary":false,"enabled":true,"status":"connecting","oauth":null,"created_at":"2027-01-01T08:05:00Z","updated_at":"2027-01-01T08:05:00Z"}`

### 29. `PUT /api/mcp-servers/{id}/accounts/{account_id}` and `DELETE /api/mcp-servers/{id}/accounts/{account_id}`

- **Intent:** rename, toggle, re-credential or remove one account without touching its siblings; the primary account cannot be deleted.
- **Input:** update body `{ name?, email?: string | null, enabled?, auth?, env?, clear_oauth2? }` (absent fields keep stored values; `auth`/`env` replace sealed values; `handle` is immutable and rejected if supplied). Delete takes no body.
- **Output:** `200 AccountView` on update; `204` on delete. Deleting an account stops its supervisor, removes its grants/rules and cascades its OAuth row; other accounts keep running. Disabling (`enabled: false`) stops only that account and keeps its data and grants.
- **Failures:** `400 validation_error` (`handle: immutable`, empty `name`, bad `auth`); `401 invalid_credentials`; `404 not_found` for unknown server/account; `409 primary_account` when deleting the primary account; `500 storage_error`; `500 saved_not_applied` on update when supervisor notify fails.
- **Idempotency:** update is idempotent for the same body; deleting an already deleted account returns `404`. **Timeout/retry:** < 100 ms; no automatic retry.
- **Volume:** low; admin edits.
- **Example request:** `PUT /api/mcp-servers/6f0f6f2e-…/accounts/b7c8d9e0-…` `{"name":"Canva personal (main)","enabled":true}`
- **Example response (200):** `{"id":"b7c8d9e0-…","server_id":"6f0f6f2e-…","name":"Canva personal (main)","handle":"q3w8r2t6","email":"me@example.com","is_primary":false,"enabled":true,"status":"connected","oauth":null,"created_at":"2027-01-01T08:05:00Z","updated_at":"2027-01-01T08:10:00Z"}`

### 30. `POST /api/mcp-servers/{id}/accounts/{account_id}/oauth/authorize`, `POST /api/oauth/complete` and `GET /api/oauth/callback` (per-account amendment)

- **Intent:** authorize or reauthorize one account's OAuth client without fanning out to sibling accounts; the existing server-level authorize route resolves to the primary account for compatibility.
- **Input:** admin session; `POST .../accounts/{account_id}/oauth/authorize` no body (or `{ authorize_url?, token_url?, scopes? }` to register that account's client); `POST /api/oauth/complete` `{ url }`; `GET /api/oauth/callback?code=&state=`. The flow state carries `account_id` (encrypted pending state) and is bound to the initiating admin. `client_id`/`client_secret` are per account.
- **Output:** authorize → `200 { "authorize_url": string, "account_id": string }`; complete → `200 { "status": "complete", "account_id": string }`; callback → `302 /workspace/servers?reauth=ok` (or `?reauth=saved_not_applied`). Reauthorizing an existing account updates that same `account_id`/`handle` in place and writes only that account's credential row.
- **Failures:** `400 validation_error` (`auth_mode: authorization is only available for oauth2_code servers`, bad pasted URL/state); `401 invalid_credentials`; `403 forbidden` for wrong admin/unknown or stale state; `404 not_found` for unknown account; `500 saved_not_applied` when token saved but reconnect failed; `500 storage_error`.
- **Idempotency:** authorize starts a new pending flow per call; complete/callback consumes a state once (replay fails); reauthorize never creates an account. **Timeout/retry:** provider exchange uses the existing 10 s timeout; no automatic retry.
- **Volume:** low; one flow per account authorization.
- **Example request:** `POST /api/mcp-servers/6f0f6f2e-…/accounts/b7c8d9e0-…/oauth/authorize`
- **Example response:** `{"authorize_url":"https://auth.example.com/authorize?state=…&code_challenge=…","account_id":"b7c8d9e0-…"}`

### 31. `GET /api/mcp-servers` and `GET /api/mcp-servers/{id}` — account summary amendment to §7

- **Intent:** show account count and aggregate health on each server row without a second request per row.
- **Input:** admin session; optional `{id}`. No query change.
- **Output:** existing `ServerView` fields plus `account_count: number`, `accounts: AccountSummary[]` where `AccountSummary = { id, name, handle, is_primary, enabled, status }` (no email, no secrets), and `status` on the server is the aggregate: `needs_reauth` only when every enabled account needs reauth or the single-account legacy path says so; one account's `needs_reauth` never marks a healthy sibling or the whole server as `needs_reauth`; a disabled account is not counted as healthy. `auth` stays the secret-free summary of the primary account during expand.
- **Failures:** unchanged from §7 (`401`, `404`, `500 storage_error`).
- **Idempotency:** safe GET. **Timeout/retry:** local, < 50 ms for the 5-row list; SPA polls every 5 s.
- **Volume:** one list poll per open Servers page per 5 s.
- **Example response (single server excerpt):** `{"id":"6f0f6f2e-…","slug":"canva","name":"Canva","auth_mode":"oauth2_code","enabled":true,"status":{"status":"connected","tools":24,"since":"2027-01-01T08:00:10Z"},"base_url":"https://beta-fmcp.acitya.tech/mcp/canva","account_count":2,"accounts":[{"id":"a1b2c3d4-…","name":"Canva work","handle":"k7m2p9x4","is_primary":true,"enabled":true,"status":"connected"},{"id":"b7c8d9e0-…","name":"Canva personal","handle":"q3w8r2t6","is_primary":false,"enabled":true,"status":"connected"}]}`

### 32. `POST/PUT /api/virtual-mcp`, `PUT /api/virtual-mcp/{id}/tools`, `GET /api/virtual-mcp/{id}/preview-tools` and `GET /api/virtual-mcp/{id}/view` — account rule amendment to §12–§14

- **Intent:** attach one or more accounts of a server to a virtual MCP with independent per-account include/exclude rules and show one card per account.
- **Input:** rule entries accept `account_id: string` (preferred; server is derived from the account) or legacy `server_id` (resolved to that server's primary account); a rule naming a multi-account server without an account is rejected; `account_id` must belong to an attached server. `GET /api/virtual-mcp` adds `account_count`; `VmcpToolRule` in responses carries `account_id` (and keeps `server_id` during expand).
- **Output:** create/update → existing `VmcpView` with rules carrying `account_id`; preview-tools → `PreviewTool` entries with `account_id`, `account_handle`, canonical `exposed_name` per A2 naming and `stale`; view → `servers` array has one `VmcpServerView` per account with `account_id`, `account_name`, `account_handle`, `tools_total`, `included`, `excluded`, and the sum of included counts equals the list's `tools_exposed`; `tools/list` on the VMCP slug exposes canonical names only.
- **Failures:** `400 validation_error` (`account_id` unknown or not a member server's account; multi-account server without account; empty/duplicate rule set), `401`, `404`, `409 slug_taken`, `500 storage_error`.
- **Idempotency:** safe GETs; create/update replace the whole rule set atomically (same as §13).
- **Timeout/retry:** local, < 100 ms; no automatic retry.
- **Volume:** one call per dialog open/save or View open.
- **Example request:** `PUT /api/virtual-mcp/0a1b…/tools` `{"tools":[{"account_id":"a1b2c3d4-…","tool_pattern":"*","mode":"include"},{"account_id":"b7c8d9e0-…","tool_pattern":"list_designs","mode":"exclude"}]}`
- **Example response (view excerpt):** `{"vmcp":{…},"servers":[{"server_id":"6f0f6f2e-…","server_slug":"canva","server_name":"Canva","account_id":"a1b2c3d4-…","account_name":"Canva work","account_handle":"k7m2p9x4","status":"connected","tools_total":24,"included":["list_designs","export_design"],"excluded":[]},{"server_id":"6f0f6f2e-…","server_slug":"canva","server_name":"Canva","account_id":"b7c8d9e0-…","account_name":"Canva personal","account_handle":"q3w8r2t6","status":"connected","tools_total":24,"included":["list_designs"],"excluded":[]}]}`

### 33. Virtual-key grants `account_id` amendment to §16–§21 and gateway `tools/list` A2 naming amendment to §10/§15/§25

- **Intent:** grant a key specific accounts and per-account tool subsets (including inside a VMCP), and let MCP clients list and call every granted account through canonical names while legacy names keep calling the primary account.
- **Input (admin):** grant entries in `POST /api/virtual-keys`, `PUT /api/virtual-keys/{id}` and responses of `GET /api/virtual-keys/{id}` / `GET /api/virtual-keys/{id}/view` carry `account_id: string | null` (required for a multi-account server or VMCP member server; single-account server resolves the primary implicitly and omits it in compact summaries); VMCP grants carry `target_kind:"vmcp"`, `target_id:<vmcp_id>`, `account_id`, `tool_pattern`, `mode`. `grants_summary` adds `account_ids` (distinct granted accounts in first-seen order) while keeping `server_ids`/`vmcp_ids`/`scoped_rows`. A multi-account server selected without an account returns `400 validation_error` with `account_id` in the message; an unknown/foreign account returns `400 validation_error`; rotate copies account-scoped grants atomically; view shows account names and per-account tool rules.
- **Input (MCP client):** `tools/list` returns canonical names only: direct single-account `__<server>__<tool>`, direct multi-account `__<server>__<account>__<tool>`, VMCP `__<vmcp>__<server>__<tool>` (single-account) or `__<vmcp>__<server>__<account>__<tool>` (multi-account). Names use escaped parts, are driven by server account count (not the key's grant set), are deterministic, target ≤ 64 characters and hard-limit 128; over-budget names are truncated deterministically with a short hash suffix. `tools/call` resolves a canonical name to `(server_id, account_id, raw tool)`, and accepts hidden legacy aliases `__<server>__<tool>` and `__<vmcp>__<tool>` routed to the primary account / first attached server; aliases never appear in `tools/list`, and an ungranted account is never listed or callable. Two accounts of one server with the same raw tool, or two servers (`serverA`/`serverB`) with the same raw tool in one VMCP, list distinct names and both are callable.
- **Output (gateway):** unchanged MCP response shapes; `tools/call` executes against the selected account's layer-2 session; telemetry rows record `account_id` and frozen `account_label` on tool-call events.
- **Failures (admin):** `400 validation_error` (`account_id` missing for multi-account server, unknown account, foreign account, empty grants), `401`, `404`, `409 key_not_active` on rotate/edit of revoked/expired key, `500 storage_error`.
- **Failures (gateway):** unchanged `401 invalid_api_key`, generic `403 forbidden` for ungranted/disabled targets; a call to an unknown name returns the existing tool-not-listed error and writes a warn/error gateway row; an account whose health is `needs_reauth`/`unavailable` returns the existing upstream error category without marking sibling accounts.
- **Idempotency:** admin writes are atomic (create/edit/rotate one transaction); `tools/list` and `tools/call` remain safe/idempotent per MCP semantics. **Timeout/retry:** local matcher; gateway call path unchanged.
- **Volume:** one list/call per MCP request; admin grants low.
- **Example request (admin):** `POST /api/virtual-keys` `{"name":"Design ops","expiry_preset":"90d","grants":[{"target_kind":"server","target_id":"6f0f6f2e-…","account_id":"a1b2c3d4-…","tool_pattern":"list_designs","mode":"include"},{"target_kind":"vmcp","target_id":"0a1b…","account_id":"b7c8d9e0-…","tool_pattern":"*","mode":"include"}]}`
- **Example response (gateway `tools/list` excerpt):** `[{"name":"__canva__k7m2p9x4__list_designs","description":"…"},{"name":"__design__canva__q3w8r2t6__list_designs","description":"…"}]`; a `tools/call` for `{"name":"__canva__list_designs"}` is accepted as the hidden legacy alias and routed to `a1b2c3d4-…` (primary).
