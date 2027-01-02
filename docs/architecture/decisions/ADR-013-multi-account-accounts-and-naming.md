# 13. Model multiple accounts per MCP server with the A2 hybrid tool naming contract

- Status: accepted
- Date: 2027-01-01
- Deciders: @IlmanNafi11 (project owner)
- Related: [constraints.md](../constraints.md) → Multi-account per MCP server pass (2027-01-01), [domain.md](../domain.md) → Accounts, [data.md](../data.md) → Multi-account accounts, grants and OAuth, [contracts.md](../contracts.md) §27–§33, [ADR-007](./ADR-007-vmcp-tool-naming.md) (amended for multi-account)

## Context

One MCP server can hold several credential identities (for example a Canva work account and a Canva personal account), and each account can expose tools with the same raw names. Virtual keys must be grantable per account with per-account tool subsets, and every account must be reachable both directly at `/mcp/<server>` and through a virtual MCP at `/mcp/<vmcp>`. Today a server has one credential blob, a VMCP rule targets a server, a key grant targets a server or VMCP, and VMCP exposed names are `__<vmcp-slug>__<tool>` with first-wins dedupe, so a second account or a second server with the same raw tool silently collides or disappears. ADR-007 kept that naming for the single-account pass; this decision extends it for accounts while keeping single-account callers unchanged. The owner resolved Q1–Q9 in `constraints.md`, including the A2 hybrid naming contract, hidden legacy aliases and the 64/128 character budget.

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| A2 hybrid naming with account segments driven by server state (chosen) | Direct single-account `__<server>__<tool>`; direct multi-account `__<server>__<account>__<tool>`; VMCP `__<vmcp>__<server>__<tool>` plus the account segment for multi-account servers. Account handle is short and immutable. Legacy unqualified names are hidden `tools/call` aliases to the primary account / first attached server. Over 64 characters, deterministic truncation plus short hash; hard limit 128. | Naming/matcher change in `fmcp-core`, inbound routing per account, manager keyed by account, per-account grants and VMCP rules; migration adds accounts and nullable account ids | Existing clients calling a server that gains a second account must rely on the hidden legacy alias or move to the canonical name; adding a second account changes listed names for that server | Yes for schema (expand/contract migrations 0018–0020); names are deterministic from server/account/tool data |
| B: collision-only account segments | Append the account segment only when two sources collide in a tool list | Smaller visible change | Names vary by grant set and attach order, so a key's tools change when another grant or VMCP member changes; unstable for clients and impossible to pin in contracts | Hard once clients cache names |
| C: account selected by a `tools/call` argument | Keep one exposed tool name per raw tool and pass `account_id` as a call parameter | No name change | Clients, MCP schemas and grants cannot address accounts; an ungranted account could be reached by a crafted argument; breaks MCP tool contract | Hard; changes the call protocol |

## Decision

Adopt option A2. An account is a credential record under one `mcp_servers` row (`mcp_server_accounts`) with a required admin-entered display name, a short immutable handle derived from the account id, optional identity metadata, and sealed credential columns. Every server row has exactly one primary account; a no-auth server has only that account. `oauth_credentials` is keyed by `account_id` with AAD `oauth_cred:{account_id}`; legacy rows re-seal to the primary account at boot. `virtual_mcp_tools` and `virtual_key_grants` gain an explicit `account_id` (legacy rows map to the primary account); a multi-account server grant without an account is rejected. Accounts have no public endpoint: `endpoint_slugs` remains the single slug authority, and the account is selected by the canonical exposed tool name.

`fmcp-core::grants` emits the A2 names from one place for both direct and VMCP views; inbound resolution maps a canonical name to `(server_id, account_id, raw tool)`, and maps hidden legacy aliases to the primary account or first attached server without listing them. This amends ADR-007: the VMCP name now always includes the server segment and adds the account segment for multi-account servers, so two servers or two accounts offering the same raw tool are both callable instead of first-wins collapse.

## Consequences

- Easier: every account is reachable directly and through a VMCP; grants and VMCP rules can narrow account and tool independently; single-account direct names and existing clients are unchanged; migration is expand-only until cleanup.
- Harder: manager state, tool snapshots and sessions are keyed by account; every existing server-keyed query and handler has to move to accounts in U10–U15 before migration 0020 drops the legacy columns; tests must pin both canonical names and hidden aliases; adding a second account changes the listed names for that server.
- Forbidden: collision-only or grant-dependent names; an account-selection call argument; per-account endpoints or nested `/mcp/<server>/<account>` paths; a server-wide grant that exposes every account; a callback that writes more than one account; dropping legacy columns before every reader uses accounts.
- Check: `fmcp-core` matcher tests cover single-account byte-identical names, multi-account direct/VMCP names, collisions across servers/accounts, hidden aliases absent from `tools/list`, and deterministic 64/128 truncation; inbound tests cover direct, VMCP, alias and ungranted-account calls; migration tests cover pre-0018 fixtures through 0020.

## Rejected options

- **Collision-only account segments (B)**: names depend on grant set and attach order, so a key's tool list changes when unrelated grants change and cannot be pinned in a contract.
- **Account argument on `tools/call` (C)**: keeps names but moves account selection outside the MCP tool surface, weakens grant enforcement and contradicts Q9.
- **Per-account public endpoints**: adds a second slug authority and breaks the one-registry rule of ADR-003 and the owner's Q8 answer.
- **One shared credential blob per server**: cannot hold independent OAuth tokens or health, and makes one failing account mark the whole server as needing reauthorization (rejected by Q6).
