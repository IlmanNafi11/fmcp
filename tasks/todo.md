# Todo: Multi-account per MCP server — accounts, per-account grants, VMCP account rules, OAuth and UI

Design: `docs/architecture/constraints.md` → Multi-account per MCP server pass (2027-01-01), owner answers Q1–Q9. Phase 0 completes `domain.md`, `data.md`, `contracts.md`, ADR-013, `diagrams/flow-multi-account.svg` and the owner-authorized Straye artboards.
Plan: `tasks/plan.md`. Previous pass (2026-12-27 code-quality audit) archived at `tasks/archive/2026-12-27-code-quality-audit/`.
Spec: user issue 2027-01-01 (multi account per MCP server, per-account virtual-key grants, account availability directly and through virtual MCPs) + owner answers Q1–Q9 in `constraints.md`.

Rules: `CONSTRAINTS.md` not weakened; no suppression/stub comments; `rmcp` only in `fmcp-mcp` (`sh scripts/check-arch.sh`); secrets never logged or returned; one slug authority (`endpoint_slugs`); one commit per unit with its `decisions.tsv` row when a decision is recorded; a red check stops the next unit.

Status: **planned — no unit started**.

## Checkpoint log

Each checkpoint: `bash scripts/verify.sh` (or `SKIP_SEMGREP=1` rerun on unchanged lint config, recorded) plus `mise exec -- cargo test --workspace`. A failure is repaired in the unit that introduced it before the next unit starts.

## Phase 0: Architecture closeout

- [x] U1: Domain model + ADR-013 for multi-account accounts and A2 tool naming

  **Does:** appends `## Accounts (2027-01-01)` to `docs/architecture/domain.md` (Account entity, primary account, immutable short handle, per-account OAuth health, server/account invariants, account-scoped VMCP rules and key grants, canonical exposed-name invariant); adds `docs/architecture/decisions/ADR-013-multi-account-accounts-and-naming.md` accepted, superseding/amending ADR-007 with the Q1–Q9 options/decision/consequences/rejected options; updates the artifact list and ADR table in `docs/architecture/architecture.md`.

  **Done when:** `domain.md` has the `## Accounts (2027-01-01)` section naming Account, primary account, handle, per-account OAuth health and canonical naming with owners and invariants; ADR-013 is accepted, names ADR-007 as superseded/amended and records the A2 hybrid name contract, hidden aliases and 64/128 budget; `architecture.md` links every artifact and its ADR table has 13 rows.

  **Proof:** `grep -c "^## Accounts (2027-01-01)" docs/architecture/domain.md` = 1 and `grep -c "Status: accepted" docs/architecture/decisions/ADR-013-multi-account-accounts-and-naming.md` = 1 and `test $(grep -c "](" docs/architecture/architecture.md) -eq $(find docs/architecture -type f ! -name architecture.md | wc -l)` and `sh scripts/check-arch.sh`

  **Touches:** `docs/architecture/domain.md`, `docs/architecture/decisions/ADR-013-multi-account-accounts-and-naming.md`, `docs/architecture/architecture.md`

  **Result:** added `## Accounts (2027-01-01)` to `domain.md` (Account, primary account, immutable handle, sealed credentials, per-account OAuth health, A2 canonical exposed names, hidden legacy aliases, account-scoped VMCP rules and key grants, event account identity); wrote accepted ADR-013 amending ADR-007 with the A2/B/C option table, decision, consequences and rejected options; linked ADR-013 and updated artifact descriptions in `architecture.md` (13 ADR rows).
  **Depends on:** —

- [x] U2: Data design — accounts, account-scoped grants/rules, OAuth and migrations 0018–0020

  **Does:** appends `## Multi-account accounts, grants and OAuth (2027-01-01)` to `docs/architecture/data.md`: `mcp_server_accounts` (id, server_id FK cascade, name, handle unique per server, `is_primary` with partial unique index, sealed `auth_config_enc`/`env_enc`, timestamps), `virtual_mcp_tools.account_id`, `virtual_key_grants.account_id`, `oauth_credentials` keyed by `account_id` with AAD `oauth_cred:{account_id}`, indices/UNIQUE/CHECK invariants, primary-account backfill, grant/rule backfill (including target-wide VMCP fan-out), OAuth re-seal note, and the expand/contract migrations `0018_multi_account.sql`, `0019_event_account_identity.sql`, `0020_multi_account_cleanup.sql` with rollback and pre-existing data notes.

  **Done when:** `data.md` names all three migration files, the accounts table and its columns/indices, the one-primary-account-per-server invariant, the grant/rule/OAuth backfill and the legacy duplicate-server note; every invariant has an enforcement cell; rollback steps are recorded.

  **Proof:** `grep -c "0018_multi_account.sql" docs/architecture/data.md` ≥ 1 and `grep -c "0019_event_account_identity.sql" docs/architecture/data.md` ≥ 1 and `grep -c "0020_multi_account_cleanup.sql" docs/architecture/data.md` ≥ 1 and `grep -c "mcp_server_accounts" docs/architecture/data.md` ≥ 3 and `grep -c "is_primary" docs/architecture/data.md` ≥ 2 and `sh scripts/check-arch.sh`

  **Touches:** `docs/architecture/data.md`, `docs/architecture/architecture.md`

  **Result:** added `## Multi-account accounts, grants and OAuth (2027-01-01)` to `data.md` covering `mcp_server_accounts` columns/indices/invariants, account-scoped `virtual_mcp_tools`/`virtual_key_grants`, per-account `oauth_credentials` with `oauth_cred:{account_id}` AAD and boot re-seal, event account snapshots, primary-account backfill including target-wide VMCP fan-out, and expand/contract migrations 0018–0020 with rollback notes; linked the data description in `architecture.md`.
  **Depends on:** U1

