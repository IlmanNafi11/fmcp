# Changelog

All notable changes to FMCP are documented here. Format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Release channels and promotion (`dev` → `staging` → `main`) are described in
[`docs/release.md`](docs/release.md). Entries are grouped by GitHub Release
tag (`vX.Y.Z`); unreleased work accumulates under **Unreleased**.

## [Unreleased]
- **Multi-account MCP servers (ADR-013)**: one server can now hold several
  credential identities (accounts) with a required display name, an
  immutable handle, per-account API key/OAuth/stdio environment credentials
  and per-account health. The Servers page gains an Accounts dialog (add,
  edit, delete, primary badge, per-account status; no-auth servers stay
  single-account), Virtual Keys grants an account checklist and
  per-account include/exclude rules (a multi-account server without an
  explicit account is rejected while single-account servers stay
  implicit), and Virtual MCP attaches accounts as independent groups and
  cards with account-scoped rules. The gateway lists canonical
  `__<server>__<account>__<tool>` and
  `__<vmcp>__<server>__<account>__<tool>` names with escaped parts and the
  64/128 length budget, keeps hidden legacy aliases calling the primary or
  first attached account, and never lists or calls an ungranted account.
  Logs rows carry the account label beside the source and a fourth Account
  filter backed by the event facets. Migrations 0018/0019 expand servers,
  grants, VMCP rules, OAuth credentials and events; the new browser drive
  `.verify/drive/multi-account.mjs` proves two accounts on one server,
  per-account grants, VMCP with both accounts, legacy aliases and the new
  artboards at 1440×900 and 390×844.
- **A dead upstream is reported as unavailable, not "authorization
  required" (audit O4)**: an upstream that stops answering used to be
  classified `AuthRequired` whenever the transport failed before any
  HTTP status was observed, so clients saw "authorization required"
  for a server that was simply down. `AuthRequired` now requires an
  observed 401/403; a dead transport is `Unavailable`. The three
  fixtures that raced on this (and made `verify.sh` fail about one run
  in six) are deterministic, and the 100-iteration classification check
  is recorded in `docs/architecture/constraints.md` as K1.
- **Password reset is safe under concurrent traffic (audit C5)**: the
  reset-token consume path read and then wrote inside a deferred
  transaction, which could fail with `SQLITE_BUSY_SNAPSHOT` (not
  retried by `busy_timeout`) when another request wrote in between, so
  a reset could intermittently fail. It now opens `BEGIN IMMEDIATE`
  through the crate's one transaction helper, so the write-first rule
  has a single home (audit C6).
- **One empty-state body for the console lists (audit C4, O1)**: the
  `EmptyState` component, dead since it was added, now carries the
  anatomy all four lists hand-rolled: a 64px rounded tile with the page's
  glyph, a 24px title, a 13px body capped at 300px (360px from `sm`), an
  optional action and hint, the spec's 20/8/24/16 spacers, and the 390px
  top-aligned variant, plus the centred margins layout Servers and
  Virtual MCP use. Logs', Servers', Virtual MCP and Virtual Keys empty
  states are moved onto it, pixel-identical to before at 1440×900 and
  390×844. The no-match states follow in later units of the same
  audit pass.
