# FMCP Animate UI Foundation + Multi-Arch Docker Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship multi-arch (amd64+arm64) Docker, then rebuild the admin UI on a shared Animate UI component foundation, then rebuild every page on it — including server-scoped key grants (D2) so a tool grant can never land on the wrong upstream server.

**Architecture:** Phase 0 (Docker, independent) → Phase 1 (contract backend D1/D2/D6 + component foundation spike) → Phase 2 (pages). Backend contract changes land before the picker UI that consumes them. All UI work keeps routes, `data-testid`s, and API shapes (except the approved additive D1/D2/D6 set).

**Tech Stack:** Rust (axum, sqlx/SQLite, fmcp-core grants matcher), React 19 + Vite 8 + Tailwind v4 + TanStack Query 5, `@animate-ui/react` + `motion` (Radix primitives), shadcn-style copy-in components, exact-pinned npm deps.

**Spec:** `docs/superpowers/specs/2026-12-12-fmcp-ui-foundation-design.md` (Decisions D1–D6 are normative)

> **Status (2026-12-13): EXECUTED** on branch `feat/animate-ui-foundation-arm` — 12 task commits `18a6ba3` (T1 ARM Docker) → `dbb6acb` (T2+T3 D1/D2/D6) → `671c7f6` (T4 install) → `b47cb7d` (T5 foundation+logo) → `00bf397` (T6 API client) → `19fdd55` (T7 ToolPicker) → `dea5f88` (T8 shell/login) → `0a84139` (T9 dashboard/guides) → `3a9be33` (T10 servers) → `3f843df` (T11 picker pages) → `d9be297` (T12 logs/retire/gates). Checkboxes backfilled 2026-12-13 from those commits; the 2 steps left unchecked carry their own notes (T1 Step 6 docker buildx env limit; T12 Step 5 interactive visual smoke — HTTP smoke substituted, recorded in `d9be297`). Task 11's planned commit subject (`feat(ui): VMCP + grants tool picker on shared groups model`) was implemented as `feat(ui): picker-based VmcpForm/GrantsEditor, keys/logs on foundation` (`3f843df`, Logs pulled forward); T12 commit subject kept as planned.

## Global Constraints

- `CONSTRAINTS.md` floor applies in full: no suppression comments, no stubs or unfinished-work markers, no skipped/deleted tests without a reason in the commit message, clippy `-D warnings` + fmt + semgrep + gitleaks clean, changed-line Rust coverage ≥ 80%.
- npm deps pinned EXACT (no `^`/`~`) in `ui/package.json`; lockfile committed.
- All UI strings English; every interactive element keeps/extends `data-testid` (`<entity>-<element>-<qualifier>`), never renames existing ones.
- API changes limited to additive D1/D2/D6. `public_base_url` is an origin only (`https://hello-world.example.com`); guides append `/mcp…`.
- Touch targets ≥ 40px; sidebar hidden < `md` (Sheet drawer instead); tables scroll-x on small screens.
- Commits English, conventional prefixes (`feat:`, `fix:`, `build:`, `docs:`, `refactor:`). Use the eval `commit` namespace per-hunk where the tree has unrelated changes; otherwise plain `git add` of the task's files only. Never stage `data/` or root `logo.webp`.

## Review Focus

1. **Same tool name on two servers inside one VMCP** — grant `get_users` scoped to server A must not expose server B's `get_users` (D2 core regression).
2. **Legacy unscoped grant (`server_id=''`)** — wide old grants must keep applying VMCP-wide after migration; a server-scoped include must not hide other servers' tools.
3. **Picker round-trip of mixed/legacy rules** — opening + saving VmcpForm/GrantsEditor untouched must serialize byte-identical rule sets (chips preserved, `*` kept, both include+exclude sides kept).
4. **Snapshot-less/stale server in picker** — 404/no-snapshot shows honest empty state + chips, never a fake list, and the group still saves losslessly.
5. **Connect guide behind TLS proxy** — guide URL must use `public_base_url` origin, never `window.location.origin` when the former is set; snippets never contain a real token.
6. **Existing testids + focus trap after Modal→Dialog swap** — keyboard trap/Escape/restore-focus behavior preserved by Radix Dialog.

---

### Task 1: Phase 0 — multi-arch Docker (amd64 + arm64)

**Files:**
- Modify: `Dockerfile`
- Modify: `.github/workflows/docker.yml`
- Modify: `scripts/check-release-workflows.mjs` (additive checks only)
- Test: `scripts/check-release-workflows.test.mjs` (extend GOOD fixture + one mutation per new check)
- Modify: `docs/release.md` (multi-arch note)

**Interfaces:**
- Consumes: nothing.
- Produces: `docker buildx build --platform linux/amd64,linux/arm64` publishes one manifest; guard script rejects regressions.

