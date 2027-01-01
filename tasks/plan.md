# Plan: Multi-account per MCP server — accounts, per-account grants, VMCP account rules, OAuth and UI

Design: `docs/architecture/constraints.md` → Multi-account per MCP server pass (2027-01-01), owner answers Q1–Q9; Phase 0 completes `domain.md`, `data.md`, `contracts.md`, ADR-013, the flow diagram and the owner-authorized Straye artboards.
Spec: user issue 2027-01-01 (multi account per MCP server, per-account virtual-key grants, account availability directly and through virtual MCPs) + owner answers Q1–Q9 recorded in `constraints.md`.
Tasks: `tasks/todo.md` (one item per unit, criteria and proof in the item body). Previous pass (2026-12-27 code-quality audit, all 50 units checked) archived at `tasks/archive/2026-12-27-code-quality-audit/`.

## Goal

One MCP server can own 1..N accounts for every credential-bearing auth mode (API key, OAuth, stdio env), while a no-auth server stays single-account. Every account is reachable both directly and through a virtual MCP, with canonical exposed names that distinguish servers and accounts, hidden legacy aliases, per-account VMCP rules, per-account virtual-key grants, per-account OAuth credentials/health, and admin UI designed in the Straye FMCP file.

## Decisions inherited from the owner (2027-01-01)

| # | Decision | Effect on units |
|---|---|---|
| Q1 | One server owns 1..N accounts; legacy duplicate server rows (`serverA`/`serverB`) stay separate and are not auto-merged | U7 accounts table; U12/U15 keep both server rows reachable in a VMCP |
| Q2 | Multi-account for API key, OAuth and stdio env; no-auth stays single-account | U7 backfill; U8 validation |
| Q3 | A2 hybrid naming: direct `__<server>__<tool>` single-account, `__<server>__<account>__<tool>` multi-account; VMCP `__<vmcp>__<server>__<tool>` (+ account segment for multi-account); hidden legacy aliases; ≤64 target, hard 128, deterministic truncation+hash | U11 naming core; U12/U15 gateway; U4 diagram |
| Q4 | VMCP rules target accounts (`account_rows`), one group per account | U13 store/handlers; U21 UI |
| Q5 | Key grants per account (`per_account_rows`, including VMCP grants); multi-account server without explicit account rejected; legacy grants migrate to primary account | U14 store/handlers; U20 UI |
| Q6 | OAuth per account: `oauth_credentials` keyed by account_id, per-account client registration, in-place reauthorize with account_id in state, per-account health | U9 store/flow; U16 lifecycle/health |
| Q7 | Straye artboards authorized for Servers accounts, Virtual Keys account grants, Virtual MCP account groups, Logs/Dashboard account identity/filter, 390px | U5/U6 artboards; U19–U22 UI |
| Q8 | Required admin name, short immutable auto handle, optional email/identity; no per-account endpoint | U7 handle; U8 API; U19 UI |
| Q9 | `tools/call` selects the account through the canonical exposed tool name, not a request parameter | U11/U12/U15 |

## Approach

Risk-first on the schema/backfill and OAuth re-seal, then the account-keyed runtime, naming/aliases, per-account grants/rules, and finally UI. Every unit leaves the repository working; expand/contract migrations keep the old server-keyed read path alive until the account-keyed path is green.

```
Phase 0 (design closeout; docs + Straye)
U1 domain + ADR-013
 └─ U2 data.md
     └─ U3 contracts.md
         └─ U4 flow-multi-account.svg
             ├─ U5 Straye artboards: Servers + Virtual MCP (+390px)
             └─ U6 Straye artboards: Virtual Keys + Logs/Dashboard (+390px)
                 └─ [checkpoint: bash scripts/verify.sh]

Phase 1 (account storage + admin API)
U7 migration 0018 expand + AccountsRepo + backfill
 └─ U8 account CRUD API + primary-account auto-create
     └─ U9 OAuth per account (store re-seal + flow state + handlers)
         └─ [checkpoint: bash scripts/verify.sh]

Phase 2 (runtime + naming + gateway)
U10 UpstreamManager per-account runtime (supervisor/status/tools/session keyed by account)
 └─ U11 core A2 naming + hidden legacy aliases + budget
     └─ U12 inbound handler account-aware visible view + call routing
         └─ [checkpoint: bash scripts/verify.sh]

Phase 3 (VMCP rules + key grants + gateway integration)
U13 VMCP rules per account (store + handlers + preview/view)
 └─ U14 virtual-key grants per account (store + handlers + view/rotate)
     └─ U15 gateway integration for account rules/grants + alias resolution
         └─ [checkpoint: bash scripts/verify.sh]

Phase 4 (lifecycle + event identity)
U16 account lifecycle and per-account health/status aggregation
 └─ U17 events account identity backend (migration 0019)
     └─ [checkpoint: bash scripts/verify.sh]

Phase 5 (UI)
U18 UI API layer (accounts, account grants/rules)
 ├─ U19 Servers page accounts UI
 ├─ U20 Virtual Keys account grant UI
 │   └─ [checkpoint: bash scripts/verify.sh]
 ├─ U21 Virtual MCP account groups UI
 └─ U22 Logs/Dashboard account identity/filter UI
     └─ U23 browser drives + feature docs + CHANGELOG
         └─ [checkpoint: bash scripts/verify.sh]

Phase 6 (contract cleanup)
U24 migration 0020 cleanup (drop legacy columns) + full gate
```