- **One top bar for the five console pages (audit C4, O1)**:
  `PageHeader` carries the title (the four compact pages' shared type,
  or Servers' 28px one), an optional plain count beside it and the
  search/action slot on the right, on each page's own bar class string
  (Servers `h-16 md:px-8`, Virtual MCP `h-[54px] sm:h-16 md:px-8`,
  Dashboard, Logs and Virtual Keys `h-[54px] sm:h-16 sm:px-8`). The
  five headers are moved onto it, pixel-identical to before at
  1440×900 and 390×844.
- **One search field for the console (audit C4)**: `SearchField` owns
  the Search icon and the 13px glass input the top bars and the server
  catalog dialog hand-rolled. Header fields are the 240×36 box hidden
  below `sm`, with the 13px/18px leading Dashboard, Logs and Virtual
  Keys use; the catalog dialog field fills its column at 40px on
  mobile and 36px from `sm`. All six call sites are moved onto it with
  their class tokens preserved, pixel-identical to before at 1440×900
  and 390×844.
- **Removed the dead UI surface from the code-quality audit (K4)**: the
  `ToolPicker` component, `ServerStatusBadge` and its duplicate
  `badgeVariant`/`statusLabel` status map (the live one is
  `servers/display.ts`), the unused `ui/table` and `ui/card` primitives,
  the orphaned `useVmcpPreview`/`useSetVmcpTools` hooks,
  `rulesToGroups`/`groupsToVmcpInputs`, `buildConnectSnippets` and the
  `LOG_LEVEL_LABELS`/`LOG_LEVEL_STYLES` re-exports. The backing
  endpoints `GET /api/virtual-mcp/:id/preview-tools` and
  `PUT /api/virtual-mcp/:id/tools` stay (route-tested API surface):
  wiring a second tools editor into the View dialog is new product
  scope, not part of this cleanup.
- **Dashboard page**: `/workspace` is now the Dashboard, out of the app
  shell's placeholder: a 64px top bar (240×36 search, `Add server`) and
  four stat cards fed by `GET /api/dashboard/summary` every 10 s — servers
  (`<healthy> healthy · <degraded> degraded`), virtual MCP tools, keys
  expiring this week and today's requests (`p95 <ms>ms · <pct>% errors`) —
  as a 2×2 grid at 390px. The Connect panel lists Claude Code, Cursor,
  VS Code and Codex configs against `<public_base_url>/mcp`, each copied
  with its own 26px Copy button and live announcement. The Base URL
  override input is gone: the endpoint is the configured
  `public_base_url` or the page origin (ADR-012).
- **Logs page**: one UTC day of events in a 52px panel with three 224px
  filter menus (Level, Server, Virtual key; options and counts from the
  envelope facets, `Reset`/`Apply`, focus trapped), a 240×36 search and a
  live tail (`N new` chip instead of rows moving under the reader). The
  five-column table (Time 88, Level 76, Server 150, Message, Virtual key
  150) shows 48px rows with a 20px level badge, the masked key and the
  message cause highlighted; 390px swaps in 65px two-line cards. Empty,
  no-match (`Clear filters`), paused and error states are separate.
- **Gateway request telemetry**: inbound `/mcp` requests now write one
  event per request (`debug` for initialize/tools list, `info` for a
  completed call, `warn`/`error` for rejections and failures) with the
  endpoint kind, server or virtual MCP, the key's frozen display id and
  the duration, through a bounded async queue that never blocks a
  response (ADR-011). `GET /api/events` answers the §23 day envelope
  (`total`, `filtered_total`, `facets`) and rejects unknown params with
  the documented codes. Migration `0016` rebuilds `events` for the new
  columns (legacy rows become `lifecycle`) and the table keeps 30 days.
- **Virtual Keys page rebuilt to the Straye design**: 64px top bar with
  title, `<filtered> of <total>` count, 240×36 search and `New key`; a
  52px panel header (`All virtual keys`, count badge, sort); an eight-column
  table (Name, Key, Created, Expires, Status, MCP servers, Virtual MCPs,
  Actions) with 64px rows and 390px cards (175–181px). The Key cell is
  `fmk_` + 12 bullets + four chars of the UUID `display_id` with no copy
  control; search matches name and label only. A fresh install starts
  empty: `No virtual keys yet`, `Create your first key`, no table head.
- **Virtual Keys atomic create/edit and one-time Created dialog**: Create
  and Edit share one 560px dialog (name, Expires select with `30 days`,
  `90 days`, `1 year`, `Never`, separate MCP servers and Virtual MCPs
  grant blocks with select-all and reach summary) and one request.
  `POST /api/virtual-keys` now requires `expiry_preset` and a non-empty
  `grants` list and returns the grant summary; `PUT /api/virtual-keys/{id}`
  saves name, preset and grants together (a non-Active key returns
  `409 key_not_active`); `GET /{id}` returns the key and grants;
  `GET /{id}/view` feeds the read-only View grants dialog. The legacy
  `GET/PUT /api/virtual-keys/{id}/grants` routes are removed. The 540px
  Created dialog is the only surface showing the plaintext key (ADR-008),
  copies it with a `Key copied` live announcement, and blocks Escape/scrim
  close until copied once.
- **Virtual Keys Rotate and row menu**: the row menu offers View grants,
  Rotate `<name>` key (Active keys only), Edit, a rule, and Revoke. Rotate
  confirms, calls `POST /api/virtual-keys/{id}/rotate` once, immediately
  revokes the old key (no grace window, ADR-009), and returns a
  replacement with the same name, absolute expiry and grants; the old row
  reads `Revoked`, the replacement `rotated 1×`. Migration `0015` adds
  `expiry_preset`, `created_by_email`, `rotation_count` and
  `rotated_from_id` (nullable/defaulted so legacy rows keep working) and
  the row meta reads `<owner> · <rotation note>`.
- **Virtual MCP page rebuilt to the Straye design**: 64px top bar with
  title, `N of N` count, 240×36 search and New virtual MCP; a 52px panel
  header; a five-column table (Name, Endpoint, Tools, Status, Actions)
  with 64px rows and 390px cards. Each row's Endpoint is the gateway path
  `<base>/mcp/<slug>`. Tools reads `<exposed> of <total>` from the rules
  (`0 of 0` and an empty cell when disabled). The row menu offers Update,
  View, Disable/Enable and Delete: Disable/Enable sends a partial
  `PUT /api/virtual-mcp/{id}` with only `{"enabled": bool}` and patches
  the cached row from the response without a refetch or reload.
  Delete confirms with the endpoint URL named. `GET /api/virtual-mcp` now
  carries `enabled`, `base_url`, `server_count`, `tools_exposed` and
  `tools_total`; `POST`/`PUT` accept `enabled` and `tools` atomically in
  one SQLite transaction.
- **Virtual MCP Create/Update dialog**: 600px with Name, derived Slug
  (`/mcp/` prefix and resolved endpoint line), Description counter, attached
  server rows and one tool group per server with its own filter, tri-state
  select-all over the whole group, collapsed rows and `<n> selected`
  count. Nothing checked in a group submits one `*` include rule. `409
  slug_taken` shows under Slug and keeps the dialog open; the scrim does
  not dismiss the form.
- **Virtual MCP View dialog**: read-only 720×558 dialog fed by
  `GET /api/virtual-mcp/{id}/view`, with the endpoint strip and status dot,
  one card per attached server in attach order (Included chips, 196px
  Excluded list), an unavailable-server card with Retry, and Update to
  open the prefilled form.
- **Disabled virtual MCPs stop serving**: a disabled endpoint is omitted
  from the `/mcp` union and its `/mcp/<slug>` answers the same generic
  `403 forbidden` as an unknown slug, while its slug, rules and grants stay
  stored for re-enable.
- **Servers page rebuilt to the Straye design**: 64px top bar with title,
  `N of N` count, 240×36 search, Catalogs and Add server; a 52px panel
  header; a five-column table (Name, Base URL, Transport, Status,
  Actions) with 64px rows, and stacked cards at phone width. Every row's
  Base URL is the gateway endpoint `https://<public_base_url>/mcp/<slug>`
  with a copy button — the upstream platform URL is never shown.
- **Catalogs dialog**: a 1040px picker over eight known platforms, with
  search across name, category, transport and auth, category pills with
  live counts, and 4-column cards. Picking one opens Create server
  prefilled and writes nothing until submit. A fresh install now boots
  with zero servers: the catalog is a picker, not a seeded default.
  `GET /api/catalog` gains `category`, `auth_detail` and `endpoint` per
  entry.
- **Server icons**: an optional SVG, PNG or ICO up to 64 KB, square,
  uploaded from the Create/Edit dialog and stored in SQLite. Bytes are
  served from `GET /api/mcp-servers/{id}/icon` with an ETag and a
  `sandbox` CSP; list responses carry only a cache-busted `icon_url`.
  Without an icon a row falls back to the platform's mark, then to a
  monogram.
- **One slug namespace; `/mcp/<slug>` routing**: a slug now means one
  target. `endpoint_slugs` backs a registry over servers and virtual
  MCPs, so a duplicate across the two is a `409` instead of two records
  answering the same path; `sse` and `messages` are refused. `/mcp/<slug>`
  resolves through the registry and serves only that target's tools, and
  a key without a grant for it gets the same `403` as an unknown slug.
- **Log in with Google**: an existing admin can sign in from the login
  screen with a Google account whose verified email matches their admin
  record; no admin is created by signing in. Set `FMCP_GOOGLE_CLIENT_ID`
  and `FMCP_GOOGLE_CLIENT_SECRET` (plus `FMCP_PUBLIC_BASE_URL`) to
  enable it; without them the button stays hidden and the login form
  works as before. Sign-in uses OpenID Connect with PKCE and a
  state cookie; every failure returns to the login screen with one
  generic message.
- **Forgot-password reset by email**: “Forgot your password?” opens a
  three-step flow (enter email, check inbox, choose a new password).
  The link is single-use and expires after 30 minutes; the request
  answers the same whether or not the address belongs to an admin, so
  the flow cannot be used to find out who has an account. Mail is sent
  through Resend (`FMCP_RESEND_API_KEY`, `FMCP_RESET_FROM_EMAIL`); with
  no key configured the request is still accepted and the server logs a
  warning instead of sending. A reset signs out every existing session.
  New passwords need 12 or more characters with a number and a symbol,
  and the previous password is refused.
- **Login and reset screens follow the Straye design**: both use the
  design's black canvas, animated light backdrop, 512px glass column
  (390px on phones) and the glass control recipe; the backdrop holds
  its first frame when the OS asks for reduced motion.
- **Inbound responses no longer stall behind TCP delayed ACK**: every
  listener (the `fmcp` binary, test fixtures, benches) now sets
  `TCP_NODELAY` on accepted connections — `axum::serve` on a raw
  `TcpListener` never did, so each request-response round trip waited out
  a Nagle + delayed-ACK stall (~40 ms on loopback). Tool calls through
  the gateway drop from ~42–44 ms to ~0.5–0.9 ms on loopback and the
  forwarding-overhead paired p99 measures 0.11–2.20 ms against the 5 ms
  spec line. Benchmark rows recorded before 2026-12-21 carry that stall
  (deltas and paired shapes remain valid); the ledger is `PERF.md`.
- **Disconnect account for upstream credentials**: a new row action on the
  Servers page (and `POST /api/mcp-servers/{id}/disconnect`) removes the
  stored OAuth token (`oauth2_code`, `oauth2_client_credentials`) or the
  API key value, stops the upstream, and reconnects without it — the
  server parks in `needs_reauth` (a disabled server stays disabled). The
  server is not deleted and headers/OAuth client config are kept. A late
  OAuth callback or in-flight token refresh can no longer resurrect the
  removed credential. "Authorize" is now offered for every `oauth2_code`
  server, and the authorize URL asks the IdP for its account picker
  (`prompt=select_account`). The credential is removed locally only; the
  account is not signed out at the provider.

- **OAuth authorization no longer dead-ends on providers that refuse a hosted callback**: providers such as Canva accept any redirect at client registration and then reject a non-loopback `redirect_uri` at authorize (HTTP 400 `Invalid redirect URI.`). FMCP now asks the provider's own authorize endpoint which callback it accepts, registering both the deployment callback and `http://127.0.0.1/api/oauth/callback` at DCR time and authorizing with whichever the provider accepts; a stored public client from an earlier release is replaced by a fresh registration when the provider refuses it (confidential clients are never replaced). The authorize dialog explains that a loopback sign-in tab may fail to load, and completing the flow there is done by pasting the redirect URL from the address bar.
- **OAuth discovered endpoints are issuer-bound unless explicitly pinned**: token and authorization endpoints advertised by authorization-server metadata must share the issuer origin before credentials or users are sent there. Operators that intentionally use another endpoint origin must configure the corresponding endpoint pin; private-address and redirect protections remain in force.
- **OAuth completion throttling is concurrency-bounded**: callback and paste requests reserve the same per-admin attempt budget atomically, preventing concurrent failures from exceeding the retained-attempt cap.
- **DCR coordination locks are reclaimed after successful registration**: per-server locks no longer remain strongly retained for every server that ever used automatic registration.


- **STDIO upstreams now work in the slim image via managed runtimes**:
  the Alpine image ships no Node/Python/uv, so bare `command=npx` (and
  `node`/`npm`, `uv`/`uvx`/`python`/`python3`, `bun`/`bunx`) failed
  permanently. FMCP now resolves path → host `PATH` → cache → pinned,
  SHA-256-verified download into `runtimes/` on first connect; unknown
  commands/paths never download. New config keys:
  `stdio_runtimes_enabled` / `FMCP_STDIO_RUNTIMES_ENABLED` (default on;
  off still honors cache, for offline/pre-seeded deploys),
  `stdio_runtime_dir` / `FMCP_STDIO_RUNTIME_DIR` (default
  `<data_dir>/runtimes`), `stdio_fetch_timeout_secs` /
  `FMCP_STDIO_FETCH_TIMEOUT_SECS` (default 300; `0` rejected). Known gap:
  no upstream Node `aarch64`-musl asset, and Deno is host-only.
- **Missing stdio command now parks as `failed`**: unresolvable or
  unspawnable commands (`UpstreamError::Config`) park with stable code
  `upstream_config_error` and a curated reason in UI/API (raw detail in
  tracing only) instead of retrying every 60 s forever. Wake via
  Reconnect Now / edit / enable. Transient `Unavailable`/`Protocol`
  failures still backoff-retry. Admin/API now expose non-fetching
  `command_status` (`host`/`managed`/`missing`) incl.
  `POST /api/mcp-servers/command-status`; the probe never downloads.
### Fixed
- **Managed uv/Bun runtimes fixed against real upstream archives**:
  uv tarballs ship `uv`/`uvx` at the archive root and Bun zips ship only
  `bun` at the root; installs now normalize root launchers into `bin/`
  and synthesize `bunx`. Pinned glibc (`gnu`) uv/Bun assets added.
  Transient download failures (network/timeout/5xx) now back off and
  retry instead of parking forever; deterministic failures still park.
  Downloads are bounded by an overall deadline, https-only redirects,
  decompression caps, and masked archive modes; the `.ok` marker now
  carries the verified SHA-256.
- **Per-server grant scoping hardened (D2)**: a key grant scoped to one
  upstream server no longer leaks visibility to same-named tools on
  other servers — evaluating a tool now fails closed per
  (target, server): a scoped include/`All` for server A hides server
  B's same-named tool unless B has its own applicable grant. An
  unscoped `All` still exposes every server (legacy behavior
  preserved). Databases upgraded from before migration 0011 keep
  their legacy target-wide grants verbatim.
- **Blank `FMCP_PUBLIC_BASE_URL` treated as unset**: an empty or
  whitespace-only value normalizes to no override (the UI falls back
  to the page origin) instead of building guide URLs against an
  empty origin.
- **Post-login redirect hardened**: the `?next=` target is validated
  before navigation — only same-app paths are honored;
  protocol-relative, backslash, scheme, and login-loop targets fall
  back home. Codex connect snippets now TOML-escape the base URL so a
  quoted override cannot inject keys.
- **Multi-arch image publish completes in minutes, not hours**: the
  pipeline built both architectures in one QEMU-emulated job, where the
  arm64 Rust build alone ran past 2h40m without finishing. Each
  architecture is now built natively on its own runner (amd64 on
  `ubuntu-latest`, arm64 on `ubuntu-24.04-arm`) and pushed by digest, then
  merged into the index with `docker buildx imagetools create` — which
  keeps provenance and SBOM attestations, unlike `docker manifest create`.
  `merge` is the only job that moves `:beta`/`:stable`, so a failed
  per-arch build leaves the previous tag intact. Jobs now carry
  `timeout-minutes`, and `cancel-in-progress: true` stops one slow run from
  queueing the next release behind it.

### Added
- **Multi-arch Docker images**: release images now publish for both
  `linux/amd64` and `linux/arm64` (matching the release binaries).
  The arm64 image is built natively on an ARM runner.
- **Connect guides use the configured public base URL**: snippets
  resolve `public_base_url` from `/api/me` (set via
  `FMCP_PUBLIC_BASE_URL` / `fmcp.toml`, trailing slash stripped)
  before falling back to the page origin, so guides behind a TLS
  proxy show the real public `https://…/mcp/<slug>` URL.
- **Tool picker in VMCP/grants editors**: server tools are fetched
  and selected by checkbox instead of typing glob patterns by hand;
  legacy patterns still round-trip as removable chips.

### Changed (breaking)
- **UI rebuilt on Animate UI primitives**: every page now uses the
  shared component layer (Radix-based dialogs, tables, dropdowns,
  skeletons/empty states). Server row actions live in a dropdown
  menu with an Enable/Disable shortcut; the login form gains a
  password-visibility toggle. Testids are preserved.
- **Scoped grant patterns now match only their server's tools**: an
  include pattern on a server-scoped grant (or an `exclude` on a
  VMCP rule) previously hid/matched same-named tools on OTHER
  servers; matchers now scope to the grant's target, so tools from
  ungranted servers no longer disappear.
- **Login throttling no longer hard-locks an email**: failures against one
  email from many IPs used to trip a shared budget that rejected every
  login for that email (including the legitimate admin's) for the rest of
  the window — an IP-rotating attacker could lock out the owner at will.
  The per-email budget is now an exponential backoff delay (250 ms
  doubling per failure past the first three, capped at 30 s) applied
  before password verification; only the attacking `(ip, email)` pair
  itself is still hard-rejected with 429 after `max_attempts` failures.
  A successful login clears the accumulated budget.

- **Exposed tool names changed**: every `_` in a slug/tool name now escapes
  to `_u_` (previously only `__` separators were escaped). MCP clients
  with hardcoded exposed names (e.g. `__svc__get_users`) must refresh
  their tool list — old names now return `-32601`. New shape:
  `__svc__get_u_users`.
- **All existing admin sessions are invalidated on upgrade**: session ids
  are stored as SHA-256 hashes; rows written by older versions (plaintext
  ids) never match, so every admin is logged out once. Log in again;
  virtual keys are unaffected.
- **Upstream URLs pointing at private networks are rejected**: registering
  an upstream whose host resolves to a non-global address (RFC1918,
  link-local incl. `169.254.169.254`, CGNAT, documentation ranges) now
  fails validation with a 400. Deployments that legitimately reach
  upstreams on a LAN must list those CIDRs in
  `FMCP_UPSTREAM_ALLOW_CIDRS` (comma-separated). The check is enforced at
  connect time on every upstream connection (including DNS names that
  resolve — or rebind — to private addresses); registration additionally
  rejects non-global IP literals immediately.
- **`FMCP_UPSTREAM_ALLOW_CIDRS` is process-wide, and the stdio bridge
  gained `--allow-cidrs`**: the allowlist is one list shared by every
  upstream dial path (pooled, per-record, OAuth), not per-server — a LAN
  CIDR admitted for one upstream is admitted for all. The `fmcp stdio`
  bridge now accepts `--allow-cidrs` mirroring it, and validates its
  fixed origin against the same policy before the first dial (reqwest
  bypasses the connect-time resolver for IP-literal hosts; DNS names
  remain gated by the resolver on every dial).
- **`http://` upstreams require loopback for every auth mode**: plain
  `http://` to a non-loopback host is rejected even for `AuthMode::None`
  transports (tool-call traffic, including results, crossed the wire
  unencrypted). Use `https://`, or front the upstream with a
  loopback-bound proxy.
- **Session cookie `Secure` is now on by default**: cookies carry
  `Secure` unless the server binds a loopback-only plaintext listener
  (or `FMCP_COOKIE_SECURE=false` is set explicitly). Set
  `FMCP_PUBLIC_BASE_URL=https://…` behind a TLS proxy as before.
- **Host/Origin guards reject untrusted DNS names**: the admin API and
  inbound MCP mount now 403 any request whose `Host` is not loopback,
  the listen IP, an IP literal (unspecified listener), the
  `public_base_url` host, or a name listed in `trusted_hosts` /
  `FMCP_TRUSTED_HOSTS` (comma-separated). A TLS reverse proxy that
  forwards the public hostname works when that hostname is the
  `public_base_url` host or is listed in `trusted_hosts`; other public
  names are rejected. Set `public_base_url` (or `trusted_hosts`) before
  upgrading a proxied deployment.

### Fixed

- **Existing Docker volumes migrate automatically**: images before the
  non-root `USER fmcp` change left `/data` root-owned, so the new image
  crash-looped on `secret.key`/WAL access. The entrypoint now detects a
  root start, `chown`s the data dir to `fmcp`, and drops privileges
  before exec'ing the server. (Manual equivalent:
  `chown -R fmcp:fmcp /data`.)
- **Stale tool view after disable/rename**: the inbound view cache
  fingerprint omitted each server's `enabled` flag and `slug`, so a
  server disabled or renamed while its manager status stayed
  `Connected` kept serving its old tools (or old exposed names)
  indefinitely. The fingerprint now hashes every view-shaping input.
- **Streamable owner-map leak**: `mcp-session-id → key_id` bindings were
  never removed when a streamable session ended, growing without bound
  on long-lived processes. The session manager now reaps the binding on
  every session close.
- **OAuth bearer token never reached the wire**: OAuth upstream records
  reused the shared pooled HTTP client, which carries no per-connect
  `Authorization` header, so upstream calls went out unauthenticated and
  parked in `NeedsReauth`. OAuth connects now build their client from
  the per-connect secrets, and a 401 against a stale-but-unexpired token
  triggers exactly one refresh + one retry (a failed refresh still
  surfaces as auth-required).

- **Docker runtime crash (`serve: not found`)**: the image copied the binary
  to `/fmcp` but `CMD ["serve", ...]` resolved through `PATH`, which does not
  contain `/`. `CMD` is now the absolute path
  `["/fmcp", "serve", "--config", "/data/fmcp.toml"]`, so a plain
  `docker run` starts the server.
- **Non-root container user**: the image now runs as an unprivileged `fmcp`
  user (`USER fmcp`) that owns `/data`; the entrypoint still writes the
  default config on first run. Base images (`node:22-alpine`, `rust:1-alpine`,
  `alpine:3`) are pinned to `@sha256` digests for reproducible builds.
- **Release gate exit 127**: `check:fast` failed in CI because `semgrep` was
  not on `PATH` (`mise install` provides uv, not the tool itself). The CI and
  release gate jobs now install semgrep with `uv tool install semgrep` and add
  `$HOME/.local/bin` to `GITHUB_PATH` before running the gate.
- **CI security hardening**: every `uses:` action is pinned to a full-length
  commit SHA; the `curl https://mise.run | sh` bootstrap in the release
  workflow is replaced by the pinned `jdx/mise-action`; workflows run with
  least-privilege permissions (only the GitHub Release job gets
  `contents: write`).

### Added

- **CI coverage jobs**: `ci.yml` now runs the embed-UI tests
  (`cargo test -p fmcp-server --features embed-ui --test embed_ui` after a UI
  build, previously never run in CI), the UI unit tests (`npm test`), and a
  `cargo llvm-cov` job gated by `scripts/coverage-gate.mjs`, which fails when
  changed Rust lines are covered below the 80% threshold in `CONSTRAINTS.md`.
- **Shared UI `Modal` component** (`ui/src/components/Modal.tsx`) used by the
  Servers, Virtual Keys, and Virtual MCP pages: backdrop click and Escape to
  close, initial focus on the close button, Tab focus-trap cycling, focus
  restore on unmount, `role="dialog"` / `aria-modal`. The pure trap math
  lives in `modalFocus.ts` with node:test coverage.
- **`make test-ui-unit`** target and a `"test"` script in `ui/package.json`
  (`node --test src/api/*.test.ts src/components/*.test.ts`).
- **Docs**: rollback runbook and backup/restore procedures in
  `docs/release.md`; deployment/security section in `README.md` (loopback by
  default, TLS-terminating reverse proxy required for non-loopback,
  `/data` backup warning, Docker quickstart).