- [x] **Step 1: Write the failing guard checks**
  In `scripts/check-release-workflows.mjs`, after the existing docker.yml checks, add:
  ```js
  check(docker.includes("linux/arm64"), "docker.yml: must publish linux/arm64 (multi-arch manifest)");
  check(docker.includes("linux/amd64"), "docker.yml: must publish linux/amd64 (multi-arch manifest)");
  check(!docker.includes("Dockerfile targets musl x86_64"), "docker.yml: stale single-arch comment — remove the x86_64-only note");
  check(dockerfile.includes("TARGETARCH"), "Dockerfile: must derive musl target from TARGETARCH (multi-arch)");
  check(!dfl.some((l) => l.includes("--target x86_64-unknown-linux-musl")), "Dockerfile: must not hardcode the x86_64 musl target");
  ```
  Extend the `GOOD` fixture in the test with `linux/amd64,linux/arm64`, `TARGETARCH`, and a non-hardcoded `--target ${FMCP_TARGET}` line; add one mutation test per new check (drop `linux/arm64`, re-hardcode target) asserting the guard fails naming the property.
- [x] **Step 2: Run guard test — expect FAIL**
  Run: `node --test scripts/check-release-workflows.test.mjs`
  Expected: FAIL (new checks unmet).
- [x] **Step 3: Parameterize the Dockerfile**
  - Add before builder stage: `ARG FMCP_TARGET` is NOT the mechanism — use BuildKit's predefined `TARGETARCH` declared in the builder stage: `ARG TARGETARCH`.
  - Builder `RUN` becomes a case mapping `amd64 → x86_64-unknown-linux-musl`, `arm64 → aarch64-unknown-linux-musl`, failing loudly (`exit 1` with message) on anything else before `rustup target add`; build `--target $FMCP_TARGET`.
  - Final stage `COPY --from=builder` uses the same mapping: `COPY --from=builder /src/target/${FMCP_TARGET:-x86_64-unknown-linux-musl}/release/fmcp /fmcp` — implement as a shell-resolved variable in the builder stage that writes the binary to a fixed path (`/out/fmcp`) and `COPY --from=builder /out/fmcp /fmcp` (cleaner; avoids duplicating the case). Keep UI stage arch-neutral. Keep CMD/USER/HEALTHCHECK untouched.
- [x] **Step 4: Widen the workflow**
  `docker.yml`: `platforms: linux/amd64,linux/arm64`; fix the step name/comment (drop "(x86_64; Dockerfile targets musl x86_64)"); keep QEMU step and all tags/triggers. Strategy call (record in plan update): keep QEMU on `ubuntu-latest` — same runner as today; native arm runner (`ubuntu-24.04-arm`) is an optional follow-up, not this task.
- [x] **Step 5: Docs**
  `docs/release.md`: one line under the channel table — Docker tags are multi-arch manifests (amd64+arm64); `docker run`/pull examples unchanged.
- [ ] **Step 6: Verify**
  Run: `node scripts/check-release-workflows.mjs && node --test scripts/check-release-workflows.test.mjs`
  Expected: guard ok; tests pass.
  Run: `docker buildx build --platform linux/amd64,linux/arm64 -t fmcp:multiarch-test .` (if docker unavailable in env, record that and rely on guard + CI; do not fake it)
  Expected: builds both, or env-limitation noted.
  > _Backfill note (2026-12-13): docker buildx tidak dijalankan di env ini (tidak ada docker/daemon) — verifikasi bertumpu pada guard script + CI, sesuai fallback yang tertulis di step ini._

- [x] **Step 7: Commit**
  `build(docker): publish multi-arch amd64+arm64 image`

---

### Task 2: D2 backend — server-scoped grants (migration + store + core matcher)

**Files:**
- Create: `crates/fmcp-store/migrations/0011_grant_server_scope.sql`
- Modify: `crates/fmcp-store/src/virtual.rs` (`Grant.server_id: Option<String>`, serde `skip_serializing_if = "Option::is_none"`)
- Modify: `crates/fmcp-store/src/virtual_keys.rs` (`set_grants` INSERT, `grants_for_key` SELECT)
- Modify: `crates/fmcp-core/src/grants.rs` (`ResolvedGrant.server_id`, `key_grant_visible` scoping, tests)
- Modify every `ResolvedGrant {` / `Grant {` literal: `crates/fmcp-mcp/src/inbound/handler.rs` (2 test sites), `crates/fmcp-mcp/tests/inbound_http.rs`, `crates/fmcp-mcp/tests/relay.rs`, `crates/fmcp-server/src/handlers/mount.rs` (`core_grants`), `crates/fmcp-server/src/handlers/virtual_mcp.rs` (self-grant)
- Test: existing suites in those files (extend)

**Interfaces:**
- Consumes: nothing.
- Produces: `Grant { target, server_id: Option<String>, tool_pattern: Option<String>, mode }`; `ResolvedGrant { target, server_id: Option<String>, tool_pattern, mode }`; `''` in DB = unscoped (`None`).

