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

Run 2026-12-11 at `d6f7877` + follow-up fix commit; `npm run check:full`
is now green end-to-end (exit 0):

| Gate | Result |
|------|--------|
| `cargo fmt --check`, clippy `-D warnings`, semgrep, gitleaks | ✅ pass |
| `cargo test --workspace` | ✅ 198 passed, 0 failed (34 suites, incl. new host-guard test) |
| `cargo deny check` — advisories | ✅ ok (5 dated ignores, see below) |
| `cargo deny check` — licenses | ✅ ok (permissive allowlist, see below) |
| `cargo deny check` — bans / sources | ✅ ok |
| `osv-scanner scan source -r .` | ✅ no issues (12 filtered via `osv-scanner.toml`) |
| proxy overhead bench (T22, recorded in `README.md`) | ✅ mean < 2 ms at `129cc87` |

Fixed by patch-bumping the exact pins (not SPEC-pinned deps):

| Package | Was | Now | Advisory closed |
|---------|-----|-----|-----------------|
| `time` | 0.3.44 | 0.3.47 | RUSTSEC-2026-0009 (RFC 2822 stack exhaustion) |
| `rand` | 0.9.2 | 0.9.3 | RUSTSEC-2026-0097 (unsound custom logger) |
| `serde_json` | 1.0.148 | 1.0.157 | RUSTSEC-2026-0649/-0650/-0659 |
| `rpassword` | 7.4.0 | 7.5.0 | GHSA-2p6r-x3vv-xqm2 (OSV) |

Remaining advisories are locked behind SPEC-pinned deps where the fix
requires a breaking upgrade (rmcp 0.9.1: 3.x drops legacy SSE transports
and deprecates sampling/roots — V1 needs both), so each carries a dated,
reasoned ignore in `deny.toml` + `osv-scanner.toml` (both expire
2027-06-11; the gates fail again automatically after that date):

| Package | Advisory | Mitigation / why not fixed by bump |
|---------|----------|-------------------------------------|
| `rmcp` 0.9.1 | RUSTSEC-2026-0189 DNS rebinding (fixed 1.4.0) | Host allowlist on both MCP inbound middlewares (`host_allowed`: loopback + listen IP only, 403 before auth; test `foreign_host_is_rejected_before_auth`) |
| `rmcp` 0.9.1 | RUSTSEC-2026-0462 unbounded client body (fixed 3.9.0) + GHSA-9pj6/-9g45/33f5/c9xm rmcp group (fixed 2.x) | Upstreams are admin-registered trusted endpoints; upgrade is V2-track (`docs/rmcp-upgrade.md`) |
| `libsqlite3-sys` 0.30.1 via sqlx 0.8.6 | RUSTSEC-2026-0459 / CVE-2026-119375 (fixed 0.39.0) | FMCP opens only its own `data_dir` DB; crafted db+wal pair needs hostile local files. Fix needs sqlx bump past 0.8.6 |
| `paste`, `chrono` | RUSTSEC-2024-0436 / -2026-0543 unmaintained | No patched release exists (`patched = []`); paste is build-time only via rmcp, chrono transitive (FMCP timestamps use `time`) |
| `rsa` 0.9.10 (lockfile only) | RUSTSEC-2023-0071 Marvin timing | Via `sqlx-mysql` in lockfile; mysql feature never enabled, rsa never compiled in |

License gate: the previous MIT-only allowlist rejected 35 transitive
crates. `deny.toml` now allows a closed permissive set (MIT, Apache-2.0,
BSD-2/3, BSL-1.0, CDLA-Permissive-2.0, ISC, Unicode-3.0, Unlicense, Zlib,
Apache-2.0 WITH LLVM-exception) with one crate-scoped exception:
`r-efi` (LGPL-2.1-or-later, UEFI-targets-only getrandom dep, never in the
Linux release binaries). No other copyleft is allowed.

No suppression comments, skipped tests, or CONSTRAINTS.md changes.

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
4. Before 2027-06-11 (ignore expiry): bump sqlx past 0.8.6 and plan the
   rmcp 0.9.1 → 3.x V2 upgrade (`docs/rmcp-upgrade.md`); each landed fix
   must delete its ignore row in `deny.toml` + `osv-scanner.toml` in the
   same commit. Criterion 6 is otherwise green (see table above).
