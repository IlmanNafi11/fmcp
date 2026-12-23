# OAuth credential lifecycle (disconnect + re-authorize) - Task List

Spec: `spec/SPEC-oauth-credential-lifecycle.md`. Plan: `tasks/plan.md`.
Sebelumnya: `tasks/archive/2026-12-16-oauth-ux-and-catalog/` (21-22 acceptance item unchecked di sana;
diarsipkan utuh, tidak ditimpa).

Aturan: `CONSTRAINTS.md` tidak dilemahkan (clippy `-D warnings`, fmt bersih, tanpa
suppression/stub, coverage changed-lines ≥ 80%); rmcp hanya di crate `fmcp-mcp`
(`sh scripts/check-arch.sh`); token/secret tidak pernah di-log atau dikembalikan ke client; satu
commit atomik per unit; `npm run check:task` di akhir setiap unit.

## Phase 1: Credential fence (risk-first)

- [x] U0: Credential fence + pending cancellation in `OAuthFlow`

  **Does:** make a credential write impossible after a clear, and give the pending-flow registry
  a removal path.

  **Done when:**
  - `OAuthFlow::clear_credentials(server_id)` deletes the backend row under a per-server async
    lock after bumping a per-server generation; `cancel_pending(server_id)` removes any pending
    entry.
  - A save from `refresh_inner` or `complete_code_flow_by_state` that captured the generation
    before the clear and re-checks it inside the lock after it is dropped (no row resurrected).
  - Test with a backend whose `save` blocks: clear completes, then the blocked save returns
    without writing; a late callback with the old `state` fails and leaves the row empty.

  **Proof:** `cargo test -p fmcp-mcp --test auth`

  **Touches:** `crates/fmcp-mcp/src/auth.rs`, `crates/fmcp-mcp/tests/auth.rs`

  **Depends on:** none

  **Scope:** M (2 files)

- [x] U1: `Manager::quiesce` stops one upstream and awaits its exit

  **Does:** remove a server's supervisor handle, cancel it, await its task (5 s bound, abort after),
  and close layer-2 sessions - without re-spawning.

  **Done when:**
  - `quiesce(server_id)` returns after the supervisor task finished or was aborted; `status(id)`
    reports no handle for it; a second call is a no-op.
  - A supervisor parked in backoff exits promptly (cancellation), and a never-acking fixture
    supervisor is aborted at the 5 s bound (test uses a shorter injected bound via a test seam).

  **Proof:** `cargo test -p fmcp-mcp manager`

  **Touches:** `crates/fmcp-mcp/src/manager.rs`

  **Depends on:** U0 (same crate build, no shared symbol)

  **Scope:** S (1 file)

### Checkpoint 1

- [x] `cargo test -p fmcp-mcp` hijau; `sh scripts/check-arch.sh` nol pelanggaran

## Phase 2: Admin surface

- [x] U2: `POST /api/mcp-servers/{id}/disconnect` endpoint

  **Does:** the admin action from the spec: cancel pending, quiesce, clear token (OAuth modes) or
  CAS-clear the API key value, re-register via `apply_change(Updated)` (skipped when disabled),
  return the fresh `ServerView`.

  **Done when:**
  - oauth2_code: 200, token row gone, status `needs_reauth` within 10 s (enabled server).
  - oauth2_client_credentials: token row gone, `oauth_client_id` unchanged.
  - api_key: 200, `has_api_key == false`, header names unchanged.
  - disabled server: status stays `disabled`.
  - unknown id 404; `auth_mode: none` 400 naming `auth_mode`; no cookie 401; second call 200.

  **Proof:** `cargo test -p fmcp-server --test mcp_servers_routes`

  **Touches:** `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/src/handlers/mcp_servers.rs`,
  `crates/fmcp-server/tests/mcp_servers_routes.rs`, `crates/fmcp-server/tests/oauth_routes.rs`

  **Depends on:** U1

  **Scope:** M (4 files)

- [x] U3: `prompt=select_account` on the authorize URL

  **Does:** add the prompt parameter in `begin_code_flow` without touching state, PKCE, scopes or
  redirect_uri.

  **Done when:** the authorize URL from `POST /:id/oauth/authorize` contains
  `prompt=select_account` alongside the existing `code_challenge_method=S256`, `state`,
  `redirect_uri`, and scopes (route test), and `begin_code_flow` unit test asserts it too.

  **Proof:** `cargo test -p fmcp-server --test oauth_routes` and `cargo test -p fmcp-mcp --test auth`

  **Touches:** `crates/fmcp-mcp/src/auth.rs`, `crates/fmcp-mcp/tests/auth.rs`,
  `crates/fmcp-server/tests/oauth_routes.rs`

  **Depends on:** none (dikerjakan setelah U2 agar rebase mudah di `auth.rs`)

  **Scope:** S (3 files)

### Checkpoint 2

- [x] `cargo test -p fmcp-server --test mcp_servers_routes --test oauth_routes` hijau
- [x] `npm run check:task` hijau

## Phase 3: UI + proof

- [x] U4: UI disconnect action + Authorize availability

  **Does:** add `useDisconnectServer`, the "Disconnect account" row action with a destructive
  confirm dialog for oauth2_code / oauth2_client_credentials / api_key, and show Authorize for
  every `oauth2_code` server.

  **Done when:**
  - `server-disconnect` opens `server-disconnect-confirm`; confirming calls the endpoint,
    invalidates `["mcp-servers"]`, closes the dialog; failure shows `servers-action-error`.
  - Copy states the credential is removed locally and the provider session is not signed out.
  - `server-authorize` is rendered for an `oauth2_code` server whose status is `connected`.
  - `useDisconnectServer` unit test (fetch path + returned view) and a component test for the
    dialog/action pass.

  **Proof:** `cd ui && npm run typecheck && npm test && npm run test:components && npm run typecheck:test`

  **Touches:** `ui/src/api/servers.ts`, `ui/src/api/servers.test.ts`,
  `ui/src/pages/Servers.tsx`, `ui/src/components/server-command-status.test.tsx`

  **Depends on:** U2, U3

  **Scope:** M (4 files)

- [x] U5: Changed-line coverage and full gate

  **Does:** prove the finished change against the repo gates and the spec's coverage floor.

  **Done when:** `cargo llvm-cov` intersect diff ≥ 80% for changed lines, and the full gate is
  green with the output recorded.

  **Proof:** `npm run check:full` and
  `cargo llvm-cov --workspace --lcov --output-path target/coverage.lcov`

  **Touches:** none (verification only; fix-forward only for defects found)

  **Depends on:** U4

  **Scope:** XS (0 files)

### Checkpoint 3 (complete)

- [x] U0-U5 semua checked; gate penuh dan coverage hijau
- [x] Review dengan human sebelum merge