- [x] U3: Contracts — account CRUD, per-account OAuth, VMCP/grant account fields and gateway naming

  **Does:** appends `## Multi-account account operations (2027-01-01)` to `docs/architecture/contracts.md` with numbered operations §27–§33: account list/create/update/delete on a server, per-account OAuth authorize/complete/callback, server view account fields, VMCP rule account input/view, virtual-key grant `account_id`, and the gateway `tools/list` canonical names + hidden legacy aliases; each operation gets intent, input, output, failures with codes, idempotency, timeout/volume and an example pair.

  **Done when:** `contracts.md` has §27–§33 with the account field on VMCP rules and key grants, `validation_error` for a multi-account server without an explicit account, per-account OAuth state and the A2 naming/alias rules; `architecture.md` description links the new operations.

  **Proof:** `grep -c "^### 27\. " docs/architecture/contracts.md` = 1 and `grep -c "^### 33\. " docs/architecture/contracts.md` = 1 and `grep -c "account_id" docs/architecture/contracts.md` ≥ 5 and `grep -c "tools/list" docs/architecture/contracts.md` ≥ 1 and `sh scripts/check-arch.sh`

  **Touches:** `docs/architecture/contracts.md`, `docs/architecture/architecture.md`

  **Result:** appended `## Multi-account account operations (2027-01-01)` with §27–§33 covering account list/detail, create, update/delete (primary-account protection), per-account OAuth authorize/complete/callback with state carrying `account_id`, server account summary amendment, VMCP account rules/view, and virtual-key `account_id` grants plus gateway `tools/list` A2 naming and hidden legacy aliases; updated the contracts description in `architecture.md`.
  **Depends on:** U2

- [x] U4: Multi-account gateway flow diagram

  **Does:** adds `docs/architecture/diagrams/flow-multi-account.svg` as a numbered flow: admin adds/authorizes an account → per-account supervisor/status/tool snapshot → key/VMCP account grants/rules → `tools/list` canonical names + alias lookup → `tools/call` to the selected account; updates the index in `docs/architecture/architecture.md`.

  **Done when:** the SVG renders the numbered flow with the account selection/naming branch and both direct/VMCP terminals; `check-flow.py` passes; the index links the new diagram.

  **Proof:** `python3 /home/contact/.agents/skills/arch-diagram-flow/references/check-flow.py docs/architecture/diagrams/flow-multi-account.svg --max-steps 15` and `test $(grep -c "](" docs/architecture/architecture.md) -eq $(find docs/architecture -type f ! -name architecture.md | wc -l)`

  **Touches:** `docs/architecture/diagrams/flow-multi-account.svg`, `docs/architecture/architecture.md`

  **Result:** added `docs/architecture/diagrams/flow-multi-account.svg` with 15 numbered steps (account add/authorize and seal, per-account supervisor/snapshot, account-scoped grants/VMCP rules, A2 canonical name vs hidden legacy alias, grant/health decision, proxy with account telemetry and terminals for validation errors, tool-not-listed, forbidden/upstream and success) and linked it in `architecture.md`.
  **Depends on:** U3

- [x] U5: Straye artboards — Servers accounts and Virtual MCP account groups (+390px)

  **Does:** adds artboards to Straye FMCP file `m9703md53gxxkdbjh16zyry5nh8mm0e6` using its existing tokens/components: `Servers / Accounts`, `Servers / Account Create`, `Servers / Account Edit`, `Virtual MCP / Account Groups`, `Servers / Mobile Accounts`, `Virtual MCP / Mobile Account Groups`; records each artboard id in `docs/architecture/plan.md`.

  **Done when:** the Straye file's `get_basic_info` lists the six named artboards; the desktop artboards follow the existing 1440×900 layout/tokens and the mobile ones 390×844; their ids are recorded in `docs/architecture/plan.md`.

  **Proof:** `mcp-coding get_u_basic_u_info -j '{"fileId":"m9703md53gxxkdbjh16zyry5nh8mm0e6"}' > /tmp/fmcp-straye-u5.json && for n in "Servers / Accounts" "Servers / Account Create" "Servers / Account Edit" "Virtual MCP / Account Groups" "Servers / Mobile Accounts" "Virtual MCP / Mobile Account Groups"; do grep -q "\"name\": \"$n\"" /tmp/fmcp-straye-u5.json || exit 1; done && grep -c "Servers / Accounts" docs/architecture/plan.md`

  **Touches:** Straye FMCP file `m9703md53gxxkdbjh16zyry5nh8mm0e6` (external), `docs/architecture/plan.md`

  **Result:** added six artboards to Straye FMCP file `m9703md53gxxkdbjh16zyry5nh8mm0e6` with existing dark tokens/Inter/mobile status bar: `Servers / Accounts` (`6txt5q7xxu81`), `Servers / Account Create` (`42c00gv0qdi3`), `Servers / Account Edit` (`qktuj46lb23l`), `Virtual MCP / Account Groups` (`lwlc6tjuo38d`), `Servers / Mobile Accounts` (`hll2bvsp25o6`), `Virtual MCP / Mobile Account Groups` (`g2c787cva1c2`); desktop 1440×900 and mobile 390×844; ids recorded in `docs/architecture/plan.md`.
  **Depends on:** U4

- [x] U6: Straye artboards — Virtual Keys account grants, Logs/Dashboard account identity (+390px)

  **Does:** adds artboards to the same Straye FMCP file: `Virtual Keys / Account Grants`, `Logs / Account Filter`, `Dashboard / Accounts`, `Virtual Keys / Mobile Account Grants`, `Logs / Mobile Account Filter`, `Dashboard / Mobile Accounts`; records each artboard id in `docs/architecture/plan.md`.

  **Done when:** the Straye file's `get_basic_info` lists the six named artboards; desktop/mobile follow the existing Straye tokens/components; ids recorded in `docs/architecture/plan.md`.

  **Proof:** `mcp-coding get_u_basic_u_info -j '{"fileId":"m9703md53gxxkdbjh16zyry5nh8mm0e6"}' > /tmp/fmcp-straye-u6.json && for n in "Virtual Keys / Account Grants" "Logs / Account Filter" "Dashboard / Accounts" "Virtual Keys / Mobile Account Grants" "Logs / Mobile Account Filter" "Dashboard / Mobile Accounts"; do grep -q "\"name\": \"$n\"" /tmp/fmcp-straye-u6.json || exit 1; done && grep -c "Virtual Keys / Account Grants" docs/architecture/plan.md`

  **Touches:** Straye FMCP file `m9703md53gxxkdbjh16zyry5nh8mm0e6` (external), `docs/architecture/plan.md`

  **Result:** added six artboards to Straye FMCP file `m9703md53gxxkdbjh16zyry5nh8mm0e6` with existing dark tokens/Inter/mobile status bar: `Virtual Keys / Account Grants` (`dz7j6mrgjpeh`), `Logs / Account Filter` (`gn37y4a9mg4x`), `Dashboard / Accounts` (`erjck7jtx0ly`), `Virtual Keys / Mobile Account Grants` (`0uccn1apyvhx`), `Logs / Mobile Account Filter` (`z5nsths02qzl`), `Dashboard / Mobile Accounts` (`zknhwh2uirie`); desktop 1440×900 and mobile 390×844; ids recorded in `docs/architecture/plan.md`.
  **Depends on:** U5

