# Spec: FMCP — V1

Status: proposed (2026-12-09) · Owner: @IlmanNafi11
Sources of truth for this spec: `docs/superpowers/specs/2026-12-09-fmcp-design.md` (approved design),
`docs/superpowers/plans/2026-12-09-fmcp-plan-series.md`, `CONSTRAINTS.md`.
This file is the working contract; the design doc remains the decision record.

## Objective

FMCP is an MCP gateway bridge in one Rust binary. MCP clients (Claude Code, Cursor, Copilot, Codex,
VS Code) connect to a single FMCP endpoint; FMCP forwards to registered upstream MCP servers.

Value delivered:

1. One configuration point for all MCP servers (built-in catalog + custom).
2. **Virtual MCP**: a named composition/subset of tools from several upstreams, exposed as its own server.
3. **Virtual Key**: per-holder credential with grants that decide which servers and virtual MCPs
   (down to individual tools) are visible and callable. A key with no grant sees nothing.

Users: **admins** (web UI login, manage servers/virtual MCPs/keys) and **key holders** (no account;
install the key in their MCP client config). Open source, MIT, single binary or Docker.

## Tech Stack

- Rust stable, edition 2024, MSRV follows `rmcp` (1.88); `tokio`, `axum`, `sqlx` (SQLite),
  `argon2`, AES-256-GCM for secrets at rest.
- `rmcp = "=0.9.1"` pinned. Reasons: 3.x removes legacy HTTP+SSE transports and deprecates
  sampling/roots; V1 needs all three. All SDK usage stays inside `fmcp-mcp` behind internal traits
  (`UpstreamConnector`, `InboundServer`) so a V2 upgrade to 3.x does not ripple.
- Inbound legacy SSE (wire `2024-11-05`) is implemented in-house on `axum` + `sse-stream = "=0.2.6"`.
- Virtual key hashing: `sha2 = "=0.10.9"`; constant-time compare: `subtle`; glob matcher: `glob = "=0.3.4"`
  (pure matcher in `fmcp-core`); `futures = "=0.3.34"`; benchmark: `criterion = "=0.8.2"`.
- UI: React + Vite + TypeScript, build output embedded via `rust-embed` (plan 04).
- Storage: SQLite embedded only; no Postgres/Redis.

## Capability Map

Module ids are stable; specs, plans, and commits refer to them.

| Module id | Responsibility | Depends on |
|---|---|---|
| `foundations` | Workspace, boot, SQLite, crypto, admin auth, `/health`, CI | — |
| `upstreams` | Upstream registry (3 transports, all auth modes), discovery, health/reconnect, OAuth re-auth, built-in catalog | foundations |
| `inbound` | Virtual MCP + virtual keys, grant/filter matcher, union & per-slug endpoints, Streamable HTTP + SSE + STDIO bridge, server-initiated relay, error abstraction | upstreams |
| `ui-release` | Admin UI, asset embedding, Docker, Makefile, CI release channels | inbound |

Build order: `foundations` → `upstreams` → `inbound` → `ui-release`. No cycles; the contract between
modules is the crate/API boundary listed under Project Structure.

## Commands

All Rust commands run through `mise exec --` (toolchain pinned in `mise.toml`); `npm run …` wraps them.

```bash
# Quality gates (mirror CONSTRAINTS.md)
npm run check:fast   # cargo fmt --check && clippy -D warnings && semgrep && gitleaks
npm run check:task   # check:fast + cargo test --workspace
npm run check:full   # check:task + cargo deny check && osv-scanner scan source -r .

# Direct
cargo build --workspace
cargo test --workspace
cargo test -p <crate> --test <name>
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all

# Specific gates
cargo deny check                       # dependency + architecture rules (deny.toml)
cargo llvm-cov --workspace --lcov --output-path target/coverage.lcov
cargo bench -p fmcp-mcp --bench proxy_overhead

# Admin bootstrap
fmcp admin create --email <email> [--password-stdin]

# STDIO bridge
fmcp stdio --url <fmcp-base-url> --key <fmk_...> [--slug <vmcp>]

# Server
fmcp serve
```

Planned (plan 04, listed so the interface is fixed): `make build|test|lint|ui|docker|release`,
`docker build -t fmcp .`, GHCR image, branch channels `main`→stable / `staging`→beta / `dev`→dev.

## Project Structure

```
crates/
  fmcp/            Binary + subcommands (serve, admin, stdio); acceptance + e2e tests
  fmcp-core/       Config, FmcpError/ApiError, crypto, pure grant/visibility matcher (grants.rs)
  fmcp-store/      SQLite pool, migrations/NNNN_*.sql, repos (admin, servers, virtual, ...)
  fmcp-auth/       Password hashing, sessions, virtual key auth, upstream OAuth flows
  fmcp-server/     Axum app: admin REST, auth extractors, error mapping, route mounting
  fmcp-mcp/        All `rmcp` usage: upstream client/connector, inbound handler, SSE inbound,
                   stdio bridge, relay, benches
ui/                React + Vite + TypeScript admin UI (build embedded in binary)
docs/
  superpowers/specs, superpowers/plans   Decision record and plan series
  manual/                                Manual acceptance checklists
  rmcp-upgrade.md                        V2 upgrade notes
scripts/           floor-guard.mjs and friends
```