- [x] **Step 1: Write failing tests**
  - Core (`grants.rs` tests): (a) VMCP with servers A,B both exposing `get_users`; scoped include `{Vmcp(v1), server_id: Some(A), "get_users", Include}` exposes only A's tool (exposed name under vmcp slug is same shape — assert via `ToolSource::Vmcp(_, server_id, _)` of the single result); (b) legacy unscoped include `"get_*"` exposes both A and B; (c) scoped include on A + unscoped exclude `"get_users"` → A visible (include wins), B hidden; (d) scoped include on A only → B's tools hidden only if B has no grant of its own in that group (per-(target,server) `has_include`), B tool `only_b` with no B grant stays visible via an unscoped `All`… keep assertions to (a)-(c) plus: scoped exclude on A does not exclude B's same-named tool.
  - Store: round-trip `server_id: Some("srv-1")` through `set_grants`/`grants_for_key`; `None` reads back `None`; duplicate scoped pair conflicts (UNIQUE).
- [x] **Step 2: Run — expect FAIL (compile)**
  Run: `mise exec -- cargo test -p fmcp-core grants && mise exec -- cargo test -p fmcp-store virtual`
  Expected: FAIL (missing field / red tests).
- [x] **Step 3: Migration `0011_grant_server_scope.sql`**
  ```sql
  ALTER TABLE virtual_key_grants ADD COLUMN server_id TEXT NOT NULL DEFAULT '';
  CREATE UNIQUE INDEX idx_virtual_key_grants_scoped_unique
    ON virtual_key_grants (key_id, target_kind, target_id, server_id, tool_pattern, mode);
  ```
  Note: SQLite cannot drop the old table-level UNIQUE inline; dropping it requires a table rebuild — do NOT rebuild (additive contract). The new index makes scoped duplicates conflict; old index still constrains `('', pattern)` legacy rows. Document this in the migration comment. (sqlx `migrate!` picks the file up automatically.)
- [x] **Step 4: Store changes**
  `Grant` gains `pub server_id: Option<String>` with `#[serde(default, skip_serializing_if = "Option::is_none")]`. `set_grants`: INSERT includes `server_id` bound as `grant.server_id.as_deref().unwrap_or("")`. `grants_for_key`: SELECT adds `server_id`, map `"" → None`.
- [x] **Step 5: Core matcher scoping**
  `ResolvedGrant` gains `pub server_id: Option<String>`. Change `key_grant_visible(grants, tool)` → `key_grant_visible(grants, server_id: &str, tool: &str)`: applicable grants = `g.server_id.is_none() || g.server_id.as_deref() == Some(server_id)`. Include/exclude evaluation runs over applicable grants only. Call sites in `visible_tools`: VMCP branch passes `upstream.server_id`; direct-server branch passes `upstream.server_id` (target already equals it). Update the `grant()` test helper to take `server_id: Option<&str>`; existing tests pass `None` (legacy-wide behavior preserved).
- [x] **Step 6: Fix all literals**
  `core_grants` maps `server_id: g.server_id`. Self-grant in `virtual_mcp.rs` preview: `server_id: None`. Test literals: add `server_id: None` except new scoped tests. Fingerprint in `crates/fmcp-mcp/src/inbound/handler.rs` (~line 368): after `g.tool_pattern.hash(...)` add `g.server_id.hash(&mut hasher);`.
- [x] **Step 7: Run — expect PASS**
  Run: `mise exec -- cargo test -p fmcp-core -p fmcp-store -p fmcp-mcp -p fmcp-server`
  Expected: PASS (all).
- [x] **Step 8: Commit**
  `feat(grants): scope key grants per upstream server (D2)`

---

### Task 3: D1 + D2 wire + D6 — GET grants, preview server_id, /api/me public_base_url

**Files:**
- Modify: `crates/fmcp-server/src/handlers/virtual_keys.rs` (`GrantInput.server_id`, validation, `get_grants` handler)
- Modify: `crates/fmcp-server/src/lib.rs` (route `GET /api/virtual-keys/{id}/grants` beside PUT)
- Modify: `crates/fmcp-server/src/handlers/virtual_mcp.rs` (`PreviewTool.server_id`, fill from `ToolSource::Vmcp(_, server_id, _)`)
- Modify: `crates/fmcp-server/src/handlers/admin.rs` (`MeResponse.public_base_url`, fill in `login` + `me` from `state.cfg.public_base_url`, trim trailing `/`)
- Modify: `ui/src/lib/session.ts` (`Me.public_base_url: string | null`)
- Test: server handler tests + existing `admin` tests; UI: `ui/src/api/client.test.ts` unaffected, session type is compile-time only.

**Interfaces:**
- Consumes: Task 2 (`Grant.server_id`).
- Produces: `GET /api/virtual-keys/{id}/grants → Vec<Grant>` (404 unknown key); `GrantInput.server_id?: string`; `PreviewTool.server_id: string`; `MeResponse { email, public_base_url: Option<String> }`.

