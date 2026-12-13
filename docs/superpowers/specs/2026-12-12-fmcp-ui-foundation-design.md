# FMCP — Animate UI Foundation, Responsive Shell, and Multi-Arch Docker

**Date:** 2026-12-12
**Status:** Approved by owner (2026-12-12); builder-check decisions resolved in §Decisions. Pending final approval of this revision before planning.
**Branch:** `feat/animate-ui-foundation-arm` (based on `dev`)

## Intent

FMCP's admin UI was hand-built with plain Tailwind classes and hand-rolled
primitives (dialog, focus trap, badges, buttons per page). The owner wants
one coherent improvement cycle — not a deferred backlog — in this order:

1. **Multi-arch Docker (ARM) first** — small, independent, unblocks ARM users.
2. **Animate UI foundation** — shadcn-style components on Radix primitives,
   with Animate UI animated imports, *before* any page content changes.
   Changing pages first would mean rebuilding them on the new foundation.
3. **Page content on the new foundation** — dashboard, server row actions,
   connect guides, VMCP tool picker, empty/loading states, password toggle,
   logo, responsive layout.

## Goals

- GHCR Docker image published as a multi-arch manifest (`linux/amd64` +
  `linux/arm64`) on the existing beta/stable triggers; binaries unchanged.
- A shared component layer in `ui/src/components/ui/` following the shadcn
  copy-in model: our own source, Radix primitives via `@animate-ui/react`,
  Tailwind v4 theme tokens, `AnimateUIProvider` at the app root.
- All existing pages rebuilt on that layer without changing their API
  contracts, routes, or behavior (except where a goal below says so).
- Dashboard shows three meaningful stat cards (servers, virtual MCPs,
  virtual keys) built on the shared Card/Empty/Skeleton primitives.
- Servers list: row actions become a dropdown menu; Enable/Disable is a
  first-class menu item (new `PUT /api/mcp-servers/{id}` call with
  `{ enabled }` only) — no dialog round-trip.
- Every list page has a real empty state; every data-consuming surface
  shows skeleton placeholders while pending (global convention, not
  per-page improvisation).
- VMCP rule and key-grant pattern entry becomes a **dynamic tool picker**:
  selecting a server fetches its cached tool snapshot
  (`GET /api/mcp-servers/{id}/tools`, already available) and the user
  checks tools to include/exclude. Free-text glob input is removed from
  those forms. Saved selections serialize per (target, server) group as
  exact-name `tool_pattern` rules with explicit `server_id` scoping on
  key grants (Decisions D2) — a grant for a tool can never be applied
  through the wrong upstream server.
- Client connect guides: code blocks with copy buttons showing how to
  connect a client to FMCP (union `/mcp` and per-VMCP `/mcp/{slug}`),
  for streamable HTTP and SSE, with `Authorization: Bearer <fmk_...>`
  virtual-key auth. Guides derive the base URL from
  `public_base_url`-aware origin logic (same source the app already uses).
- FMCP logo used in the shell (sidebar/header) and login; `logo.webp`
  optimized and placed under `ui/src/assets/` per Vite convention.
- Password visibility toggle on login (and any password field rendered
  statically).
- Layout responsive down to mobile: collapsible sidebar, tables scroll
  or stack, forms wrap.
- `CONSTRAINTS.md` untouched in strength; all gates stay green.

## Non-goals

- No change to the binary release matrix (already builds aarch64-musl).
- No change to glob *syntax* in `fmcp-core` (`*` include-all remains
  valid for API consumers; only the UI stops asking humans to type
  patterns). One deliberate matcher correction is in scope: key-grant
  visibility becomes per-(target, server) scoped instead of per-target
  global (Decisions D2) — previously an include for one server inside a
  VMCP hid other servers' tools via the shared `has_include` flag.
  VMCP-type grants in the picker list that VMCP's preview tools grouped
  by originating server (`preview-tools` gains an additive `server_id`
  field, D2).
- No backend aggregates beyond: the one-field enable/disable update
  (endpoint and `enabled` field already exist), thin
  `GET /api/virtual-keys/{id}/grants` (D1), `server_id` scoping on key
  grants (D2), additive `server_id` on preview tools (D2), and additive
  `public_base_url` on `/api/me` (D6).
