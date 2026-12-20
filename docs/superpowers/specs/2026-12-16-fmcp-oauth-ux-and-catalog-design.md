# FMCP — OAuth UX & Catalog: Global Callback, Automatic DCR, Paste-URL Fallback, Linear/Trello Catalog

**Date:** 2026-12-16
**Status:** Draft — pending owner approval before planning.
**Branch:** `fix-callback-and-catalog` (worktree, based on `dev`)

## Intent

Today, connecting an OAuth-protected MCP server in FMCP is a developer-only exercise:

1. **Callback URL exposes internal identity and varies per server.** The authorize flow builds
   `{public_base_url}/api/mcp-servers/{server_id}/oauth/callback` from the server UUID
   (`crates/fmcp-mcp/src/auth.rs:483`), and the route is mounted with `{id}`
   (`crates/fmcp-server/src/lib.rs:47`). A user registering a manual OAuth app at a provider
   portal has to open browser devtools, find the server UUID, and assemble a URL by hand.
2. **OAuth catalog entries (Canva, Notion) require a developer portal visit.** Their MCP servers
   advertise RFC 7591 Dynamic Client Registration (`registration_endpoint`), but FMCP currently
   requires an admin-supplied `client_id` and overwrites the rmcp-discovered client with it
   (`configured_manager` in `crates/fmcp-mcp/src/auth.rs:497`). The admin must create an app at
   the provider portal and paste `client_id`/`client_secret`.
3. **No built-in catalog entries for Linear and Trello.** The catalog has six entries
   (canva, notion, context7, exa, shadcn, github) in `crates/fmcp-store/src/catalog.rs`.
4. **No fallback when the browser cannot reach FMCP's callback.** If the provider redirects on a
   different device (or the browser cannot deliver the redirect to FMCP), the authorization code
   is stranded in the address bar and the pending flow eventually expires.

The goal is that a normal user can add an OAuth server from the catalog and simply sign in, and
that providers without DCR remain fully supported through manual client credentials.

## Current state (verified in code and live probes, 2026-12-16)

- Callback construction: `crates/fmcp-mcp/src/auth.rs:476-487` (`callback_url`).
- Route: `crates/fmcp-server/src/lib.rs:43-49`; handlers in
  `crates/fmcp-server/src/handlers/mcp_servers/oauth.rs` (`oauth_authorize`, `oauth_callback`).
- Pending flow registry: `PendingAuthRegistry` in `crates/fmcp-mcp/src/auth.rs:280-372`, keyed by
  server id, stores `state_hash` (SHA-256), `admin_id` initiator, `authorize_url`, 10-minute TTL.
  One pending flow per server; a new authorize replaces the old one.
- OAuth2 validation: `validate_auth` in `crates/fmcp-server/src/handlers/mcp_servers.rs:241-324`
  requires `oauth2.client_id` for `oauth2_code`.
- OAuth2 types: `OAuth2Auth` / `AuthConfig` in `crates/fmcp-mcp/src/types.rs:52-90`.
  `auth_config` is encrypted at rest.
- UI: Servers page (`ui/src/pages/Servers.tsx`) starts authorize via
  `useAuthorizeServer()` (`ui/src/api/servers.ts:510`) and navigates the current tab to
  `authorize_url`. Server form (`ui/src/pages/views/ServerForm.tsx`) has OAuth client fields.
  `/api/me` already exposes `public_base_url` (`crates/fmcp-server/src/handlers/admin.rs:33,151`).
- Catalog: `crates/fmcp-store/src/catalog.rs` static `CATALOG` + `CatalogSeeder`;
  `GET /api/catalog` in `crates/fmcp-server/src/handlers/catalog.rs`.
- rmcp 0.9.1 exposes `AuthorizationManager::register_client(name, redirect_uri)` (RFC 7591 POST
  with `token_endpoint_auth_method: "none"`), metadata discovery, and
  `OAuthState::start_authorization` which internally attempts DCR and falls back to
  `client_id = "mcp-client"`. FMCP currently replaces that client with stored credentials.