- [x] **Step 1: Write failing tests**
  Server tests: GET grants returns stored scoped grant with `server_id`; PUT with `server_id` for vmcp target not in that VMCP's rules → 400 `validation_error` field `server_id`; PUT server-target with mismatched `server_id` → 400; preview-tools body contains `server_id`; `/api/me` includes `public_base_url` (set via test config, trailing slash stripped).
- [x] **Step 2: Run — expect FAIL**
  Run: `mise exec -- cargo test -p fmcp-server virtual_keys virtual_mcp admin`
  Expected: FAIL (404 route / missing fields).
- [x] **Step 3: Implement**
  - `GrantInput { ..., #[serde(default)] server_id: Option<String> }`. Validation in `set_grants`: target `Server(id)` → `server_id` must be `None` or `== id` (normalize: store `Some(id)`); target `Vmcp(id)` → if `Some(s)`, load `tools_for_vmcp(id)` and require some rule with `server_id == s`, else 400 `validation("server_id", "server is not part of this virtual mcp")`. Push `server_id` into `Grant`.
  - `get_grants` handler: 404 if key unknown; else `Json(repo.grants_for_key(&id).await?)`. Route: `.route("/api/virtual-keys/{id}/grants", get(...).put(...))` — check current registration shape in `lib.rs` and extend the same route entry.
  - `PreviewTool { exposed_name, server_slug, server_id, tool }`; in preview mapping take `server_id` from `ToolSource::Vmcp(_, server_id, raw)`.
  - `MeResponse` gains `pub public_base_url: Option<String>`; helper `fn normalized_public_base_url(state) -> Option<String>` trims trailing `/` (and treats empty as `None`); set in both `login` success body and `me`. `me()` needs `State<AppState>` — check current signature (`me(admin: AuthedAdmin)`) and add the extractor.
- [x] **Step 4: UI type**
  `Me { email: string; public_base_url: string | null }`.
- [x] **Step 5: Run — expect PASS**
  Run: `mise exec -- cargo test -p fmcp-server && cd ui && npm run typecheck`
  Expected: PASS.
- [x] **Step 6: Commit**
  `feat(api): grants readback, preview server_id, /api/me public_base_url (D1/D2/D6)`

---

### Task 4: Phase 1 spike — Animate UI install contract (components.json + @/ alias)

**Files:**
- Create: `ui/components.json`
- Modify: `ui/tsconfig.json` (`"paths": { "@/*": ["./src/*"] }`), `ui/vite.config.ts` (`resolve.alias` `@` → `src`), `ui/package.json` (+ lockfile)
- Modify (only if needed): `ui/src/api/*.test.ts` import style — record outcome; relative `.ts` imports in tests stay untouched unless the harness breaks.

**Interfaces:**
- Consumes: nothing.
- Produces: deps `@animate-ui/react`, `motion`, `radix-ui`, `class-variance-authority`, `clsx`, `tailwind-merge`, `lucide-react` (exact pins, versions resolved at install time and recorded here); `@/` resolves in both `tsc` and Vite.

- [x] **Step 1: Spike install + alias**
  `cd ui && npm install --save-exact @animate-ui/react motion radix-ui class-variance-authority clsx tailwind-merge lucide-react`. Add `components.json` (shadcn schema: style new-york, rsc false, tsx true, tailwind css `src/styles.css`, aliases `components: @/components`, `utils: @/lib/utils`, `ui: @/components/ui`, iconLibrary lucide). Add `@/` alias to tsconfig paths + vite resolve. Smoke: temporary file importing `cn` from `@/lib/utils` typechecks; delete smoke file after.
  Fallback (approved): if `@animate-ui/react` requires scoped `@radix-ui/react-*` packages instead of single-package `radix-ui`, install those exact pins and note it in the commit body.
- [x] **Step 2: Run — expect PASS**
  Run: `cd ui && npm run typecheck && npm test && npm run build`
  Expected: PASS with existing tests untouched (record any test-harness import fallout in the commit body; fix only harness-level resolution, never weaken assertions).
- [x] **Step 3: Commit**
  `feat(ui): install Animate UI + Radix stack, @/ alias, components.json`
  (Commit body records resolved versions + radix package decision.)

---

### Task 5: Phase 1 — shared component layer (`components/ui/*` + utils + theme + provider)