Order notes:

- **U7** carries the data risk: migration `0018_multi_account.sql` is expand-only (accounts table + nullable `account_id` columns on `virtual_mcp_tools`, `virtual_key_grants`, `oauth_credentials`; backfill one primary account per server and every existing row to that primary account). The old server-keyed code paths keep reading the legacy columns until U10–U15 switch them; no existing data is dropped.
- **U8** is the first vertical slice a person can use: an admin can list/create/edit/delete accounts on a server. Server create/update mirrors its legacy `auth`/`env` into the primary account so old code and new code agree during the expand phase.
- **U9** is the OAuth risk: `oauth_credentials` moves from `server_id` to `account_id`, AAD changes from `oauth_cred:{server_id}` to `oauth_cred:{account_id}`, and boot re-seals legacy rows to the primary account. Doing this before the manager rewrite makes the token path testable in isolation.
- **U10** makes the supervisor account-keyed (one layer-1 supervisor/status/tool snapshot/layer-2 session per account). Existing server-level methods stay as aggregates over the server's accounts so the old inbound path and server handlers keep compiling until U12/U15 switch them.
- **U11** is pure `fmcp-core` naming/matcher work: A2 names, hidden aliases, length budget/truncation. It updates the existing call sites/bench in the same unit so the tree stays green; single-account direct names are unchanged, so old clients keep working.
- **U12** switches the inbound handler to build one `UpstreamTools` per account and resolve a call to `(server_id, account_id, raw tool)`. Legacy unqualified names resolve to the primary account / first attached server.
- **U13/U14** add `account_id` to VMCP rules and key grants (the columns already exist from U7); U15 makes the gateway use both. Keep the old `server_id` columns readable until U24 cleanup.
- **U16** wires account CRUD to supervisor add/update/remove and exposes per-account health; **U17** records account identity on gateway events for the Logs account cell/filter.
- **U18–U22** build the UI against the owner-authorized Straye artboards (U5/U6), with U18 defining the typed API first. Each screen stays compilable after its unit; U23 proves both breakpoints in the real browser and runs the full gate.
- **U24** is the contract step: after every reader/writer uses accounts, migration `0020_multi_account_cleanup.sql` drops the legacy server credential columns and legacy `server_id` columns on grants/rules/oauth. It lands last so a revert comes out whole.

## Unit index

Sizes: XS 1 file, S 1–2, M 3–5, L 5–8 (only U17/U22 are L by file count; both are one responsibility). Each unit ends in its own commit with its `decisions.tsv` row when a decision is recorded.

| # | Unit | Size | Files | Depends on | Phase |
|---|---|---|---|---|---|
| U1 | Domain model + ADR-013 multi-account accounts/naming | M | 3 | — | 0 |
| U2 | Data design: accounts, grants/rules account_id, OAuth, migrations 0018–0020 | M | 2 | U1 | 0 |
| U3 | Contracts: account CRUD, OAuth per account, VMCP/grant account fields, gateway naming | M | 2 | U2 | 0 |
| U4 | Flow diagram `flow-multi-account.svg` | S | 2 | U3 | 0 |
| U5 | Straye artboards: Servers accounts + Virtual MCP account groups (+390px) | M | 2 | U4 | 0 |
| U6 | Straye artboards: Virtual Keys account grants + Logs/Dashboard account identity/filter (+390px) | M | 2 | U5 | 0 |
| U7 | Migration 0018 expand + `AccountsRepo` + primary-account backfill | M | 4 | U6 | 1 |
| U8 | Account CRUD API + primary-account auto-create | M | 5 | U7 | 1 |
| U9 | OAuth credentials/flow per account + legacy re-seal | M | 5 | U8 | 1 |
| U10 | `UpstreamManager` per-account runtime (supervisor/status/tools/session) | L | 5 | U9 | 2 |
| U11 | Core A2 naming + hidden legacy aliases + 64/128 budget | M | 5 | U10 | 2 |
| U12 | Inbound handler account-aware visible view + call routing | M | 5 | U11 | 2 |
| U13 | VMCP rules per account (store + handlers + preview/view) | M | 5 | U12 | 3 |
| U14 | Virtual-key grants per account (store + handlers + view/rotate) | M | 5 | U13 | 3 |
| U15 | Gateway integration of account rules/grants + alias resolution | M | 4 | U14 | 3 |
| U16 | Account lifecycle and per-account health/status aggregation | M | 5 | U15 | 4 |
| U17 | Events account identity backend (migration 0019) | L | 6 | U16 | 4 |
| U18 | UI API layer: account views/hooks + account_id grant/rule types | S | 4 | U17 | 5 |
| U19 | Servers page accounts UI (list/add/edit/delete, OAuth per account) | M | 5 | U18, U16 | 5 |
| U20 | Virtual Keys account grant UI (account checklist + per-account tool rules) | M | 5 | U18, U14 | 5 |
| U21 | Virtual MCP account groups UI (Create/Update + View) | M | 5 | U18, U13 | 5 |
| U22 | Logs/Dashboard account identity/filter UI | L | 6 | U18, U17 | 5 |
| U23 | Browser drives, feature docs, CHANGELOG, full gate | M | 5 | U19–U22 | 5 |
| U24 | Migration 0020 cleanup + drop legacy columns + full gate | M | 5 | U23 | 6 |