**Checkpoint:** `bash scripts/verify.sh` and `mise exec -- cargo test --workspace` green before U7 starts.

## Phase 1: Account storage and admin API

- [x] U7: Migration 0018 expand + `AccountsRepo` + primary-account backfill

  **Does:** adds `crates/fmcp-store/migrations/0018_multi_account.sql` creating `mcp_server_accounts` (id, server_id FK cascade, name, handle, `is_primary` partial unique, sealed credential columns, timestamps), adding nullable `account_id` columns to `virtual_mcp_tools`, `virtual_key_grants` and `oauth_credentials`, and backfilling one primary account per existing server plus every existing grant/rule/OAuth row to that primary account; adds `crates/fmcp-store/src/accounts.rs` (`Account`, `NewAccount`, list/get/insert/update/delete/primary lookup, immutable handle generation, primary invariants) and exposes it in `crates/fmcp-store/src/lib.rs`; leaves old server-keyed columns intact for the expand phase.

  **Done when:** a pre-0018 fixture with api_key, oauth, stdio and no-auth servers migrates to exactly one primary account per server; existing grants/rules/OAuth rows carry the primary `account_id`; inserting a second primary fails; account CRUD roundtrips; old server/grant/rule/OAuth queries still pass.

  **Proof:** `mise exec -- cargo test -p fmcp-store accounts && mise exec -- cargo test -p fmcp-store virtual && mise exec -- cargo test -p fmcp-store oauth`

  **Touches:** `crates/fmcp-store/migrations/0018_multi_account.sql`, `crates/fmcp-store/src/accounts.rs`, `crates/fmcp-store/src/lib.rs`, `crates/fmcp-store/src/mcp_servers.rs` (only if the migration test fixture needs the shared helper)

  **Result:** added `0018_multi_account.sql` (accounts table + indices, primary-account backfill from legacy sealed columns, account-aware rebuild of `virtual_mcp_tools`/`virtual_key_grants` with expression unique indexes and target-wide VMCP fan-out to primary accounts, nullable `oauth_credentials.account_id` + unique index), `accounts.rs` (`Account`, `NewAccount`, `UpdateAccount`, `AccountSecrets`, `AccountsRepo` CRUD/list/get/primary lookup/immutable handle/sealed credential read + boot legacy re-seal, primary delete/second-primary conflicts), exported from `lib.rs`; tests cover pre-0018 migration fixture and CRUD/roundtrip/secrets. Updated the migration 0017 table-list test for the new table/version.
  **Depends on:** U6

- [x] U8: Account CRUD API + primary-account auto-create

  **Does:** adds `crates/fmcp-server/src/handlers/mcp_servers/accounts.rs` with `GET/POST /api/mcp-servers/{id}/accounts` and `GET/PUT/DELETE /api/mcp-servers/{id}/accounts/{account_id}` (required name, auto immutable handle, secret-free account view, auth-mode validation, reject a second account on a no-auth server); wires routes in `crates/fmcp-server/src/lib.rs`; updates server create/update in `crates/fmcp-server/src/handlers/mcp_servers.rs` to create/keep the primary account and mirror legacy `auth`/`env` into it; adds route tests in `crates/fmcp-server/tests/mcp_server_accounts_routes.rs`.

  **Done when:** creating an api_key/oauth/stdio server yields one primary account with no secret values returned; listing shows it; a second account can be created, edited and deleted; a no-auth server rejects a second account; unknown server/account returns 404; validation errors name the field; existing `mcp_servers_routes` stay green.

  **Proof:** `mise exec -- cargo test -p fmcp-server --test mcp_server_accounts_routes && mise exec -- cargo test -p fmcp-server --test mcp_servers_routes`

  **Touches:** `crates/fmcp-server/src/handlers/mcp_servers/accounts.rs`, `crates/fmcp-server/src/handlers/mcp_servers.rs`, `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/tests/mcp_server_accounts_routes.rs`, `crates/fmcp-store/src/accounts.rs`

  **Result:** added `handlers/mcp_servers/accounts.rs` with list/get/create/update/delete account endpoints and secret-free `AccountView` (status + OAuth client summary), wired routes in `lib.rs`, added `AppState::accounts_repo`, and made `McpServersRepo` create the primary account atomically with a server row and mirror legacy `auth`/`env` into it on update (covers disconnect too); boot re-seals legacy account ciphertext to account AAD. Added `tests/mcp_server_accounts_routes.rs` (5 tests: primary auto-create/list, second account create/edit/delete with primary-delete 409 `primary_account`, no-auth rejection, field-named validation/404, OAuth secret-free summary + server-update mirror).
  **Depends on:** U7

- [x] U9: OAuth credentials and flow per account + legacy re-seal

  **Does:** rekeys `OAuthCredentialRepo` from `server_id` to `account_id` with AAD `oauth_cred:{account_id}`; adds a boot re-seal in `crates/fmcp-server/src/boot.rs` that decrypts legacy rows under the old context and re-encrypts them to the server's primary account inside one `immediate_tx`; threads `account_id` through `OAuthFlow` pending state/begin/complete and the authorize/callback/complete handlers; adds per-account authorize/reauthorize route tests.

  **Done when:** a pre-U9 OAuth row is re-sealed to the primary account and loads under the new context; two accounts on one server store separate tokens; the callback state names one account and writes only that account; reauthorize updates the same account id/handle; old `oauth_routes` behavior stays green.

  **Proof:** `mise exec -- cargo test -p fmcp-store oauth && mise exec -- cargo test -p fmcp-mcp auth && mise exec -- cargo test -p fmcp-server --test oauth_routes`

  **Touches:** `crates/fmcp-store/src/oauth_credentials.rs`, `crates/fmcp-mcp/src/auth.rs`, `crates/fmcp-server/src/handlers/mcp_servers/oauth.rs`, `crates/fmcp-server/src/boot.rs`, `crates/fmcp-server/tests/oauth_routes.rs`

  **Result:** rebuilt `oauth_credentials` in migration 0018 with `account_id` FK cascade, nullable server_id and partial unique account index; `OAuthCredentialRepo` now resolves exact account id / primary-by-server / expand-phase legacy fallback, seals under `oauth_cred:{account_id}`, and boot re-seals old-context or NULL-account rows to the primary account in one `immediate_tx` (store + boot tests cover re-seal and old-context rejection). `OAuthFlow` keys pending entries by account, records `account_id` per flow, supports `begin_code_flow_for_account` / `complete_code_flow_for_account`, clears per-account credentials under the server fence, and resolves per-account OAuth client configs (`AccountsRepo` methods + `ClientConfigBackend` account hooks; primary DCR mirrors to the legacy server row). Added `POST /api/mcp-servers/{id}/accounts/{account_id}/oauth/authorize`, account_id in authorize/complete responses, server-level authorize resolving the primary account, and disconnect clearing every account. Tests: per-account concurrent flows write only the named account, stale state fails without consuming sibling flow, reauthorize keeps id/handle, server-level resolves primary; old `oauth_routes` (33) green.
  **Depends on:** U8