- Live probes of authorization-server metadata:
  - `https://mcp.linear.app/.well-known/oauth-authorization-server`: 200, `registration_endpoint`
    present; `https://mcp.linear.app/mcp` returns 401 unauthenticated (alive).
  - `https://mcp.canva.com/...`: 200, `registration_endpoint` present.
  - `https://mcp.notion.com/...`: 200, `registration_endpoint` present.
  - `https://mcp.trello.com/.well-known/oauth-authorization-server`: 503 Atlassian
    `no_healthy_upstream` at probe time; `https://mcp.trello.com/v1` returns 401 (endpoint alive).
    Trello's MCP server is documented as browser sign-in / OAuth 2.1 with DCR in the openbot
    reference catalog (`~/Documents/projects/openbot/marketplace/plugin-catalog/plugins/trello`),
    but DCR availability could not be confirmed live on 2026-12-16.
- Openbot reference behavior (`~/Documents/projects/openbot`): registers clients dynamically and
  persists them per provider; offers "paste address" fallback where the user copies the redirect
  URL from the browser address bar.

## Goals

- **G1 — One global callback URL.** All OAuth2 code servers share
  `{public_base_url}/api/oauth/callback`. The flow is identified by the OAuth `state` parameter,
  not by server identity in the path. Clean cutover: the old per-server callback route is removed
  (no compatibility alias); FMCP is still in development.
- **G2 — Automatic client registration first, manual always available.** For `oauth2_code`
  servers, if a stored `client_id` exists, use it. Otherwise, if the provider advertises a
  `registration_endpoint`, register automatically (RFC 7591), persist the issued client
  credentials (encrypted) on the server record, and proceed. If the provider has no DCR, DCR
  fails, or the admin supplies credentials manually, the manual client_id/client_secret path
  remains fully supported and is never blocked.
- **G3 — Paste-URL fallback.** After starting authorization, the UI lets the user paste the full
  redirect URL from the browser address bar (for example when sign-in happened on another
  device). FMCP extracts `code` and `state`, validates the flow and initiator, and completes the
  token exchange exactly like the HTTP callback.
- **G4 — Catalog gains Linear and Trello** as OAuth2 code entries that work with automatic DCR.
  Figma is explicitly out of scope for this cycle.
- **G5 — Security does not regress.** Initiator binding, state hash-at-rest, constant-time state
  comparison, generic unauthenticated 403 on the callback, SSRF policy on discovered endpoints
  (now including the registration endpoint), and encrypted credential storage are preserved.
- **G6 — User-facing clarity.** The UI shows the callback URL to copy when manual registration is
  needed, and explains when a provider cannot auto-register.

## Non-goals

- **No Figma catalog entry or Figma-specific flow.** Explicitly skipped by the owner (remote server
  has an approved-client waitlist; local desktop server is a separate deployment mode).
- **No compatibility alias for the old `/api/mcp-servers/{id}/oauth/callback` route.** Cutover is
  clean.
- **No DCR-for-client-credentials or other grant changes.** Only `oauth2_code` gains DCR.
- **No new persistence table for DCR clients.** Registered client credentials live in the server's
  existing encrypted `auth_config.oauth2`.
- **No provider-specific hardcoding** (no Canva/Notion/Linear special cases in the OAuth flow).
- **No OAuth device-code flow or out-of-band polling server.** The paste-URL fallback is the
  chosen mechanism for cross-device sign-in.

## Anti-goals (failure even if it technically works)

- Requiring a developer-portal visit for a provider that supports DCR.
- Breaking or blocking manual client_id/client_secret configuration for providers without DCR.
- A callback endpoint that can be driven without the initiating admin's session.
- Storing raw `state`, `code`, or client secrets in logs or plaintext.
- Re-registering a new OAuth client on every authorize/token refresh when a valid stored client
  exists.

## Constraints

- Rust workspace with rmcp pinned to `=0.9.1`; rmcp usage stays inside `fmcp-mcp`
  (`scripts/check-arch.sh`).
- `CONSTRAINTS.md`: clippy `-D warnings`, rustfmt, no new suppressions, no stubs, ≥80% changed-line
  coverage, all tests pass.
- `auth_config` is encrypted at rest; API responses never return secrets.
- `public_base_url` remains required for `oauth2_code` (it is the origin of the global callback).
- UI is React + TanStack Query + Radix primitives; existing testids preserved where behavior is
  unchanged; new controls need `data-testid`.

## Approaches

### Callback identification