Rules: new migrations are new files (`NNNN_*.sql`); never edit a shipped migration. New `AppState`
fields go through `AppStateBuilder`. Session cookie name `fmcp_session`; `fmcp.toml` + `FMCP_*` env.

## Code Style

Boring, explicit Rust; errors flow through one typed enum; no stringly-typed internal errors.

```rust
/// Pure, I/O-free visibility rule (fmcp-core/src/grants.rs).
pub fn visible_tools(
    key_grants: &[ResolvedGrant],
    vmcp_rules: &[ResolvedVmcpRule],
    upstreams: &[UpstreamTools],
) -> Vec<ExposedTool> { /* include beats exclude; grants only narrow */ }

pub async fn authenticate(&self, token: &str) -> Result<VirtualKey, FmcpError> {
    let hash = sha256_hex(token);
    match self.repo.get_key_by_token_hash(&hash).await? {
        Some(key) if key.revoked_at.is_none() && !key.is_expired(now()) => Ok(key),
        _ => Err(FmcpError::Auth("invalid_api_key")), // identical message, all failures
    }
}
```

Conventions:

- API errors use `{"error":{"code","message"}}` via `fmcp_core::error::ApiError`; MCP client errors
  use `client_rpc_error(UpstreamError)` only.
- snake_case functions/modules, CamelCase types, SCREAMING_SNAKE env; migrations snake_case.
- Tool exposure name: `__<slug>__<tool>`; literal `__` in a name escapes to `_u_` (roundtrip-tested).
- Grants/filters match the raw tool name (case-sensitive, full-match glob `*`/`?`), then map to exposed names.
- Errors passed to MCP clients carry no internal detail (no stack/DSN/token); details go to `tracing` only.
- No new `#[allow]`, `todo!()`, `unimplemented!()`, skipped tests.

## Testing Strategy

- Unit tests live beside the code (`#[cfg(test)]`) for pure logic: matcher, crypto, error mapping.
- Integration tests per crate (`crates/*/tests/`), using raw `reqwest` MCP clients and in-process echo
  upstreams — never drive behavior through the UI.
- End-to-end acceptance in `crates/fmcp/tests/acceptance_v1.rs`: booted server, 2 mock upstreams,
  keyed grants, union + per-slug visibility and calls.
- Architecture test: `rmcp::` is forbidden outside `fmcp-mcp` (enforced by `deny.toml` + `cargo deny check`).
- Test names state the behavior (`union_lists_only_granted_tools`, `exclude_never_hidden_by_key_grant`).
- Coverage: changed lines ≥ 80% (`cargo llvm-cov` intersect diff). Whole suite green at task end.
- Performance: benchmark suite (`proxy_overhead`, `visible_tools`, `inbound_e2e`, `concurrency`);
  `proxy_overhead` on the layer-2 path accepted when mean < 2 ms (margin under the < 5 ms p99
  target); results recorded in README.
- Manual checklist: `docs/manual/acceptance-v1.md` (Claude Code + real GitHub MCP).

## Boundaries

**Always:**

- Read `CONSTRAINTS.md` first; run `npm run check:fast` before commit, `check:task` at task end.
- Add migrations as new files; keep `rmcp` inside `fmcp-mcp`.
- Route every client-facing MCP error through `client_rpc_error`; log detail server-side.
- Keep token plaintext confined to the create response; store hash + 8-char prefix only.
- Keep hot path read-lock only; cache `tools/list` and refresh on connect/notify/on-demand.

**Ask first:**

- Adding a dependency or changing a pinned version (`rmcp`, `sse-stream`, `reqwest`, …).
- Editing an already-shipped migration or changing the public API shape `/api/*`.
- Changing CI config, release channels, or `deny.toml` target rules.
- Any change to `CONSTRAINTS.md` thresholds or adding an exception row.

**Never:**

- Commit secrets; print secret values; log tokens or plaintext credentials.
- Expose internal error detail to MCP clients or key holders.
- Add suppressions (`#[allow]`, `#![allow]`, eslint-disable, noqa) or unshipped stubs.
- Skip/delete tests without a reason in the commit message.
- Let a key's grants widen visibility (grants narrow only; include beats exclude).
- Edit vendor/embedded third-party code.

## Normative Decisions (V1)

1. **Endpoints**: union `/mcp` + `/mcp/sse`; per-slug `/mcp/<slug>` + `/mcp/<slug>/sse` +
   `/mcp/<slug>/messages?sessionId=`. Admin REST under `/api/*` (session cookie).
2. **Grant × filter composition**: intersection. Direct server grant and VMCP grant both present →
   union of the two views; VMCP rules never hide tools from a direct server grant. Duplicate exposed
   name → VMCP wins.