**Checkpoint:** `bash scripts/verify.sh` and `mise exec -- cargo test --workspace` green before U10 starts.

## Phase 2: Runtime, naming and gateway

- [x] U10: `UpstreamManager` per-account runtime

  **Does:** extends `ServerRepo` with account reads (`accounts_for_server`, `get_account`, `secrets_for_account`, `enabled_accounts`) and implements them in `fmcp-store`; refactors `UpstreamManager` to key supervisors, status, tool snapshots, sessions and `apply_change` by `account_id` (one layer-1 supervisor and layer-2 session per account), while keeping server-level aggregate helpers for the existing server handlers/inbound path until U12/U15; updates account/server change hooks and tests.

  **Done when:** two accounts of one server each run their own supervisor/status/tool snapshot/session; disabling/removing one account stops only it; the server aggregate status reflects its accounts; existing manager tests and the old single-account path stay green.

  **Proof:** `mise exec -- cargo test -p fmcp-mcp manager && mise exec -- cargo test -p fmcp-store accounts`

  **Touches:** `crates/fmcp-mcp/src/manager.rs`, `crates/fmcp-store/src/mcp_servers.rs`, `crates/fmcp-store/src/accounts.rs`, `crates/fmcp-store/src/lib.rs`, `crates/fmcp-mcp/tests/manager.rs`

  **Result:** added `AccountRecord`/`AccountSecrets` and defaulted account methods on `ServerRepo` (legacy backends keep the single synthetic server-keyed account); `McpServersRepo` implements account list/get/secrets/enabled-accounts plus a metadata-only `get_runtime_record` so boot decrypts account secrets without touching the legacy server mirror. `UpstreamManager` now keys supervisors, handles, snapshots, tool versions, static-auth clients and layer-2 sessions by account, exposes `status_for_account`/`tools_for_account`/`tools_stamp_for_account`/`session_for_account`/`apply_account_change`, aggregates server status across accounts (healthy sibling never marked needs_reauth), reconciles all accounts on `apply_change`, and routes OAuth token vending per account. Tests: two accounts run independent supervisors/snapshots/sessions, disabling/removing one stops only it, server aggregate reflects accounts; existing manager and inbound suites stay green (boot enabled-query test updated to the two-query account boot shape).
  **Depends on:** U9

- [x] U11: Core A2 naming + hidden legacy aliases + 64/128 budget

  **Does:** extends `crates/fmcp-core/src/grants.rs` (`UpstreamTools`/`ToolSource`/`ExposedTool` carry account_id, account handle and multi-account flag) and implements A2 names: direct `__<server>__<tool>` single-account, `__<server>__<account>__<tool>` multi-account; VMCP `__<vmcp>__<server>__<tool>` plus account segment for multi-account; deterministic truncation + short hash above 64 (hard 128); hidden legacy alias resolution to primary account/first attached server; updates call sites/benches in the same unit and tests for collisions, aliases and budget.

  **Done when:** two servers with the same raw tool in one VMCP produce distinct names and both are callable; two accounts of one server with the same tool produce distinct names; single-account direct names are byte-identical to before; legacy unqualified names resolve as aliases but are absent from `tools/list`; >64 names are deterministic and stable; all grant tests and benches compile.

  **Proof:** `mise exec -- cargo test -p fmcp-core grants && mise exec -- cargo test -p fmcp-mcp inbound && mise exec -- cargo test -p fmcp-server virtual_mcp`

  **Touches:** `crates/fmcp-core/src/grants.rs`, `crates/fmcp-core/benches/visible_tools.rs`, `crates/fmcp-mcp/src/inbound/handler.rs`, `crates/fmcp-server/src/handlers/virtual_mcp.rs`, `crates/fmcp-mcp/benches/{concurrency,inbound_e2e}.rs`

  **Result:** `UpstreamTools`/`ToolSource`/`ExposedTool` now carry account id/handle/primary/multi-account flags; added `direct_exposed_name`/`vmcp_exposed_name` implementing A2 names (single-account direct unchanged, multi-account adds account handle, VMCP always adds server segment plus account when multi), deterministic truncation over 64 chars with sha256-derived `__h<8hex>` suffix under the 128 hard bound, `split_exposed_parts`, and `resolve_legacy_alias` (direct server or first attached VMCP server, primary account). Updated handler/virtual-mcp call sites and benches; grant tests cover multi-account names, distinct VMCP server/account names, budget determinism and aliases.
  **Depends on:** U10

- [x] U12: Inbound handler account-aware visible view and call routing

  **Does:** updates `crates/fmcp-mcp/src/inbound/handler.rs` to build one `UpstreamTools` per granted account (from account records/snapshots/status), filter slug scopes to that server's accounts, resolve canonical names and hidden legacy aliases to `(server_id, account_id, raw tool)`, and open layer-2 sessions per account; updates `mount.rs` scope only if needed for account-bearing grants; adds handler tests for direct/VMCP/alias/ungranted-account cases.

  **Done when:** a key granted only account A lists/calls no tool from account B; a key granted both lists both canonical names and the legacy name calls the primary; a VMCP with `serverA`/`serverB` (same raw tool) serves both; a slug endpoint serves only its server/accounts; existing inbound tests stay green.

  **Proof:** `mise exec -- cargo test -p fmcp-mcp inbound && mise exec -- cargo test -p fmcp-server --test inbound_slug && mise exec -- cargo test -p fmcp-server --test inbound_mount`

  **Touches:** `crates/fmcp-mcp/src/inbound/handler.rs`, `crates/fmcp-mcp/src/inbound/mod.rs`, `crates/fmcp-server/src/handlers/mount.rs`, `crates/fmcp-mcp/tests/manager.rs`, `crates/fmcp-server/tests/inbound_slug.rs`

  **Result:** `ResolvedGrant.account_id` makes key visibility account-aware and `ExposedTool.legacy_aliases` carries hidden direct/VMCP aliases to the primary account/first attached server. Manager exposes `accounts_for_server` and `account_status_stamp`; the inbound view cache fingerprint folds per-account status/tools stamps and builds one `UpstreamTools` per enabled, available account (legacy synthetic account when the backend has no account rows), while slug scopes keep every account of their target server/VMCP. `tools/call` resolves canonical names and hidden aliases to `(server_id, account_id, raw tool)` and opens/reuses layer-2 sessions keyed by account. Tests cover account-isolated grants, both accounts listed with alias routing to primary (verified through session counts), VMCP `echo1`/`echo2` same raw tool, server slug serving only its accounts, and the old VMCP name expectations updated to A2 names; all inbound/slug/mount tests pass.

  **Depends on:** U11