## Risks

| Risk | Mitigation |
|---|---|
| Migration 0018/backfill corrupts existing servers, grants, rules or OAuth rows | Expand-only migration with explicit backfill of one primary account per server; `0018` test opens a pre-0018 fixture with api_key, oauth, stdio and no-auth servers and asserts row counts, primary uniqueness and every legacy row's `account_id`; rollback script documented in `data.md`; old server-keyed queries stay green |
| Legacy OAuth ciphertext cannot be read after AAD changes from `server_id` to `account_id` | U9 boot re-seal decrypts each `v1`/old-context row with the old context and re-encrypts under `oauth_cred:{account_id}` in one `immediate_tx`; a decrypt failure stops boot; test covers a pre-U9 row and asserts the new ciphertext/context |
| Adding a second account changes the first account's exposed tool names and breaks existing clients | U11 A2 contract keeps single-account direct names unchanged; multi-account names are server-state-driven (not key-driven); legacy unqualified names stay hidden `tools/call` aliases to the primary account / first attached server and are never listed in `tools/list`; tests pin both names and aliases |
| VMCP still drops the second server/account on a raw-tool collision | U11/U15 always include the server segment in VMCP names and the account segment for multi-account servers; test with `serverA`/`serverB` same raw tool in one VMCP asserts both names and both callable sources |
| Name length exceeds client limits (OpenAI 64, Claude Code observed 64 incl. prefix, MCP/Anthropic 128) | U11 deterministic truncation + short hash suffix above 64 (hard 128); unit tests for long slugs/tool names; no key-dependent naming |
| One supervisor per account multiplies connections and memory | U10 keeps one pooled HTTP client, spawns per enabled account only, tears down per account; existing health/backoff reused; tests assert account A stays connected when B fails and remove/disable stops only that account |
| Multi-account server with no explicit account in a key grant silently widens access | U14 rejects with `validation_error`; single-account implicit primary only; migration maps legacy grants to primary only; route test asserts account B is unreachable from a key that never named it |
| OAuth callback writes the wrong account or fans out | U9 state carries `account_id`; callback writes only that account; reauthorize updates in place (same id/handle); per-account status; tests cover two concurrent accounts and stale state |
| Old duplicate server rows (`serverA`/`serverB`) are accidentally merged | No migration merges servers; U7 creates one primary account per server row; U15 keeps both reachable in one VMCP via server+account names |
| UI diverges from Straye or misses 390px | U5/U6 add the authorized artboards first; U19–U22 follow the recorded artboard IDs and existing tokens/components; U23 geometry drives at 1440×900 and 390×844 |
| `bun` is missing on the current machine, so `npm run test:components` cannot run | Execution environment prerequisite: install `bun` (the repo's UI component runner) before U19; `npm test`/`typecheck` run under node and are available; record the tool gap if it persists |
| Straye MCP unavailable during U5/U6 | U5/U6 are the first units after design docs; if MCP access fails, stop at the checkpoint and report the blocked UI phase rather than inventing visual tokens |

## Out of scope

Unrelated improvements; auto-merging legacy duplicate server rows; per-account public endpoints or nested `/mcp/<server>/<account>` paths; storing plaintext virtual keys; new databases/caches; changing `/mcp` or `/mcp/<slug>` shapes or the single `endpoint_slugs` registry; `rmcp` outside `fmcp-mcp`; editing Straye files other than the owner-authorized multi-account artboards in `m9703md53gxxkdbjh16zyry5nh8mm0e6`; implementation before the Phase 0 design closeout.

## Open questions

None blocking. Assumptions (marked): migration numbers `0018_multi_account.sql`, `0019_event_account_identity.sql`, `0020_multi_account_cleanup.sql` follow the current last migration `0017`; the account handle is a short immutable token derived from the account id (unique per server), never edited; the legacy target-wide VMCP grant is fanned out to the primary account of every member server during migration (owner Q5 `primary_only`); the Straye artboard names in U5/U6 are the agreed names for the owner-authorized screens; `bun` is installed in the implementation environment for component proofs.