**Files:**
- Create: `ui/src/lib/utils.ts` (`cn`)
- Create: `ui/src/components/ui/{button,input,label,textarea,select,checkbox,dialog,dropdown-menu,skeleton,card,badge,table,alert,sheet,separator,switch,alert-dialog}.tsx` (shadcn-shaped, primitives from `@animate-ui/react`)
- Modify: `ui/src/components/ui/*.tsx` — replace/hand-swap primitive imports to `@animate-ui/react` per docs (CLI `animate` first; hand-swap fallback); each accepts `data-testid` passthrough where the primitive allows (spread `...props` onto root).
- Modify: `ui/src/styles.css` (add shadcn token set mapped onto existing names: keep `--color-surface/ink/muted/accent/line` values working; add `--radius-*` scale + any tokens the components reference)
- Modify: `ui/src/main.tsx` (wrap in `AnimateUIProvider`, keep provider order: `AnimateUIProvider > QueryClientProvider > BrowserRouter`)
- Create: `ui/src/components/{EmptyState,LoadingState,CodeBlock}.tsx`
- Create: `ui/src/assets/logo.webp` (optimized copy of root `logo.webp`, < 100 KB; tool: `cwebp`/`magick` — record command in commit body)
- Test: `ui/src/components/*.test.ts` — pure-helper tests only (copy fallback decision, password-toggle state helper if extracted, `cn` merge behavior)

**Interfaces:**
- Consumes: Task 4 deps + alias.
- Produces: importable primitives at `@/components/ui/<name>`; `EmptyState({title, description?, action?, "data-testid"})`; `LoadingState({variant: "table"|"cards"|"form", rows?})`; `CodeBlock({code, language?, testId})` with copy button + `copied` state (clipboard failure leaves text selected-visible, never claims success — mirrors `KeyCreatedDialog`).

- [x] **Step 1: Foundations**
  `utils.ts` cn; styles.css tokens; provider in main.tsx. Logo optimize + commit asset.
- [x] **Step 2: Components**
  Copy in shadcn components (or hand-write to the same shapes) with `@animate-ui/react` primitive imports. AlertDialog included (Servers delete confirm, Task 11). Sheet for mobile sidebar (Task 8). Switch for enable/disable affordance (Task 11 may use menu item + Switch in a detail row — builder keeps menu item primary).
- [x] **Step 3: Composite components**
  `EmptyState`, `LoadingState`, `CodeBlock` per Interfaces. CodeBlock copy: `navigator.clipboard.writeText` in try/catch; on failure show the code (already visible) and leave button label "Copy".
- [x] **Step 4: Tests + verify**
  Run: `cd ui && npm run typecheck && npm test && npm run build`
  Expected: PASS. Visual spot-check via dev server: render one of each primitive on a scratch route? No — do NOT add a scratch route to the shipped app; verify visually in Task 8 shell rebuild instead.
- [x] **Step 5: Commit**
  `feat(ui): shared Animate UI component layer, EmptyState/LoadingState/CodeBlock, logo asset`

---

### Task 6: API client extensions (picker + enable hooks + types)

**Files:**
- Modify: `ui/src/api/virtual.ts` (GrantInput.server_id, StoredGrant type, `useKeyGrants`, group types + mappers, `isExactToolName`)
- Modify: `ui/src/api/servers.ts` (`useSetServerEnabled`, `toServerEnabledInput`)
- Test: `ui/src/api/virtual.test.ts`, `ui/src/api/servers.test.ts` (extend)

**Interfaces:**
- Consumes: Tasks 2–3 wire shapes; existing `useServerTools`, `useVmcpPreview`.
- Produces:
  - `interface StoredGrant { target: { Server: string } | { Vmcp: string }; server_id?: string; tool_pattern?: string; mode: GrantMode }` (store wire shape from D1).
  - `interface GrantGroup { targetKind; targetId; serverId: string | null; all: boolean; include: string[]; exclude: string[] }` — editor unit (D3); `all=true` ⇒ single `all` grant, sets empty.
  - `interface VmcpGroup { serverId: string; include: string[]; exclude: string[] }` (VMCP rules are always server-scoped already).
  - `grantWireToGroups(grants: StoredGrant[]): GrantGroup[]`, `groupsToGrantInputs(groups): GrantInput[]`, `rulesToGroups(rules: VmcpToolRule[]): VmcpGroup[]`, `groupsToVmcpInputs(groups): VmcpToolInput[]`.
  - `isExactToolName(pattern: string): boolean` — false iff contains `*`, `?`, or `[`.
  - `useKeyGrants(keyId: string | null)` query `["virtual-key-grants", id]`, enabled when id non-null.
  - `useSetServerEnabled()` mutation PUT `{ enabled }` to `/api/mcp-servers/{id}`; `toServerEnabledInput(enabled: boolean): { enabled: boolean }` (pure, tested).

- [x] **Step 1: Write failing tests (virtual.test.ts)**
  - Round-trip: stored grants → groups → inputs deep-equals canonical input set, incl. mixed include+exclude for same (vmcp, server), `*` include, legacy glob `get_*` preserved verbatim, unscoped (`server_id` absent) grant stays unscoped, scoped server grant carries `server_id`.
  - `all` group emits exactly `{target_kind, target_id, mode:"all"}` (no pattern, no server_id).
  - Server-target groups serialize `server_id === targetId`.
  - Include-empty group emits no include rows; `*` in include set emits one `*` row.
  - VMCP groups: merge duplicate (server) rule rows; legacy glob preserved.
  - `isExactToolName`: `get_users` true; `get_*`, `get_?sers`, `a[b` false; `*` false.