**Checkpoint:** `bash scripts/verify.sh` and `mise exec -- cargo test --workspace` green before U13 starts.

## Phase 3: VMCP rules, virtual-key grants and gateway integration

- [x] U13: VMCP rules per account (store + handlers + preview/view)

  **Does:** updates `VmcpToolRule` and `virtual_mcp_tools` reads/writes to carry `account_id` (server derived from account; legacy rows map primary), accepts `account_id` in VMCP create/update/tools input, validates the account belongs to the VMCP's server, and makes preview/view return per-account cards/counts through the account-aware matcher.

  **Done when:** a VMCP can attach two accounts of one server with separate include/exclude rules; `GET /api/virtual-mcp/{id}/view` returns one card per account and counts agree with `tools_exposed`; unknown/foreign account returns `validation_error`; legacy rules read as primary; route tests green.

  **Proof:** `mise exec -- cargo test -p fmcp-store virtual && mise exec -- cargo test -p fmcp-server --test virtual_mcp_routes`

  **Touches:** `crates/fmcp-store/src/virtual/mod.rs`, `crates/fmcp-store/src/virtual/vmcp.rs`, `crates/fmcp-store/src/virtual/rules.rs`, `crates/fmcp-server/src/handlers/virtual_mcp.rs`, `crates/fmcp-server/tests/virtual_mcp_routes.rs`

  **Result:** `VmcpToolRule` carries `account_id`; the store derives `server_id` from an explicit account, resolves legacy server-only rules to the primary account on write/read, and keeps NULL legacy rows readable as primary. Core `ResolvedVmcpRule.account_id` scopes matcher rules per account. Handlers accept `account_id` or legacy `server_id`, reject unknown/foreign accounts, multi-account servers without an account and duplicate rules; `VmcpView` adds `account_count`; preview returns canonical per-account names with `account_id`/`account_handle`; view returns one card per attached account with account fields and counts agreeing with `tools_exposed` (dashboard breakdown uses the same account-aware path). Tests cover two accounts with separate include/exclude rules, validation failures, legacy primary resolution, store legacy rows and account-scoped matcher rules; store virtual, virtual_mcp_routes, virtual_keys_routes, dashboard_routes and core grants pass.

  **Depends on:** U12

- [x] U14: Virtual-key grants per account (store + handlers + view/rotate)

  **Does:** adds `account_id` to `Grant`/grant input and store reads/writes; validates a multi-account server grant requires an explicit account, a single-account server uses the primary implicitly, a VMCP grant's account belongs to the member server; updates grants summary/detail/view/rotate to carry accounts; keeps legacy rows readable as primary.

  **Done when:** a key granted account A cannot reach account B; a VMCP grant narrows both account and tool; a multi-account server without account returns `400 validation_error`; rotate copies account grants; view shows account names/tools; legacy grants read as primary; route tests green.

  **Proof:** `mise exec -- cargo test -p fmcp-store virtual && mise exec -- cargo test -p fmcp-server --test virtual_keys_routes`

  **Touches:** `crates/fmcp-store/src/virtual/mod.rs`, `crates/fmcp-store/src/virtual/keys.rs`, `crates/fmcp-store/src/virtual/rules.rs`, `crates/fmcp-server/src/handlers/virtual_keys.rs`, `crates/fmcp-server/tests/virtual_keys_routes.rs`

  **Depends on:** U13

  **Result:** `Grant` and `GrantsSummary` carry `account_id`/`account_ids`; store writes resolve explicit accounts and legacy server/scoped-VMCP rows to the primary account, reads fall back to primary for legacy rows while keeping unscoped target-wide VMCP rows `None`, and rotate copies account grants. Handler validation rejects unknown/foreign accounts and multi-account servers or VMCP members without an explicit account (`400 validation_error` with `account_id`), fans legacy target-wide VMCP grants out to member primaries, and keeps single-account implicit primary behavior. `GET /{id}/view` returns one card per target+account with account name/handle and per-account tools. Tests cover account A isolation from B, VMCP account+tool narrowing, validation errors, rotate copy, view account identity/tools, legacy primary reads and store summaries; `fmcp-store virtual` (29) and `virtual_keys_routes` (20) pass, fmt/clippy clean.

- [x] U15: Gateway integration of account rules/grants + alias resolution

  **Does:** makes `union_rules` and the slug scope load account-scoped VMCP rules and key grants; `visible_tools` filters per account; `mount.rs`/handler pass account ids into the view and reject an ungranted account; legacy unqualified names resolve as aliases; tests cover direct server, `/mcp` union, `/mcp/<vmcp>`, `serverA`/`serverB` same tool, and account A vs B.

  **Done when:** `/mcp/<server>` with a key granted account A lists only A's tools; `/mcp/<vmcp>` includes both accounts of a server when VMCP rules and key grants allow both; an ungranted account never appears; legacy VMCP alias still calls the first attached server; all gateway route tests green.

  **Proof:** `mise exec -- cargo test -p fmcp-mcp inbound && mise exec -- cargo test -p fmcp-server --test inbound_slug && mise exec -- cargo test -p fmcp-server --test virtual_keys_routes`

  **Touches:** `crates/fmcp-server/src/handlers/mount.rs`, `crates/fmcp-mcp/src/inbound/handler.rs`, `crates/fmcp-core/src/grants.rs`, `crates/fmcp-server/tests/inbound_slug.rs`

  **Depends on:** U14

  **Result:** `mount.rs` now carries `account_id` from stored grants and VMCP rules into the core scope; the inbound view fingerprint includes rule account ids; `key_grant_visible` evaluates grants per account so an exclude-only grant for account A never exposes sibling B, while legacy unscoped/server-scoped behavior stays intact. Real-router route tests cover `/mcp/<server>` account A vs B, exclude-only isolation, `/mcp/<vmcp>` per-account rules and grants, key grant narrowing both account and tool, both accounts of one server in a VMCP, same raw tool on two servers, legacy direct/VMCP aliases routing to the primary/first attached server, and `/mcp` union; core grants (31), `fmcp-mcp inbound`, `inbound_slug` (7) and `virtual_keys_routes` (20) pass, fmt/clippy clean.

