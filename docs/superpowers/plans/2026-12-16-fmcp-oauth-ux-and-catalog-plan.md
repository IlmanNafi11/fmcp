# FMCP OAuth UX & Catalog Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the per-server OAuth callback with one global callback identified by `state`, add automatic RFC 7591 client registration with manual fallback, add a paste-URL completion endpoint, and ship Linear + Trello catalog entries — so a normal user can add an OAuth server from the catalog and simply sign in.

**Architecture:** `OAuthFlow` (fmcp-mcp) gains a state-hash-keyed pending registry, a deliberate DCR/manual client-resolution step before building the authorization manager, and a server-id-returning completion API. Persistence of the DCR-issued client goes through a new `ClientConfigBackend` trait implemented by `McpServersRepo` in fmcp-store, injected into `OAuthFlow` like the existing `CredentialBackend` (fmcp-mcp still never depends on fmcp-store; `scripts/check-arch.sh` stays green). The HTTP layer (fmcp-server) swaps the per-server callback route for `GET /api/oauth/callback` plus `POST /api/oauth/complete`, and relaxes `oauth2_code` validation. The UI replaces the full-page redirect with an authorize dialog (open sign-in in a new tab, paste redirect URL, copyable global callback URL).

**Tech Stack:** Rust workspace (rmcp `=0.9.1`, axum, sqlx/SQLite, serde), React 19 + TanStack Query + Radix (DialogShell) in `ui/` (bun test / node --test).

**Spec:** `docs/superpowers/specs/2026-12-16-fmcp-oauth-ux-and-catalog-design.md`

## Global Constraints

- rmcp pinned `=0.9.1`; rmcp usage stays inside crate `fmcp-mcp` — `sh scripts/check-arch.sh` zero violations (production `src/` strictly; test/bench/example scanned too).
- `CONSTRAINTS.md`: `cargo clippy --workspace --all-targets -- -D warnings` zero warnings, `cargo fmt --all -- --check` zero diffs, no new suppression comments (`#[allow]`, `eslint-disable`, …), no stubs (`todo!()`/`unimplemented!()`), no skipped/deleted tests without a reason in the commit message, no secrets in source/logs/responses.
- Changed-line coverage ≥ 80% (`cargo llvm-cov --workspace --lcov --output-path target/coverage.lcov` intersected with `git diff`); `cargo test --workspace` all pass; run `npm run check:task` at each task end.
- `auth_config` encrypted at rest; API responses never return `client_secret`/tokens; raw `state`, `code`, and provider response bodies never logged.
- `public_base_url` remains required for `oauth2_code` (it is the origin of the global callback `{public_base_url}/api/oauth/callback`, trailing slash trimmed).
- Clean cutover: `/api/mcp-servers/{id}/oauth/callback` is removed with **no alias**; update every in-repo reference (tests included) in the same task.
- UI: existing `data-testid`s preserved where behavior is unchanged; every new control gets a `data-testid`.
- Commit messages in English; one atomic commit per task.

## Review Focus

1. A provider whose discovery advertises `registration_endpoint` on a non-global/metadata host must be **rejected before any registration payload is sent** (SSRF) — same policy as discovered token/authorize endpoints, no ping to the evil host.
2. A second admin (or a guessed state) hitting the callback or `POST /api/oauth/complete` must get the generic 403/4xx and the real pending flow must **stay alive** for its initiator — wrong-admin completion must never burn the flow.
3. The authorize URL must carry the global `redirect_uri` (`{public_base_url}/api/oauth/callback`) and, for a no-manual-credentials record, the **DCR-issued `client_id`** — never `"mcp-client"` from rmcp's internal fallback — and the persisted `client_secret` must round-trip encrypted (ciphertext must not contain the secret).
4. Clearing the Client ID input in the edit form (secret blank → `auth` omitted) must **not** wipe a stored manual/DCR client on save; only the explicit "Clear OAuth client" action may clear it.
5. A pasted URL with a provider `error` param (user denied consent) or a garbage/non-URL string must surface a safe message and keep the pending flow usable for a correct retry.

## File Structure