- No i18n, no dark-mode toggle (theme tokens may reserve slots, but no
  toggle UI in this cycle).

## Anti-goals (failure looks like)

- Pages rebuilt twice (once on hand-rolled classes, once on Animate UI).
- A picker that silently drops a stored pattern it cannot represent.
- Skeleton/empty states that flash wrong content or mask real errors.
- Visual motion that breaks keyboard navigation, focus trap, or the
  existing `data-testid` contract.

## Constraints

- Stack: React 19, Vite 8, Tailwind CSS v4 (`@tailwindcss/vite`), React
  Router 8, TanStack Query 5. No framework swap.
- Animate UI integration follows its documented model
  (https://animate-ui.com/docs/installation): components are shadcn-style
  source in-repo; only primitive imports come from `@animate-ui/react`
  (Radix-backed). Packages: `@animate-ui/react`, `motion`, single-package
  `radix-ui` (exact pins; D5 — `@radix-ui/*` only if the spike proves
  `@animate-ui/react` requires the scoped packages), `class-variance-authority`,
  `clsx`, `tailwind-merge`, `lucide-react`. Versions pinned exact in
  `ui/package.json` (existing repo rule: no `^`/`~`).
- `CONSTRAINTS.md` floor applies: no suppression comments, no stub or
  unfinished-work code, no skipped/deleted tests without a reason, clippy/fmt/semgrep/
  gitleaks clean, changed-line coverage ≥ 80% for Rust changes; UI tests
  run via `npm test` in `ui/` (node --test) plus typecheck/build.
- All UI strings remain English; every interactive element keeps a
  `data-testid` (`<entity>-<element>-<qualifier>`), extended — not
  renamed — for existing elements where feasible.
- API contract changes are limited to the owner-approved additive set in
  Decisions D1/D2/D6; nothing else changes shape.
- `scripts/check-release-workflows.mjs` must pass after workflow changes;
  extend its checks for the arm64 platform property instead of weakening.

## Approaches considered

**A. shadcn-style components + Animate UI primitive swap (chosen).**
Install shadcn-pattern components (button, dialog, dropdown-menu, input,
label, select, checkbox, skeleton, card, badge, table, sidebar/sheet)
as repo source on Radix, then swap primitive imports to
`@animate-ui/react` per its CLI/docs model; one `AnimateUIProvider`
wrapping the app. *Trade-off:* largest up-front component work, but the
foundation is ours, documented, and every later page change builds on it
instead of being redone.

**B. Direct `@animate-ui/react` imports, hand-styled.**
Fewer files initially, but we own look-and-feel and accessibility details
that shadcn components already encode. Rejected: duplicates the work
Animate UI's documented model exists to avoid.

**C. Per-page gradual migration.**
Pages migrate one at a time. Rejected by the owner: it is the
work-twice outcome this cycle exists to prevent.

## Design

### Phase 0 — ARM Docker (first, independent)

- `Dockerfile`: parameterize the Rust target via build args
  (`TARGETARCH` from BuildKit, falling back to an explicit `FMCP_TARGET`
  arg for local builds). The builder stage compiles for the target arch:
  `x86_64-unknown-linux-musl` → amd64, `aarch64-unknown-linux-musl` →
  arm64. RuntimeCOPY path uses the parameterized target dir. UI stage
  stays arch-neutral.
- `.github/workflows/docker.yml`: publish
  `platforms: linux/amd64,linux/arm64` (BuildKit multi-arch; QEMU already
  set up). Keep tags/triggers identical. Accept slower arm64 emulation
  build or move to a native arm runner if available — builder's call,
  recorded in the plan.
- `scripts/check-release-workflows.mjs`: add a check that docker.yml
  publishes `linux/arm64` and the Dockerfile does not hardcode the x86_64
  musl target; keep all existing checks.
- `docs/release.md`: note multi-arch manifest; `docker run` examples stay
  unchanged (manifest resolves per host arch).
- Verify: `docker buildx build` for both platforms locally (or CI dry
  run), `docker buildx imagetools inspect` shows both manifests; existing
  local harness in `scripts/check-release-workflows.test.mjs` extended.

### Phase 1 — Component foundation (before any page redesign)

Create the shared layer and prove it in isolation:

- Dependencies (exact pins): `@animate-ui/react`, `motion`, `radix-ui`,
  `class-variance-authority`, `clsx`, `tailwind-merge`, `lucide-react`.
  Install contract per Decisions D5 (`components.json` + `@/` alias
  adopted; spike-gated in Phase 1 Step 1).
- `ui/src/lib/utils.ts`: `cn()` (clsx + tailwind-merge), shadcn convention.
- `ui/src/components/ui/`: button, input, label, textarea, select,
  checkbox, dialog, dropdown-menu, skeleton, card, badge, table, alert,
  sheet (mobile sidebar), separator, switch (enable/disable affordance),
  scroll-area if needed. Each is shadcn-shaped source; primitive imports
  from `@animate-ui/react` Radix primitives; `data-testid` passthrough
  where the pattern allows.
- `ui/src/styles.css`: extend the existing `@theme` tokens with the
  shadcn token set mapped to current palette names (surface/ink/muted/
  accent/line preserved as values change under the name), plus
  `--radius` scale. Existing utility classes (`bg-surface`, `text-muted`,
  `border-line`) keep working during migration.
- `ui/src/main.tsx`: wrap app in `AnimateUIProvider` (default tempo), and
  keep `QueryClientProvider`/`BrowserRouter` order stable.
- `ui/src/components/EmptyState.tsx` + `ui/src/components/LoadingState.tsx`
  (skeleton compositions): the global empty/loading convention every page
  adopts — icon/illustration slot, title, description, optional action;
  skeleton blocks matched to table/card/form shapes.
- `ui/src/components/CodeBlock.tsx`: code block with per-block copy button
  (extends the clipboard pattern already proven in `KeyCreatedDialog`),
  language label, `data-testid`s.
- Logo: optimize `logo.webp` (resize/convert if needed; target < 100 KB),
  commit at `ui/src/assets/logo.webp`, import in Layout + Login. Keep the
  root original out of git focus: it is untracked today; the optimized
  asset is the tracked copy (builder removes the root file from the
  working tree only if the owner agrees — otherwise leaves it untracked).
- Retire hand-rolled `Modal.ts`/`modalFocus.ts` once Dialog replaces them
  everywhere; their focus-trap behavior is superseded by the Radix dialog
  used through Animate UI. Tests that pinned the old component are
  replaced by tests for the new usage (documented in commit messages).

### Phase 2 — Shell + pages on the foundation

Rebuild, in this order, keeping routes and API calls identical unless noted:

1. **Layout/Shell**: shadcn Sidebar on desktop; Sheet drawer under the
   mobile breakpoint; logo + nav + email/logout; responsive paddings.
   `data-testid`s preserved (`layout-nav-*`, `layout-logout-button`, …).
2. **Login**: Card form, password visibility toggle (eye icon button,
   `aria-pressed`, input type switches password/text), logo. Redirect
   logic untouched.
3. **Dashboard (Home)**: three stat cards (total servers, virtual MCPs,
   virtual keys) from existing list endpoints (`useServers`, `useVmcps`,
   `useVirtualKeys`); each card links to its page; skeleton while pending;
   EmptyState when all are zero with a get-started action. No new backend
   aggregate endpoint in this cycle.
4. **Servers**: table on shared Table; row actions collapse into a
   DropdownMenu (Edit, Test connection, Tools, Enable/Disable, Authorize
   when `needs_reauth`, Delete with inline confirm moved into the menu or
   an AlertDialog — builder picks the accessible pattern and keeps the
   existing testids' intent). Enable/Disable calls
   `PUT /api/mcp-servers/{id}` with `{ enabled: boolean }` via a new
   `useSetServerEnabled` hook beside existing mutations; row reflects the
   switch without opening the edit dialog. Tools dialog lists snapshot
   tools (already fetched). EmptyState for zero servers; skeleton table
   while pending.
5. **Virtual MCP form + Grants editor — tool picker** (model per
   Decisions D3/D4; grants editor seeded from the new GET endpoint, D1):
   - One editor *group* per (target, server) — never one row per pattern.
     Each group holds an include set and an exclude set; a group in a
     single mode shows one checklist (checked = that mode's tools), a
     group with both sides stored shows both checklists in a "Mixed
     rules" state and round-trips losslessly.
   - Server chosen → fetch its snapshot (`useServerTools`) → checkbox
     list (name + description/title when present) + search filter +
     select/clear-visible. VMCP rules serialize per server (already
     server-scoped rows). Key grants serialize with `server_id` scope
     (D2); VMCP targets group preview tools by originating server.
   - "All tools" in Include mode emits the single `*` include (today's
     include-all semantics); in Exclude mode it emits `*` exclude.
   - Stale/absent snapshot: show snapshot state honestly (`stale`,
     `fetched_at`, "connect the server to load its tools" / 404) — never
     a fake list; stored selections render as preserved chips (D4) and
     the group stays saveable untouched.
   - Legacy/custom/missing patterns render as removable chips, preserved
     verbatim on save, never silently dropped or converted.
   - Wire mappers extended (`toVmcpToolsInput`, `toGrantInput(s)`) and
     unit-tested, incl. round-trip of mixed/legacy sets.
6. **Connect guides**: a "Connect" surface (dashboard section and/or per-key
   help — builder picks the least surprising placement and states it)
   with CodeBlocks:
   - Streamable HTTP: `claude mcp add --transport http fmcp <base>/mcp
     --header "Authorization: Bearer <fmk_...>"` style commands per client
     the README names (Claude Code, Cursor, Copilot, Codex, VS Code) —
     exact per-client command chosen from each client's documented MCP
     HTTP config, verified at build time.
   - SSE variant `/mcp/sse` (+ `/mcp/{slug}/sse`) and per-VMCP
     `/mcp/{slug}` variant, both streamable and SSE.
   - Base URL per Decisions D6: `/api/me` gains additive
     `public_base_url`; the guide prefers it, else `window.location.origin`,
     with an editable per-session override. `public_base_url` is the
     deployment *origin* (e.g. `https://hello-world.example.com`) — the
     guide appends `/mcp`, `/mcp/{slug}`, `/mcp/sse`, `/mcp/{slug}/sse`;
     it never includes the `/mcp/{slug}` suffix itself (OAuth callbacks
     and the host-trust allowlist derive from the origin form).
     Placeholder token (`fmk_...` style fake)
     in snippets, never a real key; where a key is selected in UI, the
     snippet may interpolate the one-time token only in the
     created-dialog flow (existing behavior).
7. **Virtual Keys page**: rebuilt on Card/Table/Dialog; token dialog uses
   shared Dialog + CodeBlock copy; revoke/expire states via Badge.
8. **Logs page**: rebuilt on Table + skeleton/empty states; behavior
   (polling, filters) unchanged.

### Responsive rules (global)

- Breakpoints follow Tailwind defaults. Sidebar hidden < `md`, Sheet
  drawer instead. Tables wrapped in horizontal scroll on small screens
  (existing `overflow-x-auto` pattern kept, now via shared Table).
- Forms: grid → single column on mobile; rule rows wrap.
- Touch targets ≥ 40 px on interactive elements (builder verifies the
  shared primitives meet this).

### Testing & gates

- UI unit tests (`node --test`, existing harness): extend
  `virtual.test.ts` (picker serialization incl. legacy-pattern
  preservation), `servers.test.ts` (enable/disable input mapping),
  add tests for CodeBlock copy fallback and password toggle logic where
  pure helpers exist. Component-level tests follow existing happy-dom
  patterns only where the harness already supports them; otherwise the
  pure-mapper rule applies (no tautological DOM tests).
- `scripts/check-release-workflows.test.mjs`: extend for arm64 checks.
- Gates per CONSTRAINTS.md: `npm run check:fast`, `check:task`,
  `check:full` (incl. workflow guard), `cd ui && npm run build`,
  `cd ui && npm test`, plus a browser smoke pass (desktop + mobile
  widths) over login, dashboard, servers dropdown/enable, VMCP picker,
  connect guide copy — recorded in the plan as manual steps with
  screenshots where the tooling supports them.
- Coverage: Rust unchanged except possibly none; UI coverage follows the
  existing node-test practice (no new coverage tooling in this cycle).

## File-level impact (expected)

- Modify: `Dockerfile`, `.github/workflows/docker.yml`,
  `scripts/check-release-workflows.mjs` (+ test), `docs/release.md`.
- Create: `ui/src/components/ui/*`, `ui/src/components/{EmptyState,LoadingState,CodeBlock}.tsx`,
  `ui/src/lib/utils.ts`, `ui/src/assets/logo.webp`.
- Modify: `ui/package.json` (+ lockfile), `ui/src/styles.css`,
  `ui/src/main.tsx`, `ui/src/App.tsx`, `ui/src/pages/{Layout,Login,Servers,VirtualMcp,VirtualKeys,Logs}.tsx`,
  `ui/src/pages/views/{ServerForm,VmcpForm,GrantsEditor,KeyCreatedDialog,ServerStatusBadge}.tsx`,
  `ui/src/api/{servers,virtual}.ts` (+ tests).
- Modify (contract work, D1/D2/D6): additive migration
  `0011_grant_server_scope.sql`, `crates/fmcp-store/src/virtual.rs` +
  `virtual_keys.rs` (Grant.server_id, '' sentinel), `crates/fmcp-core/
  src/grants.rs` (ResolvedGrant.server_id, scoped visibility),
  `crates/fmcp-server/src/handlers/{virtual_keys,virtual_mcp,admin,mount}.rs`
  (GET grants, preview server_id, me public_base_url, core_grants
  mapping + inbound fingerprint), `crates/fmcp-server/src/lib.rs` (route).
- Retire: `ui/src/components/Modal.ts`, `ui/src/components/modalFocus.ts`
  (+ their tests, replaced) once Dialog covers all call sites.
- Untracked today and untouched by design: `data/` (runtime state).

## Open decisions left to the builder (with defaults)

- arm64 build strategy: BuildKit + QEMU in the existing workflow
  (default) vs native `ubuntu-24.04-arm` runner like release.yml uses
  for binaries (prefer native if cost/latency is favorable; state choice).
- Dropdown delete-confirm pattern: inline menu confirm vs AlertDialog
  (default: AlertDialog via shared primitives, testids preserved).
- Connect-guide placement: dashboard section (default) per client tabs
  vs per-VMCP/key dialogs; keep one canonical surface to avoid drift.
- Exact per-client connect commands for Cursor/Copilot/Codex/VS Code:
  verify against each client's current docs at build time; Claude Code
  form is already proven in acceptance docs.
- (Resolved — see Decisions D1–D6. Nothing in the builder-check pile
  remains open.)

## Decisions (builder-check resolution, owner directed maximal/best-practice)

The owner directed: choose the best-practice option, maximal effort, no
minimizing; and a hard requirement — a grant for a tool must never land
on the wrong MCP server. Each builder-check question is resolved:

**D1 — Grants readback endpoint (approved).** Add thin
`GET /api/virtual-keys/{id}/grants` → `Vec<Grant>` in store wire shape
(`{ target: { Server|Vmcp: id }, server_id?, tool_pattern?, mode }`),
owner-only, 404 for unknown key. `grants_for_key` already exists in the
store. The GrantsEditor seeds from stored grants (via `useKeyGrants`),
so selections, mixed modes, and legacy patterns round-trip instead of
being re-authored blank. PUT handler response gains the same shape for
consistency.

**D2 — Server-scoped key grants (the correctness fix).**
Root cause verified in `fmcp-core/src/grants.rs`: `key_grant_visible`
tests raw tool names with one shared `has_include` per target, so (a) a
VMCP-target include for `get_users` matches that name on *every* server
inside the VMCP, and (b) an include scoped to server A hides
server-B-only tools. Fix, additive and backward compatible:
- `ResolvedGrant` and store `Grant` gain `server_id: Option<String>`
  (`None` = target-wide legacy grant, still valid).
- Migration `0011_grant_server_scope.sql`: `ALTER TABLE
  virtual_key_grants ADD COLUMN server_id TEXT NOT NULL DEFAULT ''`
  (`''` = unscoped, same sentinel convention as `tool_pattern`);
  extend the UNIQUE index to `(key_id, target_kind, target_id,
  server_id, tool_pattern, mode)`.
- Matcher: `has_include` computed per (target, server): grants with
  `server_id = Some(s)` count only for server `s`; unscoped grants apply
  to all servers of the target. Pattern match uses the raw name within
  that server — collision-free by construction.
- Wire: `GrantInput.server_id?: string` (validated: for server targets
  must equal target server; for VMCP targets must be a server that has
  rules in that VMCP — validate against `tools_for_vmcp`).
- `preview-tools` gains additive `server_id` per tool so the UI groups
  by originating server. Direct server grants set `server_id = target`.
- Inbound fingerprint (`handler.rs` grant hashing) must include
  `server_id` so scope changes invalidate cached views.

**D3 — Picker data model: groups with include+exclude sets.**
Editor unit = group per (target, server). Each group carries
`include: Set<pattern>` and `exclude: Set<pattern>` (exact names or
preserved legacy globs as chips, D4). UI: mode toggle Include/Exclude
switches the checklist; a group stored with both sides shows both
checklists ("Mixed") and never drops a side on mode switch.
Serialization rules: Include with empty set → no include rules (group
contributes nothing; UI warns "no tools selected");
`*` include coexisting with excludes is allowed and shown with a hint
("include wins — exclusions have no effect"); two groups for the same
(target, server) merge into one on load. "All tools" emits `*` in the
active mode.

**D4 — Legacy pattern chips: classification and affordances.**
A stored pattern is *exact* iff it contains no glob metacharacters
(`*`, `?`, `[`) — checked by a pure `isExactToolName` helper mirroring
`fmcp-core`'s `glob` crate semantics. `*` is the All-tools state, not a
chip. Everything else (globs, exact names missing from the current
snapshot, patterns on snapshot-less servers) renders as a chip labeled
with pattern + mode; chips are removable individually (with the group
save persisting the removal), never editable in place — removal +
re-pick is the edit path. Untouched groups with chips save losslessly.

**D5 — Animate UI install contract: adopt the official model.**
Phase 1 Step 1 spike: add `components.json` (shadcn config), `@/*` path
alias in `ui/tsconfig.json` + `ui/vite.config.ts`, install
`@animate-ui/react` + `motion` + `radix-ui` (single-package Radix, exact
pins), copy in shadcn components from the project's generated set, then
swap imports per Animate UI docs (CLI `animate` where it works cleanly;
hand-swap otherwise — same end state). Spike success criteria:
`npm run build` + `npm test` green with Button/Dialog/DropdownMenu/
Skeleton live on `@animate-ui/react` imports and existing testids/routes
unchanged; node --test harness keeps working (alias only at build/test
resolution level — if `.ts`-extension imports conflict, relative imports
stay inside tests; builder records the outcome in the plan). If the CLI
cannot run cleanly against Tailwind v4, hand-swap is the approved
fallback, not a blocker.

**D6 — Connect base URL: `public_base_url` on `/api/me` (approved).**
`MeResponse` gains additive `public_base_url: Option<String>` sourced
from `state.cfg.public_base_url` (normalized: trailing slash trimmed).
Semantics confirmed in `fmcp-core/src/config.rs`: it is the deployment
origin for OAuth callbacks and host trust — e.g.
`https://hello-world.example.com`. The guide builds
`<origin>/mcp`, `<origin>/mcp/{slug}`, `<origin>/mcp/sse`,
`<origin>/mcp/{slug}/sse` (and message endpoints where client config
needs them). Fallback chain: `public_base_url` → `window.location.origin`
→ user-editable override field in the guide (per-session state, not
persisted). UI `Me` type extended; existing session tests updated.

## Risks

- Animate UI CLI (`animate all`) expects `components.json` (shadcn
  config); if the CLI flow fights this repo's Tailwind v4 setup, hand-swap
  imports per component instead — same result, more edits. The plan must
  spike this first in Phase 1.
- Exact-name rules freeze upstream renames: a renamed tool drops out of
  the VMCP silently (same failure mode as today's typo'd globs, but now
  visible in the picker as a missing/unchecked legacy chip). Mitigation:
  the preserved-pattern chip + preview-tools visibility; no auto-repair
  in this cycle.
- Matcher behavior change (D2): `has_include` becomes per-(target,
  server) instead of per-target global. Grants written under the old
  global semantics may expose *more* tools than before in one edge:
  a VMCP-wide legacy include (`server_id` unset) still applies to every
  server in the VMCP, but a server-scoped include no longer hides other
  servers' tools. This is a bug fix (cross-server leakage), called out
  in the changelog; no data migration rewrites stored rows.
- Bundle size: Radix + Motion adds weight to the embedded UI; acceptable
  for an admin surface, but the build must stay well under the release
  artifact budget (< 100 MB binary is unaffected materially).