- [x] **Step 2: Run — expect FAIL**
  Run: `cd ui && npm test`
  Expected: FAIL (missing exports).
- [x] **Step 3: Implement mappers + hooks** per Interfaces. Omission rule preserved: blank/irrelevant fields omitted, never `""` (existing servers.ts convention). Scoped grant omits `server_id` only when unscoped legacy.
- [x] **Step 4: servers.ts**
  `toServerEnabledInput` + `useSetServerEnabled` beside `useUpdateServer`; test mapping in servers.test.ts.
- [x] **Step 5: Run — expect PASS**
  Run: `cd ui && npm test && npm run typecheck`
  Expected: PASS.
- [x] **Step 6: Commit**
  `feat(ui): grant group mappers, useKeyGrants, server enable hook`

---

### Task 7: Tool Picker component (shared by VmcpForm + GrantsEditor)

**Files:**
- Create: `ui/src/components/ToolPicker.tsx`
- Test: pure helpers already covered in Task 6; component behavior verified in Task 12 browser smoke + existing mapper tests (no tautological DOM tests).

**Interfaces:**
- Consumes: Task 5 Checkbox/Input/Button/Badge; Task 6 group types; `useServerTools(id)` → `{ server_id, tools: ToolDef[], fetched_at, stale }`; `useVmcpPreview(id)` → `PreviewTool[]` with `server_id`.
- Produces: `ToolPicker({ tools, selected, onToggle, chips, onRemoveChip, disabled?, testId })`:
  - `tools: { name: string; description?: string | null }[]`, `selected: Set<string>` (exact names checked for the active mode list).
  - Search input filters by name+description; Select-all-visible / Clear-visible buttons.
  - `chips: { pattern: string; mode: "include" | "exclude" }[]` rendered above the list as removable chips (D4) — patterns not in `tools` names or non-exact globs.
  - Empty `tools` ⇒ honest message passed via `emptyHint` prop (caller owns snapshot wording); never renders fabricated rows.

- [x] **Step 1: Implement ToolPicker** per Interfaces (checkbox per tool, label shows name + truncated description, `data-testid`s: `{testId}-search`, `{testId}-tool-{name}`, `{testId}-chip-{pattern}`, `{testId}-select-all`, `{testId}-clear`).
- [x] **Step 2: Verify build**
  Run: `cd ui && npm run typecheck && npm run build`
  Expected: PASS (component unused until Tasks 9–10; tree-shaken fine).
- [x] **Step 3: Commit**
  `feat(ui): shared ToolPicker with search, chips, snapshot honesty`

---

### Task 8: Shell (Layout) + Login rebuild (logo, responsive, password toggle)

**Files:**
- Modify: `ui/src/pages/Layout.tsx` (Sidebar desktop / Sheet mobile, logo, preserved testids `layout-nav`, `layout-nav-home|servers|virtual-mcp|virtual-keys|logs`, `layout-header-email`, `layout-logout-button`)
- Modify: `ui/src/pages/Login.tsx` (Card form, logo, password visibility toggle: `aria-pressed`, input type toggles `password`↔`text`, testids `login-password-toggle` + existing fields unchanged)
- Modify: `ui/src/pages/views/ServerStatusBadge.tsx` → onto shared Badge (keep variant mapping green/yellow/red/gray)
- Test: none new (visual); typecheck/build must pass.

**Interfaces:**
- Consumes: Task 5 primitives + logo asset.
- Produces: responsive shell; Login password toggle helper `nextPasswordType(current)` exported pure from Login.tsx for testability.

- [x] **Step 1: Add pure toggle helper + test**
  In `ui/src/api/client.test.ts`? No — put a tiny test in a new `ui/src/pages/Login.test.ts`? Existing harness globs `src/api/*.test.ts src/components/*.test.ts` only. Extend the test script glob to include `src/pages/*.test.ts` OR keep helper in `ui/src/components/`… Decision: export helper from `ui/src/lib/password.ts` (`togglePasswordType(t: "password" | "text")`) with test `ui/src/components/password.test.ts`? Cleaner: `ui/src/lib/password.ts` + add `src/lib/*.test.ts` to the ui test glob in `ui/package.json`. Record the glob change in commit body.
- [x] **Step 2: Rebuild Layout** (Sidebar + Sheet, logo `<img>` from `@/assets/logo.webp`, nav preserved testids; email + Logout in header; mobile menu button `layout-menu-button`).
- [x] **Step 3: Rebuild Login** (Card, logo, PasswordField with eye toggle using lucide `Eye`/`EyeOff`, redirect logic untouched).
- [x] **Step 4: Verify**
  Run: `cd ui && npm test && npm run typecheck && npm run build`
  Expected: PASS. Browser spot-check (Task 12) covers visuals.
- [x] **Step 5: Commit**
  `feat(ui): responsive shell with logo, login card + password visibility toggle`

---

### Task 9: Dashboard + Connect guides