3. **Sessions**: one `InboundHandler` per inbound session; upstream layer-2 sessions opened lazily;
   tool definitions come from the layer-1 cache so `tools/list` is cheap. Close everything on disconnect.
4. **Relay server-initiated**: `sampling`, `elicitation`, `roots`, and notifications (`progress`,
   `logging`, `tools/list_changed`) relayed to the real client from V1, with per-session id mapping.
5. **Virtual key auth**: `Authorization: Bearer <fmk_...>` or `x-api-key`; both present and different → 401;
   revoked/expired/unknown → 401 with identical `invalid_api_key` (constant-time hash lookup).
6. **Secrets at rest**: AES-256-GCM; key from `FMCP_SECRET_KEY` or key file. Encrypted data present but
   key missing at boot → refuse to start. No env → generate key file on first boot.
7. **Upstream auth**: `none`, `api_key`, `oauth2` (PKCE auth-code + client credentials, auto-refresh,
   `needs_reauth` state) per server; one credential per server owned by admins. OAuth callback at
   `<public_base_url>/api/oauth/callback` (global; the flow is identified by `state`).
8. **Failure semantics**: disconnected upstream keeps serving cached `tools/list` (marked stale in UI);
   calls error `upstream unavailable`; `needs_reauth` hides tools until re-auth. One failing upstream
   never affects others; reconnect with exponential backoff.
9. **Bootstrap**: `fmcp admin create --email <e>`; dev fallback env `FMCP_ADMIN_EMAIL`/`FMCP_ADMIN_PASSWORD`.
10. **Catalog**: Canva, Notion, Context7, Exa, Shadcn-UI, GitHub pre-seeded, disabled; auth/endpoints
    verified at implementation, `verified_at` recorded.
11. **STDIO runtime resolution**: a STDIO `command` resolves as explicit path → host
    `PATH` → managed cache → download (`FMCP_STDIO_RUNTIMES_ENABLED`, default on;
    `FMCP_STDIO_RUNTIME_DIR` default `<data_dir>/runtimes/`;
    `FMCP_STDIO_FETCH_TIMEOUT_SECS` default 300). Only known launchers
    (`node`/`npm`/`npx`, `uv`/`uvx`/`python`/`python3`, `bun`/`bunx`) download,
    from pinned official URLs with SHA-256 verified per `(arch, libc)`; unknown
    names and paths never fetch. The probe (`command_status`:
    `host`/`managed`/`missing`) is non-fetching. Unresolvable/`Config` failures
    are parked as `failed` with a stable code (`upstream_config_error`); raw
    detail stays in tracing only. The slim image therefore needs no
    Node/Python/uv — `docker run` (incl. the arm64 image) reaches STDIO
    upstreams via this managed mechanism, not by baking runtimes into the
    image (known gap: no Node arm64-musl asset).

## Success Criteria

1. Onboard GitHub + Notion + Context7 from the catalog, create a virtual key with scope, connect
   Claude Code → exactly the granted tools are listed and callable.
2. A key with no access to a server does not see its tools at all (`tools/list` empty for it, not a
   per-call 403), and calling a hidden tool returns JSON-RPC `-32601`.
3. VMCP excludes cannot be undone by a key grant (`exclude_never_hidden_by_key_grant` passes), and
   escaped tool names roundtrip (`__x` → `_u_x`).
4. Two upstreams requesting sampling on one inbound session both get correct answers.
5. SSE disconnect closes the session and upstream tasks (`sessions_active` returns to 0 within ≤2 s).
6. `cargo test --workspace`, clippy `-D warnings`, `fmt --check`, `cargo deny check` green; changed-line
   coverage ≥ 80%; benchmark suite recorded in README (`proxy_overhead` mean < 2 ms).
7. Single binary and `docker run` work — STDIO upstreams via the managed
   runtime mechanism in decision 11 (no runtimes baked into the slim image);
   beta/stable channels published by CI (plan 04).

## Out of Scope (Deferred)

- Multi-tenant accounts per end user, teams, billing, per-key rate limits/budget — V2.
- Code mode (sandboxed tool scripting) — V2.
- Per-user discovery sessions — V2.
- Clustering/HA; V1 is single node.
- MCP resources & prompts relay (best-effort) — V2 if protocol cost is justified.
- Per-user upstream OAuth identity (V1 = one server credential) — data-model change, V2.
- `rmcp` 3.x upgrade (`docs/rmcp-upgrade.md`) — V2.

## Open Questions

1. Does `SPEC.md` supersede `docs/superpowers/specs/2026-12-09-fmcp-design.md` as the review artifact,
   or do they coexist (SPEC = working contract, design = record)? Default in this draft: coexist.
2. Exact `Makefile` target names/behavior beyond the plan-04 list — confirm at plan 04.
3. UI page/component inventory — deliberately left to plan 04; confirm no API changes are expected.