**Checkpoint:** `bash scripts/verify.sh` and `mise exec -- cargo test --workspace` green before U16 starts.

## Phase 4: Account lifecycle and event identity

- [x] U16: Account lifecycle and per-account health/status aggregation

  **Does:** wires account CRUD to supervisor add/update/remove; server update/delete/disconnect cascades accounts; exposes per-account status (`Connected`/`NeedsReauth`/`Unavailable`) in the account view and server aggregate status in server views; one account's failure never marks another account or the server as NeedsReauth; tests manager + account/oauth routes.

  **Done when:** adding an account starts its supervisor; deleting/disabling one account stops only it; account A NeedsReauth leaves account B Connected; server delete removes accounts and OAuth credentials; server list/detail exposes account summary/status; tests green.

  **Proof:** `mise exec -- cargo test -p fmcp-mcp manager && mise exec -- cargo test -p fmcp-server --test mcp_server_accounts_routes && mise exec -- cargo test -p fmcp-server --test oauth_routes`

  **Touches:** `crates/fmcp-server/src/handlers/mcp_servers/accounts.rs`, `crates/fmcp-server/src/handlers/mcp_servers.rs`, `crates/fmcp-server/src/handlers/mcp_servers/oauth.rs`, `crates/fmcp-mcp/src/manager.rs`, `crates/fmcp-server/tests/mcp_server_accounts_routes.rs`

  **Result:** account create/update/delete now notify the supervisor through `apply_account_change` (Added/Updated/Disabled/Removed) with `500 saved_not_applied` mapping; `AccountView.status` uses per-account `status_for_account`, while `ServerView` adds `account_count` and secret-free `accounts: AccountSummary[]` and keeps aggregate status healthy when a sibling needs reauth. Server update keeps mirroring the primary account, server delete/account delete cascade accounts, OAuth rows, grants and VMCP rules, and API-key disconnect clears every account key plus the legacy mirror. OAuth completion notifies the per-account manager path when the account exists and falls back to the legacy path otherwise, preserving `saved_not_applied` on failure. Tests: manager `Added`/missing-account behavior and isolation, live echo route proving account A needs_reauth leaves B connected and server connected, aggregate flips to needs_reauth only when all enabled accounts fail, server update mirror and multi-account disconnect, cascade deletes, per-account OAuth saved_not_applied; proof suites pass (manager 17 unit + integration, accounts routes 8, oauth routes 34), fmt/clippy clean.

  **Depends on:** U15

- [x] U17: Events account identity backend (migration 0019)

  **Does:** adds migration `0019_event_account_identity.sql` with nullable `account_id` and `account_label` snapshot columns on `events`; extends `Event`/`NewEvent`; updates store read/write/filter/facets (`account_id`), inbound handler telemetry stamping for tool-call events, and `GET /api/events` fields/filters; updates existing event tests.

  **Done when:** a gateway row carries account_id + frozen account label; lifecycle rows have nulls; `GET /api/events` exposes account fields and an account filter/facet; 401 and host rejection still write none; existing event tests adapted and green.

  **Proof:** `mise exec -- cargo test -p fmcp-core events && mise exec -- cargo test -p fmcp-store events && mise exec -- cargo test -p fmcp-server --test events_routes`

  **Touches:** `crates/fmcp-store/migrations/0019_event_account_identity.sql`, `crates/fmcp-core/src/events.rs`, `crates/fmcp-store/src/events.rs`, `crates/fmcp-server/src/handlers/events.rs`, `crates/fmcp-mcp/src/inbound/handler.rs`

  **Result:** migration 0019 adds nullable `account_id`/`account_label` columns plus `idx_events_account`; `Event`/`NewEvent` carry both fields, gateway tool-call rows freeze the selected account id and current display label at emit time while lifecycle and rejection rows stay null. Store writes/reads include the new columns; `EventFilter.account_id` narrows items/totals, and `facets.account` returns per-account newest label snapshots with cross-filtered counts. `GET /api/events` accepts `account_id` (empty ignored) and exposes both fields plus the account facet. Inbound handler telemetry resolves the account label at emit time and stamps tool-call success/error rows. Tests cover migration columns/index, core roundtrip, store facet/filter/cross-filter, route fields/filter/facet, live tool-call snapshot surviving account rename, and 401/host rejection writing no rows; proof suites pass (core events 5, store events 12, events routes 14), fmt/clippy clean.

  **Depends on:** U16

**Checkpoint:** `bash scripts/verify.sh` and `mise exec -- cargo test --workspace` green before U18 starts.

## Phase 5: UI

- [x] U18: UI API layer — account views/hooks and account_id grant/rule types

  **Does:** updates `ui/src/api/servers.ts` with `AccountView`, account list/create/update/delete/authorize hooks and server account summary types; updates `ui/src/api/virtual.ts` with `account_id` on `VmcpToolRule`, `VmcpToolInput`, `GrantInput`, `StoredGrant`, `KeyViewTarget` and account option types; updates `servers.test.ts`/`virtual.test.ts` for mapping/omission rules.

  **Done when:** `npm test` passes with the new pure mapping tests (account_id included when present, omitted when single-account implicit); `npm run typecheck` and `typecheck:test` pass; no secret fields appear in any new type.

  **Proof:** `cd ui && npm test && npm run typecheck && npm run typecheck:test`

  **Touches:** `ui/src/api/servers.ts`, `ui/src/api/servers.test.ts`, `ui/src/api/virtual.ts`, `ui/src/api/virtual.test.ts`

  **Depends on:** U17

  **Result:** `servers.ts` now carries `AccountStatus`, `AccountOAuthView`, `AccountSummary`, `AccountView`, `AccountInput`/`AccountCreateInput`, `ServerView.account_count`/`accounts`, `AuthorizeResult.account_id`, `toAccountInput` and the account list/create/update/delete/per-account authorize hooks (all secret-free on read; `handle` never sent). `virtual.ts` adds `account_id` to `VmcpToolRule`/`VmcpToolInput`/`GrantInput`/`StoredGrant`, account identity fields to `KeyViewTarget`, `account_ids` to `GrantSummary`, `account_count`/per-account fields to VMCP views, `AccountOption` and the `toGrantInput`/`toVmcpToolInput` omission helpers. Tests cover trimmed account inputs, auth/env forwarding, `clear_oauth2` only when true, `account_id` included when present and omitted for single-account implicit primary, account identity on view targets and VMCP account rules; API tests (84) and both typechecks pass, typed fixtures updated for the new response fields.