**Files:**
- Modify: `ui/src/App.tsx` (Home → Dashboard: 3 stat cards + ConnectGuide section)
- Create: `ui/src/pages/views/ConnectGuide.tsx` (pure snippet builders exported for tests)
- Test: `ui/src/api/virtual.test.ts`? No — new `ui/src/components/connect.test.ts` next to pure helpers in `ui/src/lib/connect.ts` (snippet builders) + glob already covers components.

**Interfaces:**
- Consumes: `useServers`, `useVmcps`, `useVirtualKeys`, `useMe` (`public_base_url`), Task 5 Card/CodeBlock/EmptyState/LoadingState.
- Produces (pure, in `ui/src/lib/connect.ts`):
  - `resolveBaseUrl(me: { public_base_url: string | null }, override: string, origin: string): string` — override (trimmed, trailing `/` off) → `public_base_url` → origin.
  - `buildConnectSnippets(base: string, vmcpSlugs: string[]): { id: string; title: string; code: string }[]` — Claude Code streamable (`claude mcp add --transport http fmcp <base>/mcp --header "Authorization: Bearer fmk_…"`), SSE variant (`<base>/mcp/sse` form per client docs), per-VMCP streamable + SSE for each slug. Placeholder token only.
  - Dashboard cards link to `/servers`, `/virtual-mcp`, `/virtual-keys`; skeleton while any pending; EmptyState get-started when all three lists empty.

- [x] **Step 1: Write failing tests for snippet builders** (base resolution precedence, trailing-slash trim, token placeholder contains `fmk_` and never a real key pattern, per-slug URLs `<base>/mcp/alpha` and `<base>/mcp/alpha/sse`).
- [x] **Step 2: Run — expect FAIL** (`cd ui && npm test`).
- [x] **Step 3: Implement lib/connect.ts + ConnectGuide.tsx** (client tabs: Claude Code first; Cursor/Copilot/Codex/VS Code snippets verified against current client docs at build time — record sources in commit body; if a client's HTTP-MCP config shape can't be verified, ship Claude Code + generic JSON config snippet and say so in the commit body, never invent a command).
- [x] **Step 4: Rebuild Home in App.tsx** per Interfaces; route guard untouched.
- [x] **Step 5: Run — expect PASS** (`cd ui && npm test && npm run typecheck && npm run build`).
- [x] **Step 6: Commit**
  `feat(ui): dashboard stat cards + client connect guides with copy blocks`

---

### Task 10: Servers page — dropdown actions + enable/disable shortcut + dialog migration

**Files:**
- Modify: `ui/src/pages/Servers.tsx` (shared Table, DropdownMenu row actions, AlertDialog delete confirm, Dialog for forms/tools/catalog, EmptyState/LoadingState)
- Modify: `ui/src/pages/views/ServerForm.tsx` (shared Input/Select/Label primitives; logic/testids unchanged)
- Retire (Task 12): `ui/src/components/Modal.ts`, `modalFocus.ts` — only after no page imports them.
- Test: `ui/src/api/servers.test.ts` already covers enable mapping (Task 6).

**Interfaces:**
- Consumes: Task 5 Dialog/DropdownMenu/AlertDialog/Table; Task 6 `useSetServerEnabled`.
- Produces: row menu items testids `server-edit`, `server-test`, `server-tools`, `server-authorize` (when needs_reauth), `server-toggle-enabled` (label Enable/Disable by state), `server-delete` → AlertDialog with `server-delete-confirm`/`server-delete-cancel`. Trigger button testid `server-actions-{id}`… existing rows use bare testids per row (single-row pages in tests) — keep the established per-action testids exactly as today.

- [x] **Step 1: Rebuild Servers.tsx** on shared primitives; enable/disable calls `useSetServerEnabled`, optimistic nothing (await + invalidate via existing query keys — check `useUpdateServer` invalidation pattern and mirror it).
- [x] **Step 2: Migrate the three Modals** (server form, catalog, tools) to Dialog; tools dialog keeps snapshot listing + stale/fetched_at honesty.
- [x] **Step 3: ServerForm primitives swap** (no logic change).
- [x] **Step 4: Verify** `cd ui && npm run typecheck && npm test && npm run build` PASS.
- [x] **Step 5: Commit**
  `feat(ui): servers dropdown actions with enable/disable shortcut, Dialog migration`

---

### Task 11: VirtualMcp + VirtualKeys pages — picker integration

**Files:**
- Modify: `ui/src/pages/VirtualMcp.tsx`, `ui/src/pages/views/VmcpForm.tsx` (groups + ToolPicker per server; snapshot fetch per group server; stale/404 honesty; chips)
- Modify: `ui/src/pages/VirtualKeys.tsx`, `ui/src/pages/views/GrantsEditor.tsx`, `ui/src/pages/views/KeyCreatedDialog.tsx` (Dialog + CodeBlock; grants seeded via `useKeyGrants`; VMCP targets grouped by `server_id` from preview)
- Test: mapper coverage from Task 6; build/typecheck gates.