- **A — Single global callback + state lookup (chosen).**
  `{public_base_url}/api/oauth/callback` for every server. The pending-flow registry is searched
  by the hash of the incoming `state`; the entry carries the server id, initiator admin, manager
  (PKCE verifier + CSRF state), and expiry. This follows OAuth best practice: `redirect_uri`
  identifies the client endpoint; `state` correlates the request. It also gives manual providers
  one stable redirect URI to register and makes the paste-URL fallback trivial (the pasted URL
  carries `code` and `state`). Trade-off: the registry must support lookup by state rather than
  by server id, and multiple servers can have concurrent pending flows.
- **B — Per-slug callback** (`/api/mcp-servers/{slug}/oauth/callback`). Smaller diff, readable URL,
  but still one redirect URI per server, slugs would need to be immutable, and it does not match
  standard OAuth client registration. Rejected.
- **C — Opaque per-server path token.** Same one-URL-per-server downside without readability.
  Rejected.

### DCR handling

- **Automatic first, manual fallback (chosen).** Try DCR when no stored client credentials exist
  and the provider advertises `registration_endpoint`; otherwise use manual credentials. Both
  paths converge on the same `AuthorizationManager` configuration. Trade-off: a provider that
  advertises DCR but rejects the registration request (policy allowlist, transient outage) must
  produce an actionable error pointing the user at manual credentials rather than a dead end.
- **DCR-only for catalog entries.** Rejected: would block providers that do not support DCR or
  users who must use their own registered app.

### Paste-URL fallback

- **Authenticated admin endpoint + UI input (chosen).** `POST /api/oauth/complete` accepts the
  pasted callback URL, extracts `code` and `state`, and completes the pending flow bound to the
  calling admin. The flow is the same completion function the HTTP callback uses.
- **Client-side parse then callback navigation.** Rejected: navigating to the callback URL still
  requires the browser to reach FMCP, which is exactly what fails in the cross-device case.

## Design

### 1. Global callback

- Redirect URI: `{public_base_url}/api/oauth/callback` (trim trailing slash from base).
- Route: `GET /api/oauth/callback?code=&state=` mounted in `crates/fmcp-server/src/lib.rs`;
  remove `GET /api/mcp-servers/{id}/oauth/callback`.
- Handler: no path id. Authenticate the caller from the session cookie first (missing/invalid →
  generic 403). Parse `code` and `state`; empty-after-decode counts as missing (existing rule).
  Complete the flow by state: the registry finds the pending entry whose stored `state_hash`
  matches SHA-256 of the incoming state (constant-time compare), verifies the entry is unexpired
  and its `admin_id` equals the cookie-resolved admin, and atomically removes it. The entry
  carries the server id so token exchange and credential persistence still target the right
  server. Any failure after authentication collapses to the same generic 403 as today. Success:
  302 to `/workspace/servers?reauth=ok`.
- `POST /api/mcp-servers/{id}/oauth/authorize` remains admin-authenticated and keyed by server id;
  it returns `{ authorize_url }` (unchanged wire shape).
- Pending registry: keyed by server id for "one pending flow per server" replacement semantics, or
  keyed by state hash with a server-id index — either is acceptable as long as: (a) beginning a
  new flow for a server replaces any prior pending flow for that server, (b) lookup-by-state is
  atomic with consumption, (c) the raw state is never stored (only its SHA-256), (d) entries
  remain bound to the initiating admin and 10-minute TTL. The completion API is updated so the
  caller does not need to know the server id.

### 2. Automatic DCR with manual fallback

- `oauth2_code` validation relaxes: `client_id` is no longer required at save time. The provider
  URL and `public_base_url` remain required. `auth_config.oauth2` may be absent for an
  `oauth2_code` record; treat it as an empty default config. This also keeps previously seeded
  canva/notion rows (which were seeded without an `oauth2` block) usable without a data migration.
