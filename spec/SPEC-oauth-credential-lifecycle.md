# Spec: OAuth/API-key credential lifecycle (disconnect + re-authorize), V1

Status: proposed (2026-12-21) · Owner: @IlmanNafi11
Idea source: `docs/ideas/oauth-credential-lifecycle.md`

## Assumptions I am making

- An admin is the only actor; V1 keeps one upstream credential per server owned by admins
  (`SPEC.md` decision 7). If wrong (per-user upstream identity is actually wanted), the endpoint
  and UI change shape and this spec is superseded by a V2 design.
- "Delete credential" means forget it locally, not revoke it at the provider. If wrong, a
  revocation step (RFC 7009 `revocation_endpoint`) is added after the clear, behind the same
  endpoint, without changing the API surface.
- Clearing an `api_key` record's key value makes the next connect fail with an auth error that
  parks the supervisor in `needs_reauth`. This holds for upstreams that answer 401/403; an
  upstream that answers 5xx or refuses the connection instead would park in `reconnecting` or
  `failed`, and the UI action still succeeds because the credential is gone.
- `prompt=select_account` is honored by the IdP. If a provider ignores it, the admin still has
  the paste-URL path and can sign out in the browser; the spec's success criterion is about the
  parameter being sent, not about every provider's behavior.
- The authorize URL is built by `oauth2` 5.0 `AuthorizationRequest`, which supports
  `add_extra_param`; no new dependency is needed.

## Objective

Let an admin detach or replace the credential of an already-connected upstream MCP server
without deleting the server (and with it Virtual MCP rules and key grants). After the change:

- one row action, "Disconnect account", removes the stored OAuth token (both `oauth2_code` and
  `oauth2_client_credentials`) or the stored API key value, then reconnects the server so it
  parks in `needs_reauth`;
- "Authorize" is available for every `oauth2_code` server, not only ones already failing, and
  the authorize URL asks the IdP to show its account picker (`prompt=select_account`), so the
  next sign-in can land on a different account.

Success is observable: the credential row/field is gone, the status becomes `needs_reauth`, and
a following authorize stores a token for the newly chosen account.

## Commands

From repository manifests (`package.json`, `Makefile`, `ui/package.json`):

```bash
# Fast gates: fmt, clippy -D warnings, semgrep, gitleaks
npm run check:fast
# Fast gates + whole workspace test suite
npm run check:task
# Everything incl. cargo deny, osv-scanner, check-arch.sh, release workflow check
npm run check:full

# Focused during the change
cargo test -p fmcp-mcp --test auth
cargo test -p fmcp-server --test mcp_servers_routes --test oauth_routes
cargo test -p fmcp-store oauth_credentials
sh scripts/check-arch.sh

# Changed-line coverage (intersect with the task diff, floor 80%)
cargo llvm-cov --workspace --lcov --output-path target/coverage.lcov

# UI
cd ui && npm run typecheck && npm test && npm run test:components && npm run typecheck:test
```

## Structure

Touched areas, all existing except the spec:

```
crates/fmcp-mcp/src/auth.rs            OAuthFlow: pending invalidation, credential fence, prompt
crates/fmcp-mcp/src/manager.rs         Manager: quiesce one upstream and await its exit
crates/fmcp-mcp/tests/auth.rs          flow-level tests (late callback, in-flight refresh)
crates/fmcp-server/src/lib.rs          route registration
crates/fmcp-server/src/handlers/mcp_servers.rs
                                      POST /api/mcp-servers/{id}/disconnect
crates/fmcp-server/tests/mcp_servers_routes.rs
                                      route tests per auth mode, 404/400/401, idempotency
crates/fmcp-server/tests/oauth_routes.rs
                                      authorize prompt param, disconnect vs pending flow
ui/src/api/servers.ts                 useDisconnectServer hook + types
ui/src/pages/Servers.tsx              row action + confirm dialog, Authorize availability
ui/src/components/server-command-status.test.tsx
                                      component coverage for the new action
spec/SPEC-oauth-credential-lifecycle.md
```