**Interfaces:**
- Consumes: Tasks 5–7, 10 (Dialog patterns).
- Produces: VmcpForm state = `VmcpGroup[]` (+ slug/name/description as today); save serializes via `groupsToVmcpInputs`. GrantsEditor state = `GrantGroup[]` seeded from `useKeyGrants(keyId)`; save via `groupsToGrantInputs`. Mode toggle Include/Exclude per group; Mixed (both sides non-empty) shows both checklists with a "Mixed rules" badge; `*` shows as All-tools toggle state, not a chip.

- [x] **Step 1: VmcpForm picker** — per group: server select → `useServerTools(serverId)` → ToolPicker with selected = active-mode set; chips = stored patterns that are non-exact or absent from snapshot tool names; mode toggle switches list without clearing the other side.
- [x] **Step 2: GrantsEditor picker** — seed from `useKeyGrants`; server target ⇒ snapshot tools; vmcp target ⇒ preview tools grouped by `server_id` (one group per server in the VMCP); `all` mode hides picker.
- [x] **Step 3: KeyCreatedDialog** → shared Dialog + CodeBlock (token shown once, warning preserved verbatim, copy fallback preserved).
- [x] **Step 4: Pages onto Table/Card/Badge**; EmptyState/LoadingState on both lists.
- [x] **Step 5: Verify** `cd ui && npm test && npm run typecheck && npm run build` PASS.
- [x] **Step 6: Commit**
  `feat(ui): VMCP + grants tool picker on shared groups model`

---

### Task 12: Logs rebuild + retire hand-rolled Modal + full gates + browser smoke

**Files:**
- Modify: `ui/src/pages/Logs.tsx` (Table + skeleton/empty; polling/filters unchanged)
- Delete: `ui/src/components/Modal.ts`, `ui/src/components/modalFocus.ts`, `ui/src/components/Modal.test.ts`, `ui/src/components/modalFocus.test.ts` (reason in commit body: superseded by Radix Dialog via Animate UI; focus-trap coverage moves to Radix + browser smoke)
- Modify: `CHANGELOG.md` (D2 matcher correction note + multi-arch + picker)
- Modify: `docs/release.md` (only if Task 1 note incomplete)

**Interfaces:**
- Consumes: all prior tasks.
- Produces: zero `components/Modal` imports (`grep -rn "components/Modal" ui/src` empty); full gate evidence.

- [x] **Step 1: Logs rebuild.**
- [x] **Step 2: Retire Modal** — confirm no imports remain, delete files + tests (commit body states the reason per CONSTRAINTS floor).
- [x] **Step 3: Changelog entry** — breaking-behavior note for D2 edge (scoped include no longer hides other servers' tools), multi-arch Docker, picker replaces free-text patterns.
- [x] **Step 4: Full gates**
  Run: `npm run check:full && cd ui && npm test && npm run build`
  Expected: PASS (fmt/clippy/semgrep/gitleaks/tests/deny/osv/arch guard/workflow guard/UI tests/build).
- [ ] **Step 5: Browser smoke (manual, recorded)**
  Serve built binary (`cargo run -p fmcp --features embed-ui` or existing dev stack), desktop + mobile widths: login (toggle works), dashboard cards + connect copy, servers dropdown + Enable/Disable without dialog, VMCP picker (select server → tools appear → save → preview matches), grants editor reseeded from GET, picker chips for a legacy glob rule. Record PASS/FAIL per surface in the commit body or plan update; fix-and-rerun any FAIL before claiming done.
  > _Backfill note (2026-12-13): Browser interaktif tidak tersedia di env eksekusi (relay Chrome mati; Chromium managed gagal start: snap-confine cap_dac_override). Diganti HTTP smoke terhadap binary embed-ui (shell/login/API 200, create key 201, unauth 401) — dicatat di commit d9be297. Visual smoke desktop+mobile masih terbuka._

- [x] **Step 6: Commit**
  `feat(ui): logs on foundation, retire hand-rolled Modal, changelog`

---

## Self-review notes (coverage map)

- Spec goals → tasks: multi-arch Docker (T1) · D2 backend (T2) · D1/D6 wire (T3) · Animate UI foundation (T4–T5) · client mappers incl. chips/groups (T6–T7) · shell/login/logo/password/responsive (T8) · dashboard+guides (T9) · servers dropdown/enable (T10) · picker pages (T11) · logs/retire/gates/smoke (T12).
- Review Focus items 1–2 pinned by T2 tests; 3–4 by T6 mapper tests + T11/T12 smoke; 5 by T9 builder tests; 6 by T10/T12 (Dialog behavior + smoke).
- Builder-discretion items from the spec (arm strategy, delete-confirm pattern, guide placement, per-client commands) are decided in-place: QEMU multi-platform (T1), AlertDialog (T10), dashboard Connect section (T9), verify-at-build-time with Claude Code guaranteed (T9).