- At authorize time (`begin_code_flow`):
  1. Discover provider metadata (authorization server metadata from the server URL).
  2. If the record has a non-empty manual `client_id`, configure the manager with those stored
     credentials (existing behavior) and skip DCR.
  3. Otherwise, if metadata advertises `registration_endpoint`:
     - Validate the registration endpoint URL through the same URL policy used for discovered
       token/authorize endpoints (`validate_discovered_endpoint` in `crates/fmcp-mcp/src/auth.rs`,
       with the SEC-01 allowlist and configured-endpoint pinning where applicable). Reject
       before sending any registration payload.
     - Register the client with: `client_name: "FMCP"`,
       `redirect_uris: ["{public_base_url}/api/oauth/callback"]`,
       `grant_types: ["authorization_code", "refresh_token"]`, `response_types: ["code"]`, and
       `token_endpoint_auth_method` chosen as `"none"` if advertised in
       `token_endpoint_auth_methods_supported` (or if the field is absent), otherwise the first
       advertised supported method (`client_secret_basic` preferred over `client_secret_post`).
       (rmcp's built-in `register_client` hardcodes `"none"`; the implementation may call it when
       `"none"` is suitable or issue the RFC 7591 request directly through the guarded HTTP
       client so the chosen auth method and response fields are handled explicitly.)
     - Require a non-empty `client_id` in the response; persist `client_id` and optional
       `client_secret` into the server record's `auth_config.oauth2` (encrypted) before starting
       the authorization URL. Subsequent authorize/refresh/token calls reuse the stored
       credentials and do not re-register.
  4. Otherwise (no `registration_endpoint`) or when DCR fails: return an actionable error. If no
     manual `client_id` is stored, the error tells the admin the provider does not support
     automatic registration (or registration was refused) and that a Client ID must be entered in
     server settings. Raw provider response bodies are not exposed to the client; log a safe
     diagnostic internally.
- A stored `client_id` is always treated as explicit configuration: automatic DCR never overwrites
  a non-empty stored `client_id`. To force re-registration, the admin uses an explicit
  "Clear OAuth client" action in server settings (edit form button/checkbox) that sends an
  explicit clear signal to the update API; clearing the Client ID input alone is not a signal,
  because the edit form omits `auth` whenever the write-only client secret is blank. The update
  contract gains an explicit way to clear stored OAuth credentials (e.g. `clear_oauth2: true` on
  the update body, or `auth.oauth2: null` with defined merge semantics) while preserving the
  existing "absent `auth` keeps stored credentials" rule. Automatic DCR then runs on the next
  authorize call.
- Token endpoint auth method: FMCP/rmcp supports `none` (public client, no secret) and
  `client_secret_basic` (oauth2 crate default `BasicAuth`) end-to-end. DCR selects `none` when
  the provider advertises `none` (or advertises no supported methods), otherwise prefers
  `client_secret_basic` when advertised; it must not select a method FMCP cannot use. If a
  provider only advertises `client_secret_post`, DCR is treated as unsupported for this cycle
  and the manual path/actionable error applies (manual client credentials with the existing
  basic-auth behavior remain unchanged). The selected method is not stored as a new field: the
  presence of `client_secret` determines public vs basic auth, matching existing behavior.
- Refresh and token exchange use the same stored client credentials; redirect URI used in the
  token request matches the one registered for the flow.

### 3. Paste-URL fallback

- New authenticated endpoint `POST /api/oauth/complete` with JSON body `{ "url": "<pasted>" }`.
  - Requires an authenticated admin (existing `AuthedAdmin` extractor).
  - Parse the pasted string as an absolute URL (or a query string is acceptable if it contains
    `code` and `state`; the UI hint says "paste the full URL from the address bar"). Extract
    `code` and `state`; if the provider returned an `error` query parameter, surface a safe
    message ("The provider did not grant access: <error code>") without consuming the flow if
    possible.
  - Missing/empty `code` or `state` → 400 validation error.
  - Complete the pending flow by state, bound to the calling admin's id, using the same
    completion path as the HTTP callback. Unknown/expired/wrong-admin/wrong-state → safe 4xx
    message ("Authorization expired or invalid. Start authorization again.") without revealing
    whether a flow exists for another admin.
  - Success → 200 (or 204); the UI refreshes the servers list and shows the existing
    "Authorization complete" confirmation.
- UI (`Servers` page authorize flow):
  - Clicking Authorize calls the existing authorize endpoint, then opens a dialog (instead of
    immediately navigating the current tab away).
  - The dialog shows: (a) the server name; (b) a link/button "Open sign-in page" pointing at
    `authorize_url` (opens in a new tab so the FMCP tab with the paste field stays available);
    (c) an input "Or paste the redirect URL here" with a Submit button calling
    `POST /api/oauth/complete`; (d) Cancel; (e) for manual providers, the global callback URL
    (`{public_base_url}/api/oauth/callback`) with a copy control, since this is the redirect URI
    the admin must register at the provider portal. `public_base_url` comes from `/api/me`.
  - After successful completion via the callback tab, the existing `/workspace/servers?reauth=ok`
    alert still works. Completion (callback or paste) explicitly triggers the same reconnect path
    as an update (`apply_change` with `Change::Updated`) for an enabled server so a `needs_reauth`
    supervisor respawns immediately instead of waiting for polling/backoff; this is safe because
    `apply_change` serializes per manager and reloads the record. Failure to apply after tokens
    were saved returns a saved-not-applied error rather than silently pretending completion. The
    Servers query polling still reflects the status. The dialog can close when the user cancels
    or when a paste submission succeeds.
