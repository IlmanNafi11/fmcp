# Final V1 Acceptance — criteria 1–3 (+ docker/channel, criteria 6–7 evidence)

Final checklist for plan 04 T30, against `SPEC.md` success criteria 1–3,
with the locally-runnable evidence for criteria 6–7 recorded alongside.
Human-operated companion to `docs/manual/acceptance-v1.md` (criteria 1–2,
Claude Code + real GitHub) and the automated proof in
`crates/fmcp/tests/acceptance_v1.rs`
(`acceptance_v1_union_and_per_slug_scope`).

Evidence stamp: run 2026-12-11 at `c924cdb`. Locally-runnable steps below
were executed in this pass; owner-credential steps are flagged **NOT RUN**
and are never silently marked done.

## Criterion 1 — catalog onboarding → keyed tools exactly granted

Onboard GitHub + Notion + Context7 from the catalog, create a virtual key
with scope, connect Claude Code → exactly the granted tools listed/callable.

- [x] **Run (local):** fresh `fmcp serve` boots, seeds all 6 catalog entries
  disabled (`canva`, `notion`, `context7`, `exa`, `shadcn`, `github`), each
  with `verified_at=2026-12-09`; `GET /api/catalog` reports `configured:true`
  for github/notion/context7. Admin login + `/api/me` verified; wrong
  password and no-session both → 401.
- [x] **Run (automated):** `acceptance_v1_union_and_per_slug_scope` — real
  binary, two mock upstreams, key granted to one server + VMCP include
  subset: union `tools/list` returns exactly the granted set, granted call
  succeeds.
- [ ] **NOT RUN — owner credentials:** add real GitHub, Notion, Context7
  credentials (OAuth/API key) and repeat with a real client (e.g. Claude
  Code); confirm status `connected` and only granted tools visible.
  Flagged for the owner; needs real third-party accounts.

## Criterion 2 — no-access key sees nothing; hidden call → `-32601`

- [x] **Run (local):** `POST /mcp` with a bogus key and with no key both →
  `401 {"error":{"code":"invalid_api_key",...}}` (identical body).
- [x] **Run (automated):** non-granted call in `acceptance_v1` returns
  JSON-RPC error code `-32601`; union list contains no ungranted tools.
- [ ] **NOT RUN — owner:** repeat criterion 2 against the real GitHub/
  Notion/Context7 upstreams from criterion 1 (no access = empty list,
  call = `-32601`).

## Criterion 3 — VMCP excludes win; escaped names roundtrip

- [x] **Run (automated):** `exclude_never_hidden_by_key_grant` passes —
  key-level `all` cannot undo a VMCP `admin_*` exclude.
  `escaped_names_roundtrip` passes — `__x` → `__svc___u_x` → parses back.
- [ ] **NOT RUN — owner:** spot-check one real tool whose upstream name
  contains `__` through a real client, if any catalog upstream exposes one.

## Criterion 6 — quality gates (`npm run check:full`)

Run 2026-12-11 at `c924cdb`; `check:fast` + full test suite green, the
dependency gates red (pre-existing, not introduced by T30):

| Gate | Result |
|------|--------|
| `cargo fmt --check`, clippy `-D warnings`, semgrep, gitleaks | ✅ pass |
| `cargo test --workspace` | ✅ 197 passed, 0 failed (33 suites) |
| `cargo deny check` — advisories | ❌ 8 advisories (see below) |
| `cargo deny check` — licenses | ❌ 35 rejections: `deny.toml` allows MIT only |
| `cargo deny check` — bans / sources | ✅ ok |
| `osv-scanner scan source -r .` | ❌ 16 vulnerabilities in 9 packages (14 fixable) |
| proxy overhead bench (T22, recorded in `README.md`) | ✅ mean < 2 ms at `129cc87` |

Advisory blockers (exact `=` pins in workspace `Cargo.toml` prevent update;
bumping pinned deps — `rmcp` above all — needs owner confirmation per SPEC):

| Package | Pinned | Advisory | Fixed in |
|---------|--------|----------|----------|
| `rmcp` | 0.9.1 | RUSTSEC-2026-0189 (DNS rebinding, server) + RUSTSEC-2026-0462 (unbounded client body) (+ 4 GHSA) | 1.4.0 / 3.9.0 |
| `serde_json` | 1.0.148 | RUSTSEC-2026-0649, -0650, -0659 | 1.0.157 / 1.0.156 |
| `time` | 0.3.44 | RUSTSEC-2026-0009 (RFC 2822 stack exhaustion) | 0.3.47 |
| `rand` | 0.9.2 | RUSTSEC-2026-0097 (unsound custom logger) | 0.9.3 |
| `libsqlite3-sys` (via sqlx 0.8.6) | 0.30.1 | RUSTSEC-2026-0459 / CVE-2026-119375 | 0.39.0 |

License gate: MIT-only allowlist rejects transitive Apache-2.0 / BSD-3 /
ISC / Unicode-3.0 / Zlib crates (encoding_rs, icu_*, ring, rmcp, …).
Owner decision needed: widen `deny.toml` allowlist vs. prune deps.

T30 itself adds no dependency, suppression, or skipped test.

## Criterion 7 — single binary, docker run, beta/stable channels

- [x] **Run (local):** debug binary serves `/health` 200, admin login,
  catalog, and rejects bogus/missing MCP keys with 401. (Release binary
  with `--features embed-ui` is what CI ships; `/workspace` 404 here is
  expected for this non-embedded build.)
- [x] **Run (automated):** `crates/fmcp/tests/docker.rs` —
  `dockerfile_is_multi_stage_musl_with_embedded_ui` and
  `entrypoint_writes_default_config_and_execs_fmcp` pass.
- [ ] **NOT RUN — owner/local docker:** `docker build` + `docker run`
  (first-run `/data` seeding, `/health` ≤10 s). Earlier attempt in this
  environment failed on sandbox DNS (`cdn.alpinelinux.org` transient
  error), not on the Dockerfile; re-run where Alpine mirrors resolve.
- [ ] **NOT RUN — owner credentials (channel pull):** pipeline structure
  is guarded by `scripts/check-release-workflows.mjs` (green), but a real
  pull is owner-gated:
  `docker pull ghcr.io/ilmannafi11/fmcp:beta` (push `staging`) and
  `:stable` / `:vX.Y.Z` (push `main` / tag `v*`), plus
  `sha256sum -c fmcp-x86_64-unknown-linux-musl.sha256`. See
  `docs/release.md`.

## How to finish the NOT RUN items (owner)

1. Push `staging` → pull `:beta`, smoke-test; merge to `main`, tag
   `vX.Y.Z` → pull `:stable`, verify checksums (criterion 7 channel).
2. `docker build -t fmcp . && docker run` on a host with registry/DNS
   access; curl `/health` within 10 s (criterion 7 docker).
3. Onboard real GitHub + Notion + Context7, keyed Claude Code session;
   empty-list + `-32601` checks (criteria 1–2).
4. Decide dependency bumps (rmcp 0.9.1 → ≥1.4.0 is a V2-track upgrade per
   SPEC `docs/rmcp-upgrade.md`) and the `deny.toml` license allowlist,
   then re-run `npm run check:full` to green (criterion 6).