No migration: `oauth_credentials` already exists (`crates/fmcp-store/migrations/0004_oauth_credentials.sql`)
and the API key lives inside the encrypted `auth_config` column.

## Style

Boring, explicit Rust; errors through `FmcpError`/`ApiError`. Reuse the existing handler shape
(`crates/fmcp-server/src/handlers/mcp_servers.rs`):

```rust
pub async fn delete(
    State(state): State<AppState>,
    _admin: AuthedAdmin,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let existing = repo(&state)
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::from(FmcpError::NotFound(format!("mcp server {id}"))))?;
    repo(&state).delete(&id).await?;
    apply_change(&state, &existing.id, fmcp_mcp::manager::Change::Removed).await?;
    Ok(StatusCode::NO_CONTENT)
}
```

Conventions: `snake_case` functions, `CamelCase` types, API errors as
`{"error":{"code","message"}}`, secrets never serialized to clients, raw detail only in
`tracing`. UI test ids follow `server-*` / `servers-*`.

## Behavior

### Endpoint

`POST /api/mcp-servers/{id}/disconnect` (admin session cookie), no body.

1. Load the record; unknown id → 404 `not_found`.
2. `auth_mode == None` → 400 `validation_error` naming `auth_mode`.
3. Invalidate any pending OAuth flow for this server (new `OAuthFlow::cancel_pending(server_id)`,
   backed by a removal method on `PendingAuthRegistry`).
4. Quiesce the supervisor: new `Manager::quiesce(server_id)` removes the handle, cancels its
   token, awaits the supervisor task with a 5 s bound, aborts it on timeout, and closes layer-2
   sessions. This stops the reconnect loop before the credential write.
5. Clear credentials:
   - OAuth modes: `OAuthFlow::clear_credentials(server_id)` bumps a per-server generation and
     deletes the `oauth_credentials` row, both under a per-server async lock.
   - `api_key`: load the record and CAS-write `auth_config.api_key = None` with
     `update_with_expected_auth` (same pattern as the update handler); headers and other auth
     fields stay.
6. Re-register the server: `apply_change(Change::Updated)` re-reads the record and spawns a
   supervisor. With no token/key the connect fails auth → `needs_reauth`.
7. Respond 200 with the fresh `ServerView` (same shape as `update`). Idempotent: a second call
   clears nothing and still returns 200.

If the credential write succeeded but step 6 failed, respond 500 with the existing
`saved_not_applied` semantics (change kept, admin retries/restarts).

### Race correctness

Token writes can still happen after the clear through two paths: a supervisor refresh and a
late OAuth callback. Both are fenced by a per-server generation in `OAuthFlow`:

- A save path (`refresh_inner`, `complete_code_flow_by_state`) captures the generation before
  doing network work, then, inside the per-server lock, re-checks it immediately before
  `backend.save`; a mismatch drops the save and returns `AuthRequired`.
- `clear_credentials` takes the same lock, bumps the generation, deletes the row.
- Because the check and save are inside the lock, a save either finishes before the clear (and
  is deleted) or sees the bumped generation (and is skipped).

`cancel_pending` runs before the clear so a pasted/callback completion finds no entry; the
generation covers the case where the entry was already taken and the token exchange is in
flight.

### Authorize

- `begin_code_flow` adds `prompt=select_account` to the authorize URL via `add_extra_param`;
  `state`, PKCE (`code_challenge_method=S256`), scopes, and `redirect_uri` are unchanged.
- The UI dropdown shows "Authorize" for every server with `auth_mode == "oauth2_code"`
  (previously only `needs_reauth`), reusing `AuthorizeDialog`.

### UI