| File | Responsibility in this plan |
|---|---|
| `crates/fmcp-mcp/src/auth.rs` | `PendingAuthRegistry` lookup-by-state, `OAuthFlow` client resolution (manual/DCR/none), `begin_code_flow`/`complete_code_flow_by_state`, global `callback_url()`. |
| `crates/fmcp-mcp/src/types.rs` | `OAuth2Auth.client_id` becomes `#[serde(default)]` (absent = empty = DCR-eligible). |
| `crates/fmcp-store/src/mcp_servers.rs` | Implements `ClientConfigBackend` (load/persist the record's `oauth2` block); `redacted()` unchanged. |
| `crates/fmcp-server/src/handlers/mcp_servers.rs` | `validate_auth` relaxes `oauth2_code`; `ServerInput.clear_oauth2` + update merge. |
| `crates/fmcp-server/src/handlers/mcp_servers/oauth.rs` | Global callback handler, `POST /api/oauth/complete`, shared completion helper. |
| `crates/fmcp-server/src/lib.rs` | Route swap: remove per-server callback, add `/api/oauth/callback` + `/api/oauth/complete`. |
| `crates/fmcp-server/src/state.rs`, `crates/fmcp/src/main.rs` | Wire the real backends into `OAuthFlow` (see Task 2 note). |
| `crates/fmcp-store/src/catalog.rs` | `linear` + `trello` entries; counts 6 → 8 in tests. |
| `ui/src/api/servers.ts` | `useCompleteOAuth()`, `clear_oauth2` in `ServerInput`/`toServerInput`. |
| `ui/src/pages/Servers.tsx` | Authorize dialog (sign-in link, paste field, callback URL copy). |
| `ui/src/pages/views/ServerForm.tsx` | Optional Client ID hint, callback URL display, "Clear OAuth client" action. |

Existing tests to update in-place during cutover: `crates/fmcp-mcp/tests/auth.rs` (complete-flow signatures), `crates/fmcp-server/tests/oauth_routes.rs` (callback URI), `crates/fmcp-server/tests/admin_routes.rs:416-449` (generic-403 matrix URI), `crates/fmcp-store/src/catalog.rs` tests (6 → 8), `ui/src/api/servers.test.ts` if assertions pin the authorize flow.

---

### Task 1: State-keyed pending registry + global callback URL (fmcp-mcp core)

**Files:**
- Modify: `crates/fmcp-mcp/src/auth.rs:280-372` (`PendingEntry`, `PendingAuthRegistry`), `:476-487` (`callback_url`), `:581-660` (`begin_code_flow`, `complete_code_flow`)
- Modify: `crates/fmcp-mcp/src/types.rs:52-60` (`OAuth2Auth.client_id` serde default)
- Test: `crates/fmcp-mcp/tests/auth.rs`

**Interfaces:**
- Consumes: existing `PendingAuthRegistry::insert(server_id, manager, csrf, admin_id, authorize_url)`, `OAuthFlow::pending_for(server_id)`, mock IdP harness (`spawn_mock_oauth`, `state_of`, `setup`, `record`).
- Produces:
  - `PendingEntry.server_id: String` (new stored field; taken atomically with the entry).
  - `PendingAuthRegistry::take_if_state_matches_for_admin(incoming_state: &str, expected_admin: &str) -> Option<(String, AuthorizationManager)>` — replaces the server-id-keyed take; hash compare + admin check + expiry + atomic removal happen under one lock; returns the entry's server id.
  - `OAuthFlow::callback_url(&self) -> Result<String, UpstreamError>` — global `{base}/api/oauth/callback`, **no server id parameter**.
  - `OAuthFlow::complete_code_flow_by_state(&self, expected_admin: &str, code: &str, state: &str) -> Result<String, UpstreamError>` — returns the completed record's server id; supersedes `complete_code_flow` (old signature deleted, all callers migrated in this task).
  - `OAuth2Auth.client_id: String` with `#[serde(default)]` so pre-existing seeded rows without an `oauth2` block deserialize as empty.

- [ ] **Step 1: Write the failing tests**

In `crates/fmcp-mcp/tests/auth.rs`, migrate the existing flow tests to the new completion API and add:
- `global_callback_url_is_server_independent`: begin a flow for `srv-oauth`; assert the authorize URL's `redirect_uri` query param equals `{PUBLIC_BASE}/api/oauth/callback`.
- `complete_by_state_returns_server_id_and_second_caller_loses`: complete via `complete_code_flow_by_state(&admin, "mock-code", &state)` → `Ok("srv-oauth")`; second call with the same state → `AuthRequired`.
- Keep-and-extend the current invariants under the new names: `empty_state_never_completes_a_flow`, `wrong_state_keeps_pending_and_correct_retry_succeeds`, `complete_code_flow_rejects_wrong_admin_and_keeps_pending` (via the state-keyed API), `complete_code_flow_without_pending_is_auth_required` (via the state-keyed API).
- Update every existing `complete_code_flow(...)` call site in the file to the new signature (compile must fail until Step 3).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p fmcp-mcp --test auth`
Expected: FAIL — compile errors (`complete_code_flow_by_state`/`callback_url` signatures not found) and the redirect_uri assertion fails against the old per-server URL.

- [ ] **Step 3: Implement the state-keyed registry + global callback**

In `crates/fmcp-mcp/src/auth.rs`:
- `PendingEntry` gains `server_id: String`; `insert(...)` sets it from its `server_id` parameter (map stays keyed by server id — one pending flow per server, replacement semantics unchanged).
- Replace `take_if_state_matches_for_admin(server_id, incoming_state, expected_admin)` with `take_if_state_matches_for_admin(incoming_state, expected_admin) -> Option<(String, AuthorizationManager)>`: under one lock, iterate entries, `ct_eq(sha256(incoming), entry.state_hash)`, skip-and-remove expired, admin must equal, then remove and return `(entry.server_id, entry.manager)`. Empty incoming state or empty admin → `None` (existing structural rule: an entry with hash of `""` is never inserted).
- `callback_url(&self) -> Result<String, UpstreamError>`: `format!("{}/api/oauth/callback", base.trim_end_matches('/'))`; missing/blank `public_base_url` → same `Config` error as today.
- `begin_code_flow(rec, admin_id, server_id)`: use the global callback; keep the empty-CSRF rejection and `pending.insert(...)`.
- Replace `complete_code_flow(expected_admin, server_id, code, state)` with `complete_code_flow_by_state(expected_admin, code, state) -> Result<String, UpstreamError>`: prune, empty-state rejection, atomic take (above), `manager.exchange_code_for_token(code, state)`, return the server id. Delete the old method; update doc comments that cite the old signature.
- In `crates/fmcp-mcp/src/types.rs`: add `#[serde(default)]` to `OAuth2Auth.client_id`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p fmcp-mcp --test auth`
Expected: PASS (all migrated + new flow tests).

- [ ] **Step 5: Commit**

```bash
git add crates/fmcp-mcp/src/auth.rs crates/fmcp-mcp/src/types.rs crates/fmcp-mcp/tests/auth.rs
git commit -m "feat(oauth): state-keyed pending registry and global callback URL"
```

---

### Task 2: Automatic DCR with manual fallback (fmcp-mcp + fmcp-store persistence)

**Files:**
- Modify: `crates/fmcp-mcp/src/auth.rs` (`configured_manager`, add client resolution + DCR request)
- Modify: `crates/fmcp-store/src/mcp_servers.rs` (implement `ClientConfigBackend`)
- Modify: `crates/fmcp-server/src/state.rs:166-177`, `crates/fmcp/src/main.rs:85-92`, `crates/fmcp-mcp/src/fixture.rs` (backend plumbing)
- Test: `crates/fmcp-mcp/tests/auth.rs`, `crates/fmcp-store/src/mcp_servers.rs` (unit tests)

**Interfaces:**
- Consumes: Task 1's `callback_url()`; rmcp 0.9.1 `AuthorizationManager::new(server_url)`, `.with_client(http)`, `discover_metadata() -> AuthorizationMetadata { authorization_endpoint, token_endpoint, registration_endpoint: Option<String>, additional_fields }`, `configure_client(OAuthClientConfig)`, `set_credential_store(...)`; `validate_discovered_endpoint(discovered, None, &allow_cidrs, what)`; existing `self.http` guarded client and `self.allow_cidrs`.
- Produces:
  - `pub trait ClientConfigBackend: Send + Sync` in `auth.rs` (alongside `CredentialBackend`) with `async fn load_oauth2(&self, server_id: &str) -> Result<Option<OAuth2Auth>, UpstreamError>` and `async fn save_oauth2(&self, server_id: &str, oauth: &OAuth2Auth) -> Result<(), UpstreamError>`.
  - `OAuthFlow::try_with_allowlist(backend, client_configs: Option<Arc<dyn ClientConfigBackend>>, pending, public_base_url, allow_cidrs)` — **new parameter position 2**; `try_new`/`try_from_backend` pass `None`. `fixture::test_support` gains a matching constructor forwarded by existing helpers.
  - `fn select_token_auth_method(metadata: &AuthorizationMetadata) -> Option<&'static str>` (module-level, unit-tested): `"none"` if `token_endpoint_auth_methods_supported` (in `additional_fields`) advertises `"none"` or the field is absent; else `"client_secret_basic"` if advertised; else `None` (DCR unsupported this cycle).
  - `async fn resolve_client_config(&self, rec: &McpServerRecord, redirect_uri: &str) -> Result<OAuth2Auth, UpstreamError>` — manual (non-empty stored `client_id`, from `rec` if present else `load_oauth2`) → return as-is, never overwritten; else DCR (below); else actionable `Config`/`AuthRequired` error naming the manual-settings remedy. **`configured_manager` must not call `OAuthState::start_authorization`** (it silently registers with rmcp's hardcoded `"none"` and discards the issued client as `"mcp-client"` fallback): rework it to `discover_metadata()` (read-only; then assign metadata via the same rmcp-internal sequence the current code uses only if `configure_client` requires populated metadata — verify against the vendored 0.9.1 source while implementing) → validate discovered token/authorize endpoints (existing calls) → `configure_client` with the resolved config. `client_credentials`/`refresh_inner` call sites keep working: they resolve from `rec` (stored client_id non-empty there) and never trigger DCR.
  - DCR request: POST JSON via `self.http` to the validated `registration_endpoint`: `{client_name: "FMCP", redirect_uris: [redirect_uri], grant_types: ["authorization_code","refresh_token"], response_types: ["code"], token_endpoint_auth_method: <selected>}`. Require non-empty `client_id` in the 2xx JSON; `client_secret` optional. Persist via `save_oauth2(rec.id, &OAuth2Auth{client_id, client_secret, scopes: rec's scopes or empty, authorize_url: None, token_url: None})` **before** returning; if no `ClientConfigBackend` is wired → actionable error (never proceed with a throwaway client). Response body never logged; provider error body never surfaced (log status code only).
  - Actionable error text (both branches): `"oauth provider does not support automatic client registration; enter a Client ID in server settings"` / `"automatic client registration was refused by the provider; enter a Client ID in server settings"` mapped on `UpstreamError::Config`.
  - `McpServersRepo` implements it: `load_oauth2` = `get(id)?.auth_config.oauth2`; `save_oauth2` = load record, replace `auth_config.oauth2 = Some(oauth)`, preserve every other field verbatim, `update(&rec)` (encrypted by existing path), map `FmcpError` → `UpstreamError::Config` with a static string.
- **Wiring note (discovered during recon):** production currently builds `OAuthFlow` with `InMemoryBackend` (`state.rs:169`) — token credentials also live only in memory in prod today. This task wires only the **client-config** backend for real (`McpServersRepo`); the token `CredentialBackend` wiring is out of scope here. `main.rs::serve` and `AppStateBuilder::build` default path must pass `Some(Arc::new(McpServersRepo))` so DCR persistence works in the shipped binary; tests that build `AppState` without a store keep `None`.

- [ ] **Step 1: Write the failing tests**

In `crates/fmcp-mcp/tests/auth.rs` (mock already advertises `registration_endpoint` + counts hits via a new `register_count: Arc<AtomicUsize>` in `MockState`):
- `begin_without_client_id_registers_persists_and_uses_issued_client`: record with `oauth2: Some(OAuth2Auth{client_id: "", client_secret: None, ..})`; `begin_code_flow` → authorize URL contains `client_id=fmcp-client` (mock-issued) and `redirect_uri={PUBLIC_BASE}/api/oauth/callback`; `register_count == 1`; fake backend's stored config now has `client_id == "fmcp-client"`. Use a new in-memory/fake `ClientConfigBackend` in the test.
- `begin_with_stored_client_id_skips_dcr`: existing `record()` fixture → `register_count == 0`, authorize URL keeps `client_id=fmcp-client` from the record.
- `begin_without_client_id_and_without_registration_endpoint_is_actionable`: mock variant whose well-known doc omits `registration_endpoint` → error detail contains `"enter a Client ID in server settings"`; no `/register` hit.
- `token_auth_method_selection`: unit tests for `select_token_auth_method` — absent field → `Some("none")`; `["client_secret_post","client_secret_basic"]` → `Some("client_secret_basic")`; `["client_secret_post"]` only → `None` → `begin` returns the actionable error and registers nothing.
- `registration_endpoint_on_metadata_host_is_never_posted` (Review Focus 1): mock advertises `registration_endpoint = http://169.254.169.254/register` (or a `trap` counter sibling) → `begin` errors with the actionable message and the trap counter stays 0.
- Existing flow tests (`code_flow_persists_credentials_and_refreshes`, SEC-A1 pin tests) must keep passing — they use the manual path and now also prove `start_authorization`'s hidden DCR is gone (assert `register_count == 0` there).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p fmcp-mcp --test auth`
Expected: FAIL — new tests fail (today `configured_manager` overwrites with the empty stored client / rmcp fallback) and `ClientConfigBackend` does not exist.

- [ ] **Step 3: Implement client resolution + DCR**

Per Interfaces above. Keep all `validate_discovered_endpoint` calls; add `validate_discovered_endpoint(registration_endpoint, None, &self.allow_cidrs, "registration")` **before** the POST. Remove the `OAuthState::start_authorization` block; build the manager via discovery + `configure_client(OAuthClientConfig{client_id, client_secret, scopes, redirect_uri})`. Implement `select_token_auth_method`, `resolve_client_config`, the trait, the `McpServersRepo` impl, and the constructor plumbing (`try_with_allowlist` signature + `fixture.rs` forwarding + `state.rs`/`main.rs` wiring). Errors from `load_oauth2`/`save_oauth2` surface as `UpstreamError::Config("oauth client config store unavailable")` (static, no internal detail).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p fmcp-mcp --test auth && cargo test -p fmcp-store mcp_servers`
Expected: PASS, including the store round-trip test (save via `ClientConfigBackend`, reload by id, secret absent from the raw `auth_config_enc` column bytes).

- [ ] **Step 5: Commit**

```bash
git add crates/fmcp-mcp/src/auth.rs crates/fmcp-mcp/src/fixture.rs crates/fmcp-mcp/tests/auth.rs crates/fmcp-store/src/mcp_servers.rs crates/fmcp-server/src/state.rs crates/fmcp/src/main.rs
git commit -m "feat(oauth): automatic DCR with manual-credential fallback persisted encrypted"
```

---

### Task 3: Relax `oauth2_code` validation + explicit clear signal (fmcp-server)

**Files:**
- Modify: `crates/fmcp-server/src/handlers/mcp_servers.rs:241-324` (`validate_auth`), `:99-112` (`ServerInput`), `:495-563` (`update` merge; `update_by_slug` shares it)
- Test: `crates/fmcp-server/tests/` (handler tests are inline `#[cfg(test)] mod tests` in `mcp_servers.rs`; add there)

**Interfaces:**
- Consumes: existing `ServerInput { auth: Option<AuthConfig> }` partial-update semantics ("absent `auth` keeps stored credentials").
- Produces:
  - `validate_auth` `OAuth2Code` arm: `oauth2` block **optional**; `client_id` may be empty (absent/empty = automatic DCR at authorize time). Still required: `public_base_url` non-blank; `token_url`/`authorize_url` validated by `validate_secret_url` when present. `OAuth2ClientCredentials` arm unchanged (still requires client_id/secret/token_url).
  - `ServerInput.clear_oauth2: Option<bool>` (`#[serde(default)]`). Update merge: `validating` uses the post-merge record; when `clear_oauth2 == Some(true)`, the merged `auth_config.oauth2` becomes `None` **regardless** of `input.auth`/`existing`; when absent/false, merge is exactly today's behavior. A `clear_oauth2: true` on create is rejected with `validation("clear_oauth2", "only valid on update")` — simplest: ignore-on-create is wrong (silent no-op); validate it in `create`. (If `update_by_slug` routes through `update`, it inherits this.)

- [ ] **Step 1: Write the failing tests** (inline in `mcp_servers.rs` test mod, reusing its existing app-fixture helpers)

- `create_oauth2_code_without_client_id_succeeds`: POST body with `auth_mode: "oauth2_code"`, `auth: {oauth2: {client_id: ""}}` (and a variant with `auth` omitted entirely) → 201; record round-trips with empty/absent oauth2.
- `create_oauth2_code_without_public_base_url_still_rejected`: config without `public_base_url` → 400 `validation_error` on `public_base_url` (existing behavior pinned).
- `update_with_blank_secret_keeps_stored_oauth_client`: create with manual client, PUT with `auth` omitted → stored client_id/secret unchanged (existing rule, now pinned against the new field).
- `update_clear_oauth2_true_clears_stored_client`: PUT `{clear_oauth2: true}` → subsequent GET/redacted summary shows no OAuth client (`has_oauth_client_id == false` per `McpServerSummary` fields); tokens row untouched.
- `create_with_clear_oauth2_true_is_rejected`: POST `{clear_oauth2: true}` → 400.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p fmcp-server mcp_servers`
Expected: FAIL — create-without-client_id returns 400 today; `clear_oauth2` unknown/ignored.

- [ ] **Step 3: Implement**

Edit `validate_auth`'s `OAuth2Code` arm per Interfaces; add the `ServerInput` field; apply the clear in `update` **before** `validate_wiring`/`validate_auth` so validation sees the cleared config; reject in `create`. Do not touch the `OAuth2ClientCredentials` arm.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p fmcp-server mcp_servers`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fmcp-server/src/handlers/mcp_servers.rs
git commit -m "feat(oauth): oauth2_code no longer requires client_id; explicit clear_oauth2"
```

---

### Task 4: HTTP layer — global callback route + paste-URL completion (cutover)

**Files:**
- Modify: `crates/fmcp-server/src/lib.rs:42-50` (routes)
- Modify: `crates/fmcp-server/src/handlers/mcp_servers/oauth.rs` (handlers), `crates/fmcp-server/src/handlers/mcp_servers.rs:31` (re-export)
- Test: `crates/fmcp-server/tests/oauth_routes.rs`, `crates/fmcp-server/tests/admin_routes.rs:416-449`

**Interfaces:**
- Consumes: Task 1's `complete_code_flow_by_state(expected_admin, code, state) -> Result<String /*server_id*/, UpstreamError>`; existing `resolve_admin_from_cookie(&state, &headers)`, `AuthedAdmin` extractor, `repo(&state)`, `apply_change` helper in `mcp_servers.rs` (same module tree — `super::apply_change` is `pub(crate)`-visible there; if not, add the completion helper in `oauth.rs` calling `super::apply_change`).
- Produces:
  - Route `GET /api/oauth/callback` → `oauth_callback(State, headers, RawQuery)` (no `Path`): cookie-resolved admin or generic 403 → parse `code`/`state` (empty-after-decode = missing, existing rule) → `complete_code_flow_by_state` → on success `apply_change(Change::Updated)` when the record is enabled (failure → `saved_not_applied` 500, same shape as update) → 302 `/workspace/servers?reauth=ok`. Every other failure after authentication collapses to the generic 403. No server-existence peek (state lookup replaces it).
  - Route `POST /api/oauth/complete` → `oauth_complete(State, AuthedAdmin, Json<CompleteInput>)` with `CompleteInput { url: String }`:
    - Parse `url` as an absolute URL; if that fails, treat the whole string as a raw query string. Extract `code`, `state`, `error` (form-decoded). Provider `error` present → 400 `validation_error` with message `"The provider did not grant access: {error}"` (error **code** only) and the flow is **not** consumed.
    - Missing/empty `code` or `state` → 400 `validation_error`.
    - `complete_code_flow_by_state(admin.id, code, state)`; failure → 400 safe message `"Authorization expired or invalid. Start authorization again."` (never reveals another admin's flow).
    - Success → same `apply_change(Change::Updated)` step (only when enabled; `saved_not_applied` on failure) → `200 {"status":"complete"}`.
  - `POST /api/mcp-servers/{id}/oauth/authorize` unchanged (still `AuthedAdmin`, `{authorize_url}`), except: drop the `rec.auth_config.oauth2.is_none()` rejection (a DCR-eligible record with no oauth2 block must be authorizable); keep the not-found 404.
  - Old route line deleted; `pub use oauth::{oauth_authorize, oauth_callback}` updated to include `oauth_complete`.

- [ ] **Step 1: Write/migrate the failing tests**

In `crates/fmcp-server/tests/oauth_routes.rs`:
- Migrate `callback(...)` helper URI to `/api/oauth/callback?{query}`.
- Migrate `authorize_via_api` unchanged; `pending_for(SERVER_ID)` assertions unchanged (registry still keyed by server for peek).
- Add `paste_complete_succeeds_and_applies`: authorize as Alice → POST `/api/oauth/complete` `{url: "http://127.0.0.1:9/api/oauth/callback?code=mock-code&state={state}"}` with Alice cookie → 200 and the credential repo has the token.
- Add `paste_complete_wrong_admin_is_safe_4xx_and_flow_survives`: Bob completes with Alice's state → 400 with the safe message, flow still completes for Alice afterwards.
- Add `paste_complete_provider_error_surfaces_code_without_consuming`: url with `?error=access_denied&state=...` → 400 containing `access_denied`; Alice can still complete with the good code.
- Add `paste_complete_garbage_is_400`: `{url: "not a url"}` → 400.
- Add `old_per_server_callback_route_is_gone`: GET `/api/mcp-servers/{id}/oauth/callback?...` → 404 (fallback).
- In `admin_routes.rs` generic-403 matrix: replace the per-server callback URI with `/api/oauth/callback` (keep the special-cased `generic_forbidden` comparison keyed on the new URI).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p fmcp-server --test oauth_routes --test admin_routes`
Expected: FAIL — new routes absent (404), old callback tests hit the removed route.

- [ ] **Step 3: Implement**

Per Interfaces. Factor the shared tail (`complete → apply_change(Updated) if enabled → success response`) into one `complete_and_apply(state, admin_id, &code, &state) -> Result<String, ApiError>` helper used by both handlers; the GET maps any completion error to `forbidden()`, the POST maps it to the safe 400. Keep `percent_decode_form` query parsing identical to today's callback.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p fmcp-server --test oauth_routes --test admin_routes`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fmcp-server/src/lib.rs crates/fmcp-server/src/handlers/mcp_servers.rs crates/fmcp-server/src/handlers/mcp_servers/oauth.rs crates/fmcp-server/tests/oauth_routes.rs crates/fmcp-server/tests/admin_routes.rs
git commit -m "feat(oauth): global callback route and paste-URL completion endpoint"
```

---

### Task 5: Catalog — Linear + Trello entries

**Files:**
- Modify: `crates/fmcp-store/src/catalog.rs:48-135` (`CATALOG`), tests `:196-326`
- Test: same file's `#[cfg(test)] mod tests`

**Interfaces:**
- Consumes: existing `CatalogEntry` shape and `CatalogSeeder` (seeds `AuthConfig::default()` for non-api-key entries — an `oauth2_code` entry therefore already carries the "empty OAuth2 template"; no seeder change expected, verify while implementing).
- Produces: two new entries appended to `CATALOG`:
  - `linear`: name `Linear`, description `"Issue tracking: search, create, and update Linear issues."`, `StreamableHttp`, url `https://mcp.linear.app/mcp`, `OAuth2Code`, `api_key: None`, doc_url `https://linear.app/docs/mcp`, `verified_at` = probe date used at implementation time (re-probe `https://mcp.linear.app/.well-known/oauth-authorization-server` + `POST`/GET `https://mcp.linear.app/mcp` — 401 expected — and stamp that date).
  - `trello`: name `Trello`, description `"Project boards: manage Trello boards, lists, and cards."`, `StreamableHttp`, url `https://mcp.trello.com/v1`, `OAuth2Code`, `api_key: None`, doc_url `https://support.atlassian.com/trello/docs/connect-trello-to-ai-assistants-with-trello-mcp/`, `verified_at` = implementation-time probe (401 on `/v1` = alive; metadata 503 at design time does not block inclusion — authorize attempts DCR then falls back to manual).

- [ ] **Step 1: Write the failing tests**

- Update `seeding_is_idempotent` count 6 → 8, `all_entries_have_verification_date` `n == 8`, `seeded_entries_are_disabled_with_expected_wiring`: extend the oauth2 arm `"canva" | "notion"` → `"canva" | "notion" | "linear" | "trello"`, `CATALOG.len() == 8`.
- Add `linear_and_trello_are_oauth2_code_with_expected_urls`: assert both slugs, exact URLs above, `auth_config.oauth2` is `None` after seeding (empty template → DCR at authorize).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p fmcp-store catalog`
Expected: FAIL — counts still 6, new slugs absent.

- [ ] **Step 3: Implement**

Probe both endpoints (record status codes; stamp `verified_at` with today's RFC3339 date), append the two entries. If the seeder needs an explicit empty `OAuth2Auth` template for oauth2 entries instead of `None`, use `OAuth2Auth { client_id: String::new(), client_secret: None, scopes: vec![], authorize_url: None, token_url: None }` — pick whichever `validate_auth` (Task 3) accepts without migration; document the choice in the commit body.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p fmcp-store catalog`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fmcp-store/src/catalog.rs
git commit -m "feat(catalog): add Linear and Trello OAuth2 entries"
```

---

### Task 6: UI — authorize dialog with paste-URL fallback + callback URL surfaces

**Files:**
- Modify: `ui/src/pages/Servers.tsx` (`onAuthorize`, dialogs), `ui/src/api/servers.ts:509-518` (`useAuthorizeServer` area)
- Modify: `ui/src/pages/views/ServerForm.tsx:400-446` (OAuth section)
- Test: `ui/src/api/servers.test.ts` (add `toServerInput` clear coverage if the hook test file pattern fits; component test via existing bun/happy-dom pattern — see `ui/src/components/ui/dialog.test.tsx` for the harness, add `ui/src/pages/servers-authorize-dialog.test.tsx` only if it fits that harness without new deps)

**Interfaces:**
- Consumes: `POST /api/mcp-servers/{id}/oauth/authorize` → `{authorize_url}` (unchanged); `useMe()` (`ui/src/lib/session.ts`) for `public_base_url`; Task 3's `clear_oauth2` wire field; `DialogShell` (`ui/src/components/ui/dialog.tsx`).
- Produces:
  - `useCompleteOAuth()` in `servers.ts`: `POST /api/oauth/complete` body `{url}` → `200 {status:"complete"}`.
  - Global callback URL helper: `oauthCallbackUrl(publicBaseUrl: string | null): string` = `` `${(publicBaseUrl ?? window.location.origin).replace(/\/+$/, "")}/api/oauth/callback` `` (in `servers.ts`, unit-tested).
  - `Servers.tsx`: `onAuthorize` no longer navigates `window.location`. It calls authorize, then opens `DialogShell` (title `Authorize {server.name}`, `data-testid="servers-authorize-dialog"`) containing:
    - `a[data-testid="servers-authorize-open"]` → `authorize_url`, `target="_blank" rel="noopener noreferrer"`, label "Open sign-in page".
    - Read-only callback URL (`data-testid="servers-authorize-callback-url"`) + copy button (`servers-authorize-copy-callback`, `navigator.clipboard.writeText`).
    - Paste input `data-testid="servers-authorize-paste-url"` + submit `data-testid="servers-authorize-paste-submit"`: calls `useCompleteOAuth`; success → invalidate `["mcp-servers"]`, show the existing `servers-reauth-ok` confirmation, close dialog; failure → inline `role="alert"` text (server message) and keep dialog open.
    - Cancel (`servers-authorize-cancel`) closes without completing (pending flow expires server-side).
  - Authorize failure (e.g. DCR refused) shows actionable text plus the callback URL and a button (`servers-authorize-open-settings`, `data-testid="servers-authorize-open-settings"`) that opens the edit form for that server.
  - `ServerForm.tsx` OAuth section (only when `authMode === "oauth2_code"`):
    - Client ID `Field` hint: `"Leave blank to auto-register when the provider supports it."` (keep `data-testid="server-form-oauth-client-id"`).
    - Callback URL display (`data-testid="server-form-oauth-callback-url"`, copy button `server-form-oauth-copy-callback`) from `useMe().public_base_url` via `oauthCallbackUrl`.
    - "Clear OAuth client" button (`data-testid="server-form-oauth-clear"`, rendered only in edit mode when `existing.hasOauthClientId`): sets a local `clearOauth2` flag included in the submit payload.
  - `servers.ts` `ServerInput` gains `clear_oauth2?: boolean`; `toServerInput` includes it **only** when the flag is set (omitted otherwise — absence must never clear, Review Focus 4). Plumbing: `FormState` gains `oauthClearClient: boolean` (default `false` in `blankForm`; `formFromServer` keeps `false`).

- [ ] **Step 1: Write the failing tests**

- `servers.test.ts`: `oauthCallbackUrl("https://pub.example.com/")` → `"https://pub.example.com/api/oauth/callback"`; `toServerInput` edit-mode with `oauthClearClient: true` → body has `clear_oauth2: true`; with flag false/absent and blank secret → body has **no** `auth` and **no** `clear_oauth2`.
- Component test (if harness fits): render `Servers` with mocked api — click Authorize row action → dialog appears with `servers-authorize-open` href = authorize_url; paste submit calls `/api/oauth/complete`. If the page-level harness does not fit cheaply, extract the dialog into `ui/src/pages/views/AuthorizeDialog.tsx` and test that component the same way `dialog.test.tsx` tests `DialogShell`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cd ui && npm test && bun test src/pages/servers-authorize-dialog.test.tsx` (or the chosen component-test path)
Expected: FAIL — helper/hook/flag do not exist; dialog absent.

- [ ] **Step 3: Implement**

Per Interfaces. Preserve all existing testids (`servers-reauth-ok`, form field testids, row actions). No polling auto-close (spec leaves it optional — servers query already polls every 5 s).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cd ui && npm run typecheck && npm test && npm run test:components && npm run typecheck:test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add ui/src/api/servers.ts ui/src/api/servers.test.ts ui/src/pages/Servers.tsx ui/src/pages/views/ServerForm.tsx ui/src/pages/views/AuthorizeDialog.tsx ui/src/pages/servers-authorize-dialog.test.tsx
git commit -m "feat(ui): authorize dialog with paste-URL fallback and callback URL copy"
```
(Adjust the file list to what was actually created.)

---

### Task 7: Full gate + live smoke

**Files:**
- No production files expected; fix-forward commits only if the gate exposes a defect in Tasks 1-6.

- [ ] **Step 1: Run the full gate**

Run: `npm run check:task` then `npm run check:full` and `cd ui && npm run build`
Expected: PASS — fmt/clippy `-D warnings`, semgrep, gitleaks, all workspace tests, `cargo deny`, osv-scan, `scripts/check-arch.sh` (zero `rmcp::` outside `fmcp-mcp`). Record changed-line coverage from `cargo llvm-cov --workspace --lcov --output-path target/coverage.lcov` (≥ 80% of changed lines).

- [ ] **Step 2: Live smoke (manual, against the mock IdP pattern)**

Boot `fmcp` with `public_base_url` set and a catalog `linear` row enabled; click Authorize → dialog shows global callback URL; complete sign-in in the new tab → redirect lands on `/workspace/servers?reauth=ok` and the server reconnects without restart. Repeat once via pasted URL (sign in, copy the address-bar URL before it loads, paste into the dialog). Record outcomes in the commit/PR description; do **not** add live-network tests to the suite.

- [ ] **Step 3: Commit (only if fix-forwards were needed)**

```bash
git commit -m "fix(oauth): address gate/smoke findings from OAuth UX rollout"
```

---

## Self-Review

**1. Spec coverage**

| Spec requirement | Task |
|---|---|
| G1 global callback, state lookup, clean cutover | 1 (core) + 4 (routes/tests) |
| G2 automatic DCR first, manual always, persisted encrypted, never overwrite stored client_id | 2 + 3 (validation) |
| G2 explicit clear signal; blank-form-field ≠ clear | 3 (API) + 6 (UI) |
| G3 `POST /api/oauth/complete`, provider-error surface, producer of truth = same completion path | 4 |
| G3 completion triggers `apply_change(Change::Updated)` for enabled servers; `saved_not_applied` on failure | 4 |
| G4 Linear + Trello, empty OAuth template, `verified_at` probe | 5 |
| G6 callback URL in edit form + authorize dialog, actionable authorize-failure UX | 6 |
| G5 security invariants (initiator binding, constant-time hash compare, generic 403, SSRF incl. registration endpoint, no secrets in logs/responses) | 1, 2, 4 tests |
| Token-endpoint-auth-method selection (`none` → `client_secret_basic` → unsupported) | 2 (`select_token_auth_method`) |
| Absent `oauth2` = empty default (pre-existing canva/notion rows usable, no migration) | 1 (`#[serde(default)]`) + 3 |
| Figma skipped; no new table; no provider hardcoding; no alias route | 5 (absence), 2/4 (structure) |

**2. Step scan** — Each code step names exact signatures/files/values; test steps carry concrete assertions. The one deliberate unknown (whether `configure_client` needs rmcp-internal metadata assignment after removing `start_authorization`) is flagged in Task 2 Interfaces with the verification method (vendored 0.9.1 source) — the only reasonable implementation path either way is discovery → validate → `configure_client`, so the step stays unambiguous.

**3. Type consistency** — `complete_code_flow_by_state(admin, code, state) -> Result<String, UpstreamError>` is defined in Task 1 and consumed identically in Task 4. `ClientConfigBackend::{load_oauth2,save_oauth2}` defined in Task 2, implemented for `McpServersRepo`, tested via the fake in the same task. `clear_oauth2` wire field defined in Task 3, consumed in Task 6. `oauthCallbackUrl` used by both Task 6 surfaces. `apply_change`/`Change::Updated` reuse the existing helper from `mcp_servers.rs`.

**4. Review Focus coverage** — (1) Task 2 `registration_endpoint_on_metadata_host_is_never_posted`. (2) Task 1 wrong-admin/keeps-pending + Task 4 `paste_complete_wrong_admin...`. (3) Task 2 `begin_without_client_id_registers_persists_and_uses_issued_client` + ciphertext assertion in Task 2 Step 4. (4) Task 3 `update_with_blank_secret_keeps_stored_oauth_client` + Task 6 `toServerInput` omission test. (5) Task 4 provider-error + garbage tests.

**5. Proportion** — Plan length is dominated by interface contracts and test names/assertions, not function bodies; the only multi-line algorithm (DCR request shape) is pinned by spec values in prose. One flagged discovery: production `OAuthFlow` currently uses `InMemoryBackend` for tokens (`state.rs:169`) — noted in Task 2 as out of scope (client-config backend is wired for real), so the executor does not silently "fix" or silently skip it.