- [x] U19: Servers page accounts UI

  **Does:** adds the Straye `Servers / Accounts`, `Account Create`, `Account Edit` and mobile artboard screens to `ui/src/pages/Servers.tsx` + `ui/src/pages/views/servers/` (accounts dialog/list, add/edit/delete, per-account status, OAuth Authorize/Reauthorize per account), adds the Accounts entry to `RowActionsMenu.tsx`, and updates `servers-page.test.tsx`.

  **Done when:** opening Accounts on a server lists accounts with status and actions; adding/editing/deleting a second account updates the list; no-auth server hides/disables Add account; OAuth account shows Authorize/Reauthorize; 390px layout matches the artboard; component tests pass.

  **Proof:** `cd ui && npm run typecheck && npm run test:components`

  **Touches:** `ui/src/pages/Servers.tsx`, `ui/src/pages/views/servers/RowActionsMenu.tsx`, `ui/src/pages/views/servers/AccountsDialog.tsx`, `ui/src/pages/views/servers/AccountsList.tsx`, `ui/src/pages/servers-page.test.tsx`

  **Depends on:** U18, U16

  **Result:** the Servers row menu now opens `AccountsDialog` (`Accounts` item) and the server row/card meta shows the account count when multi-account. `AccountsList` renders one row/card per account with primary badge, immutable handle, optional email, per-account status (Connected/Needs reauth/Unavailable/Disabled), Edit, Delete (non-primary only) and per-account Authorize/Reauthorize for OAuth servers; the list is a full-height 390px sheet with stacked rows and a 580px desktop dialog. `AccountsDialog` owns list/create/edit modes, required name + optional email, enabled toggle (primary stays enabled while the server is enabled), per-account API key, OAuth client (Client ID/secret, Replace client preserving stored endpoints, Reauthorize), STDIO env editor, delete confirmation, and the `AuthorizeDialog` hand-off with per-account authorize endpoint; no-auth servers hide Add account. Component tests cover listing/status/primary badge/actions, Reauthorize endpoint + dialog, create/edit/delete round-trips and payload omission of untouched auth, no-auth Add hidden, Replace client preserving endpoints, plus responsive panel/row classes; UI tests (84), typechecks and component suite (175) pass.

- [x] U20: Virtual Keys account grant UI

  **Does:** updates `KeyFormDialog.tsx` to show an account checklist per multi-account server and per-account tool rules (sending `account_id`), updates `KeyGrantsViewDialog.tsx` to display account names and per-account rules, passes account options from `VirtualKeys.tsx`, and updates `virtual-keys-form.test.tsx`.

  **Done when:** selecting a multi-account server shows its accounts and Save stays disabled until at least one account is selected; selecting two accounts allows distinct tool rules; View grants shows account names/tools; single-account server still works implicitly; component tests pass.

  **Proof:** `cd ui && npm run typecheck && npm run test:components`

  **Touches:** `ui/src/pages/views/virtual-keys/KeyFormDialog.tsx`, `ui/src/pages/views/virtual-keys/KeyGrantsViewDialog.tsx`, `ui/src/pages/VirtualKeys.tsx`, `ui/src/pages/virtual-keys-form.test.tsx`, `ui/src/pages/views/virtual-keys/VirtualKeysList.tsx`

  **Depends on:** U18, U14

  **Result:** `KeyFormDialog` now renders an account checklist for every selected multi-account server (account name + handle, required selection, Save disabled with `key-form-accounts-error` until at least one account is picked) and per-account include/exclude tool-rule inputs that emit one grant per pattern with `account_id`; blank include+exclude emits an `all` grant for that account, single-account servers keep the implicit account-less grant, and edit reconstructs account grants from the detail response. `KeyGrantsViewDialog` shows each account name/handle and per-account tool reach, with account-scoped testids while legacy targets without account fields keep the original testids. `VirtualKeys.tsx` passes each server's accounts into the form. Tests cover multi-account checklist/required-save, distinct per-account rules, single-account implicit grants, edit reconstruction and the account grants view; the keys-and-mcp smoke drive now resolves the account-scoped View grants testids; UI tests (84), both typechecks and component suite (180) pass.

**Checkpoint:** `bash scripts/verify.sh` and `mise exec -- cargo test --workspace` green before U21 starts.

- [x] U21: Virtual MCP account groups UI

  **Does:** updates `VirtualMcpFormDialog.tsx` to render one group per account (server + account rows, Include/Exclude tool selection) and send `account_id` rules, updates `ToolGroup.tsx` and `VirtualMcpViewDialog.tsx` for per-account cards/counts, passes account options from `VirtualMcp.tsx`, and updates `virtual-mcp-form.test.tsx`.

  **Done when:** a VMCP can attach two accounts of the same server in one dialog; the View dialog shows per-account cards whose counts sum to `tools_exposed`; single-account servers still show one group; component tests pass.

  **Proof:** `cd ui && npm run typecheck && npm run test:components`

  **Touches:** `ui/src/pages/views/virtual-mcp/VirtualMcpFormDialog.tsx`, `ui/src/pages/views/virtual-mcp/ToolGroup.tsx`, `ui/src/pages/views/virtual-mcp/VirtualMcpViewDialog.tsx`, `ui/src/pages/VirtualMcp.tsx`, `ui/src/pages/virtual-mcp-form.test.tsx`

  **Depends on:** U18, U13

  **Result:** `VirtualMcpFormDialog` now models attached account groups (`serverId` + optional explicit `accountId`): the picker offers one option per account of a multi-account server and a single option for single-account servers, rows and `ToolGroup`s use account-scoped testids/labels, each group owns its selection, removing one account keeps its sibling, and payloads send `{ account_id, tool_pattern, mode }` per explicit account while single-account groups keep `{ server_id, tool_pattern, mode }`. Edit prefills per-account groups from stored rules, resolving a legacy rule to the primary account. `VirtualMcp.tsx` passes `server.accounts` into the dialog. `VirtualMcpViewDialog` renders one card per account with account name/title, account-scoped card testids, a `N servers · M accounts` subtitle when multiple accounts are attached, and counts that sum to `tools_exposed`; the virtual-mcp smoke drive accepts account-scoped card ids. Tests cover two accounts of one server with distinct rules, sibling-preserving removal, per-account edit prefill/save, and per-account View cards; UI tests (84), both typechecks and component suite (184) pass.