- New row action `server-disconnect` for `auth_mode` in {`oauth2_code`,
  `oauth2_client_credentials`, `api_key`}, opening a destructive `AlertDialog`
  (`server-disconnect-confirm` / `server-disconnect-cancel`) whose copy says the credential is
  removed locally and the account is not signed out at the provider.
- On success: invalidate `["mcp-servers"]`, close the dialog; on failure show the existing
  `servers-action-error` alert.
- `useDisconnectServer()` in `ui/src/api/servers.ts` calls the endpoint and returns `ServerView`.

## Testing strategy

Rust integration tests live in `crates/*/tests/`, unit tests beside the code; UI tests are
`node --test` (API/helpers) plus the bun component harness. "Covered" means: every success
criterion below has an automated test, and changed lines are ≥ 80% covered by
`cargo llvm-cov` intersected with the diff. No test drives behavior through the UI embed.

## Boundaries

| Tier | Items |
|---|---|
| Always | Run `npm run check:task` at task end; keep `rmcp::` inside `fmcp-mcp`; never return secret values; update `SPEC.md` if a normative decision changes; keep changed-line coverage ≥ 80% |
| Ask first | New dependency; changing `rmcp`; changing the `/api/*` shape of existing routes (this adds one route); editing a shipped migration; changing CI |
| Never | Weaken `CONSTRAINTS.md`; add `#[allow]`, `todo!()`, `unimplemented!()`; log raw state/code/token values; commit secrets; delete or skip tests to go green |

## Success criteria

1. `POST /api/mcp-servers/{id}/disconnect` on an enabled `oauth2_code` server with a stored token
   returns 200, and the `oauth_credentials` row for `id` is absent afterwards; the supervisor
   status becomes `needs_reauth` within 10 s.
2. Same call on an `oauth2_client_credentials` server deletes the token row but keeps the stored
   OAuth client (`oauth_client_id` unchanged in the summary).
3. Same call on an `api_key` server returns 200 with `auth.has_api_key == false` and the stored
   `auth_config.api_key` absent; custom header names are unchanged; the status is
   `needs_reauth` within 10 s when the upstream answers 401.
4. In-flight refresh: with a credential backend whose `save` blocks for 300 ms, disconnect
   returns after the clear and the token row is empty when it returns (no resurrection).
5. Late callback: begin an authorize flow, disconnect, then complete the callback/paste with the
   old `state` → 400/403, token row stays empty, and `has_pending` is false.
6. Authorize URL from `POST /:id/oauth/authorize` contains `prompt=select_account` plus the
   existing `code_challenge_method=S256`, `state`, `redirect_uri`, and scope parameters.
7. Unknown id → 404; `auth_mode == "none"` → 400 naming `auth_mode`; no admin cookie → 401;
   second disconnect → 200.
8. `sh scripts/check-arch.sh` reports zero violations; `npm run check:task` is green; changed-line
   coverage ≥ 80%; UI typecheck, unit and component tests are green.

## Out of scope (deferred)

- Provider-side token revocation (RFC 7009) and any audit event for credential removal.
- Per-user upstream identity; credentials stay per server, admin-owned.
- Clearing the DCR-issued OAuth client on disconnect (the edit form's "Clear OAuth client"
  button already covers it).
- Extending `clear_oauth2` on `PUT` to delete tokens (explicitly rejected: mixes configuration
  edits with credential deletion outside the `auth_config` CAS).
- Changing `api_key` header/location configuration during disconnect; only the value is cleared.

## Resolved questions (2026-12-21, answered by requester)

1. Disconnect on a `disabled` server skips the reconnect and stays `disabled` -
   `apply_change` already parks disabled records as `Disabled`; criteria 1-3 assume enabled
   servers, and a disabled-server test asserts the status stays `disabled`.
2. The supervisor-exit bound is 5 s, then abort - a supervisor blocked in a download must not
   hold the request. `reconnect_now`'s 15 s ack timeout is a different budget and is not reused.