- Authorize-failure and manual callback URL visibility: the global callback URL must be available
  before any authorize attempt. Show it in the server edit form's OAuth section (copyable, from
  `/api/me`'s `public_base_url`) and in the authorize dialog. If `POST .../oauth/authorize` fails
  because no stored client_id exists and the provider does not support/refuses DCR, the UI shows
  an actionable message plus the callback URL and a way to open the server settings to enter
  manual credentials (instead of a dead-end error).
- Server form: Client ID field becomes optional with a hint that leaving it blank uses automatic
  registration when the provider supports it, and shows the global callback URL for manual
  registration. Existing manual fields remain; add the explicit "Clear OAuth client" action
  described above.

### 4. Catalog

Add two static entries to `CATALOG` in `crates/fmcp-store/src/catalog.rs`:

| slug | name | transport | url | auth_mode | doc_url |
|---|---|---|---|---|---|
| `linear` | Linear | streamable_http | `https://mcp.linear.app/mcp` | `oauth2_code` | `https://linear.app/docs/mcp` |
| `trello` | Trello | streamable_http | `https://mcp.trello.com/v1` | `oauth2_code` | `https://support.atlassian.com/trello/docs/connect-trello-to-ai-assistants-with-trello-mcp/` |

- Descriptions are short, factual tool summaries in the style of existing entries.
- `verified_at`: use the actual probe date recorded during implementation. At design time
  (2026-12-16) Linear metadata and endpoint were confirmed live; Trello's `/v1` endpoint returned
  401 (alive) but its metadata endpoint returned 503 from Atlassian's edge. Trello ships with
  automatic DCR attempted at authorize time and manual fallback if DCR is unavailable.
- Catalog seeding for `oauth2_code` entries: the seeded record carries an empty OAuth2 template
  (no client_id/secret) so it can be authorized directly with automatic DCR. Existing canva and
  notion rows seeded before this change remain usable through the "absent oauth2 = empty default"
  rule. The seeder still never modifies existing rows.
- `GET /api/catalog` continues to expose the same view shape; the UI catalog list will show the
  new entries automatically. Existing catalog tests that assert six entries are updated to the
  new set.

## Security notes

- Callback remains bound to the initiating admin via session cookie; unauthenticated or
  wrong-admin requests return the same generic 403.
- State lookup compares SHA-256 hashes in constant time; raw state and authorization codes are
  never persisted or logged.
- DCR registration endpoint is subject to the same SSRF/URL policy as discovered token and
  authorization endpoints; registration payload is only sent after validation.
- Registered `client_secret` is stored encrypted in the existing `auth_config` column and never
  returned in API responses; logs must not include secrets or raw registration responses.
- Paste-URL endpoint is admin-authenticated and bound to the caller's initiator id; its error
  messages do not reveal other admins' flow existence.
- No secret values in the callback redirect URL beyond the provider-issued `code`/`state`.

## Left to the builder

- Exact method signatures on `OAuthFlow`/`PendingAuthRegistry` (lookup-by-state vs. server-id
  indexing) as long as the invariants above hold.
- Whether to use rmcp's `register_client` when `"none"` is suitable or implement the RFC 7591 POST
  directly with the guarded HTTP client; whichever keeps rmcp usage inside `fmcp-mcp` and
  supports the auth-method selection rule.
- How to persist DCR-issued credentials without racing concurrent authorize calls (e.g. per-server
  lock or replace-on-conflict) while keeping one pending flow per server.
- Exact wire shape of the explicit OAuth-clear signal (dedicated boolean on the update body vs.
  defined `auth.oauth2: null` semantics) and whether the UI uses a checkbox or button for it.
- Whether the authorize dialog should poll/close automatically when completion happens in the
  other tab (optional; polling status is already the baseline).
- Exact UI component structure for the authorize dialog and whether to reuse `DialogShell`.
- Test file organization; existing tests that pin the old callback path or six-entry catalog must
  be updated as part of the cutover.
- Probe/verification details for Trello metadata at implementation time.