- [x] U22: Logs/Dashboard account identity and filter UI

  **Does:** extends `ui/src/api/events.ts` with `account_id`/`account_label` fields and account filter; updates `ui/src/pages/Logs.tsx`, `views/logs/LogsList.tsx` and `LogFilterMenu.tsx` to display the account label and filter by account (desktop + 390px), and updates `logs-page.test.tsx`/`logs-filter-menu.test.tsx`.

  **Done when:** gateway rows show account identity next to the source; the account filter narrows rows and its options come from the API facets; rows without an account render as before; mobile rows fit 390px; component tests pass.

  **Proof:** `cd ui && npm test && npm run typecheck && npm run test:components`

  **Touches:** `ui/src/api/events.ts`, `ui/src/api/events.test.ts`, `ui/src/pages/Logs.tsx`, `ui/src/pages/views/logs/LogsList.tsx`, `ui/src/pages/views/logs/LogFilterMenu.tsx`, `ui/src/pages/logs-page.test.tsx`

  **Depends on:** U18, U17

  **Result:** `events.ts` now types `account_id`/`account_label` on rows and `account: AccountFacet[]` on facets, and `eventsPath`/`useEvents` send and key on `account_id`. `Logs.tsx` carries the account axis in filter state and clear-all. `LogsList` adds the fourth `Account` filter menu backed by API facets, a `Server · Account` column showing `/mcp/<slug> · <account label>` (slug-only for rows without an account), account identity next to the mobile source, the account name in the row accessible name and no-match description, and the empty-state copy. `LogFilterMenu` supports the `account` axis. Tests cover `account_id` path encoding, account row rendering (desktop + mobile, with and without account), facet-driven account options/apply/clear, and the four-panel menu; the logs smoke/geometry drives and feature doc were updated for four filters and the 210px account column. UI tests (84), both typechecks and component suite (187) pass.

- [x] U23: Browser drives, feature docs, CHANGELOG and full gate

  **Does:** adds `.verify/features/multi-account.md`; adds `.verify/drive/multi-account.mjs` (or extends existing drives) to drive two accounts on one server, per-account grants, VMCP with both accounts (`serverA`/`serverB` same raw tool), legacy alias call, and 1440×900/390×844 geometry; wires the drive into `.verify/lib/smoke.sh`; updates `CHANGELOG.md`; runs the full gate.

  **Done when:** the smoke drive proves both accounts reachable directly and through a VMCP, ungranted account hidden, legacy alias works, and the new UI artboards match at both breakpoints; `bash scripts/verify.sh` exits 0.

  **Proof:** `bash scripts/verify.sh`

  **Touches:** `.verify/features/multi-account.md`, `.verify/drive/multi-account.mjs`, `.verify/lib/smoke.sh`, `.verify/drive/virtual-keys-geometry.mjs`, `CHANGELOG.md`

  **Depends on:** U19, U20, U21, U22

  **Result:** Added `.verify/drive/multi-account.mjs` and wired it last in `.verify/lib/smoke.sh`, with `.verify/features/multi-account.md`, `.verify/README.md` and a top `CHANGELOG.md` entry. The drive seeds a stdio echo fixture with two API-key accounts, renames/adds accounts through the Servers Accounts UI at 1440 and 390 widths, creates a Work-only virtual key through the UI and proves canonical `__ui-multi__<work>__echo` plus the hidden legacy alias work while Personal and ungranted `other` are hidden/rejected; proves UI VMCP account-scoped rules and VMCP keys expose both accounts through canonical names and Work-only keys hide Personal; checks account labels, the fourth Account filter, apply/clear and 65px mobile Logs rows; cleans up its VMCP/server and keys. Recorded 16 screenshots under `.verify/evidence/multi-account/` (gitignored). Added tracked `.constraintsignore` exceptions for the U22 Logs assertion rewrites with grown assertion counts. `bash scripts/verify.sh` passed (bar-guard, typecheck, lint, workspace tests, all smoke drives, smoke-oauth-redirect).

**Checkpoint:** `bash scripts/verify.sh` green before U24 starts.

## Phase 6: Contract cleanup

- [x] U24: Migration 0020 cleanup — drop legacy columns + full gate

  **Does:** adds `crates/fmcp-store/migrations/0020_multi_account_cleanup.sql` dropping legacy `mcp_servers.auth_config_enc`/`env_enc` (credentials now live on accounts) and the legacy `server_id` columns on `virtual_mcp_tools`, `virtual_key_grants`, `oauth_credentials`; updates the remaining store queries/tests to read accounts/account_id only; records the rollback notes; runs the full gate.

  **Done when:** no production SQL in `fmcp-store` reads the dropped legacy columns; a pre-0018 fixture migrates through 0020 with all accounts/grants/rules/OAuth preserved; the full workspace suite and `bash scripts/verify.sh` pass; `decisions.tsv` records the cleanup decision.

  **Proof:** `mise exec -- cargo test --workspace && bash scripts/verify.sh`

  **Touches:** `crates/fmcp-store/migrations/0020_multi_account_cleanup.sql`, `crates/fmcp-store/src/mcp_servers.rs`, `crates/fmcp-store/src/oauth_credentials.rs`, `crates/fmcp-store/src/virtual/{mod,vmcp}.rs`, `crates/fmcp-store/src/virtual/keys.rs`

  **Depends on:** U23

  **Result:** Added `0020_multi_account_cleanup.sql`, which rebuilds `oauth_credentials` (`account_id` primary key referencing `mcp_server_accounts` with `ON DELETE CASCADE`, drops `server_id`), `virtual_mcp_tools` and `virtual_key_grants` (`account_id NOT NULL`, drops `server_id`, scope unique indexes include `account_id`), then drops `mcp_servers.env_enc` and `mcp_servers.auth_config_enc`; the header records the pre-flight audit (`SELECT COUNT(*) FROM virtual_key_grants WHERE account_id IS NULL` must be zero, and copying every row unfiltered makes any NULL account abort the transaction rather than drop grants) and rollback notes (restore the pre-boot backup, or recreate the legacy columns from primary accounts and run the previous binary). Store production SQL now reads only `mcp_server_accounts`/`account_id` rows: `mcp_servers` joins the primary account, OAuth credentials and VMCP rules/tools/grants are account-scoped, grant reads derive `server_id` from the account, and virtual-key view keeps a constant statement count via one joined grant query. Added the pre-0018 fixture test `migration_0020_preserves_pre_0018_accounts_grants_rules_and_oauth` proving accounts, legacy ciphertext, OAuth, rules and grants survive 0018–0020 with order preserved, updated boot/account/route fixtures for the dropped columns, and appended the cleanup decision to `decisions.tsv`. `mise exec -- cargo test --workspace --no-fail-fast -- --test-threads=1` passed (`WS_STATUS=0`, 48 suites ok), `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings` passed, and `bash scripts/verify.sh` passed.
