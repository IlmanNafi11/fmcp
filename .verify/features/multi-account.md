# Feature: Multi-account MCP servers

One MCP server row owns one to N credential identities (**accounts**), each
with its own required display name, immutable server-derived handle, optional
email, sealed API key / OAuth client / stdio environment credentials and
live health. The gateway names tools per account, grants and Virtual MCP
rules target accounts, and Logs show which account served a call. Design:
ADR-013, `docs/architecture/data.md` §Multi-account, contracts §27–31; the
owner-authorized Straye artboards live in `m9703md53gxxkdbjh16zyry5nh8mm0e6`.

## Sub-features

- **Servers → Accounts dialog** (`accounts-dialog`, 580px desktop; full-height
  `100dvh` sheet at 390px): one row/card per account with icon, name, handle,
  optional email, `Primary` badge, per-account status (`Connected`,
  `Connecting`, `Reconnecting`, `Needs reauth`, `Unavailable`, `Disabled`),
  `Edit` and non-primary `Delete`. The footer offers `+ Add account` (hidden
  for `auth_mode: none` with `No-auth servers support a single account.`)
  and `Close`. Row menu action is `server-accounts`; trigger is
  `server-actions-<server id>`.
- **Account Create/Edit form** (`account-form-modal`, 560px desktop; full
  height at 390px): required Name, optional Email, per-account API key or
  OAuth client fields, per-account stdio environment variables, Enabled
  switch, Save/Cancel and Delete for non-primary accounts. Edit keeps stored
  credentials when secret fields are left blank; the primary account stays
  enabled while its server is enabled.
- **Virtual Keys → Create/Edit dialog** (`key-form-modal`, 560px): selecting
  a multi-account server renders the account checklist
  (`key-form-accounts-<serverId>`, rows `key-form-account-row-<accountId>`,
  checkbox `key-form-account-<serverId>-<accountId>`, name + handle + primary
  badge). Save stays disabled with `key-form-accounts-error` (`Select at
  least one account for <server>.`) until one account is picked. Each checked
  account exposes Include/Exclude tool inputs (`key-form-account-include-<id>`,
  `key-form-account-exclude-<id>`); blank both grants all tools of that
  account. One grant row per pattern carries `account_id`; single-account
  servers keep the implicit account-less grant.
- **Virtual Keys → View grants dialog** (`key-view-modal`, 620px): one row
  per target+account with the account name and handle
  (`key-view-account-server-<serverId>-<accountId>`) and per-account tool
  reach (`include echo`, `All tools`, ...).
- **Virtual MCP → Create/Update dialog** (`vmcp-form-modal`, 600px): the
  add-server picker offers one option per account of a multi-account server
  (`vmcp-form-add-account-<accountId>`) and one option for single-account
  servers. Each attached account is its own row (`vmcp-attached-<serverId>-
  <accountId>`) and tool group (`vmcp-tool-group-<serverId>-<accountId>`,
  labelled `<server> · <account>`), with independent selection. Payload rules
  are `{ account_id, tool_pattern, mode }` per explicit account; legacy
  single-account rules keep `server_id`. Removing one account keeps its
  sibling.
- **Virtual MCP → View dialog** (`vmcp-view-modal`, 720×558): one card per
  attached account (`vmcp-view-card-<serverId>-<accountId>`) with the account
  name in the head and its Included chips / Excluded list; counts sum to
  `tools_exposed`. Subtitle adds `· N accounts` only when
  `account_count > server_count`.
- **Gateway naming (A2)**: direct multi-account canonical
  `__<server-slug>__<account-handle>__<tool>`, VMCP canonical
  `__<vmcp-slug>__<server-slug>__<account-handle>__<tool>`; single-account
  direct stays `__<server>__<tool>` and VMCP `__<vmcp>__<server>__<tool>`.
  Hidden legacy aliases `__<server>__<tool>` (primary account) and
  `__<vmcp>__<tool>` (first attached server's primary account) are callable
  when granted but never listed. Names are driven by the server's account
  count, not the key's grant set; an ungranted account or tool is neither
  listed nor callable (`-32601`).
- **Logs**: gateway rows carry the frozen account label beside the source
  (`/mcp/<slug> · <account label>` desktop, `<server> · <account>` mobile,
  `log-row-account`), the row accessible name includes the account, and the
  fourth filter menu (Account) lists Work/Personal options and counts from
  the envelope's `facets.account`, filters via `account_id`, and restores on
  clear.
- **API**: `GET/POST /api/mcp-servers/{id}/accounts`,
  `GET/PUT/DELETE .../accounts/{account_id}`,
  `POST .../accounts/{account_id}/oauth/authorize`; server views carry
  `account_count` and secret-free `accounts`; grant/rule payloads and key
  views carry `account_id` (VMCP target-wide grants over a multi-account
  member are rejected with `validation_error`).

## How to get to it (user POV)

Sign in at `/workspace/login` (fixture admin), then:

- **Servers** (`layout-nav-servers`, `/workspace/servers`) → row `…` menu →
  `Accounts` (`server-accounts`). Inside the dialog: `accounts-add`,
  `account-edit-<id>`, `account-delete-<id>`, `account-form-*`,
  `accounts-close`.
- **Virtual Keys** (`layout-nav-virtual-keys`, `/workspace/virtual-keys`) →
  `New key` (`virtual-keys-add`) → tick a multi-account server → account
  checklist → create; row `…` menu → `View grants`
  (`virtual-key-grants`).
- **Virtual MCP** (`layout-nav-virtual-mcp`, `/workspace/virtual-mcp`) →
  `New virtual MCP` (`vmcps-add`) → add each account → pick tools per group
  → create; row `…` menu → `View` (`vmcp-view`) / `Update`
  (`vmcp-view-update`).
- **Logs** (`layout-nav-logs`, `/workspace/logs`) → `Account` filter
  (`logs-filter-account-trigger`), options
  `logs-filter-option-account-<accountId>`, `Apply`, clear `×`.

## Driving it with the harness

`bun .verify/drive/multi-account.mjs` (env `BASE`, `ECHO_BIN`,
`VERIFY_CHROME`, `VERIFY_PUPPETEER`) runs **last** in `smoke.sh`, after
`console-round2` (whose all-servers-attach loop expects single-account
servers), and cleans up its own server, VMCP and keys before returning.

The drive seeds one stdio echo fixture server `ui-multi` (`Multi Echo`,
`--tools echo,other`) with `auth_mode: api_key` and API key `key-one`; a
no-auth server would reject a second account. It then:

1. **Servers Accounts desktop 1440×900**: opens `server-actions-<id>` →
   `server-accounts`, asserts the primary row/handle/Primary badge, edits
   the primary to `Work` (`work@example.com`) through the 560px form, adds
   `Personal` (`personal@example.com`, API key `key-two`) through the
   Account Create form, waits until both accounts report `Connected` and the
   server reports `connected` with 2 tools, asserts both rows' names,
   handles, emails, statuses, one Primary badge and one Delete button, and
   measures the 580px accounts dialog.
2. **Servers Accounts 390×844**: reopens the sheet, asserts it is 390×844
   with stacked account rows and no horizontal scroll, opens Add account,
   measures the full-height 390×844 form, cancels back to the list and
   closes.
3. **Virtual Keys UI (Work-only grant)**: opens Create, names the key,
   selects 90 days, ticks `ui-multi`, asserts the account checklist reads
   `0 of 2 accounts`, shows `Select at least one account for Multi Echo.`
   and disables Save, selects only `Work`, fills Include `echo`, measures
   the 560px form, submits, copies/closes the Created dialog, and asserts
   `GET /api/virtual-keys/{id}` has exactly one grant with
   `account_id = Work`, `tool_pattern = "echo"`, `mode = "include"`.
4. **Direct MCP**: with that key, `/mcp/ui-multi` `tools/list` is exactly
   `__ui-multi__<workHandle>__echo`; Personal's canonical name, Work's
   ungranted `other` name and legacy `__ui-multi__echo` are absent from the
   list; the Work canonical name and the hidden legacy alias both echo;
   Personal and ungranted `other` calls return JSON-RPC `-32601`.
5. **View grants**: opens the key's `View grants` (620px desktop, 390px
   mobile), asserts the target row shows `Multi Echo`, the account line
   `Work · <handle>`, reach `include echo` and `1 target`; screenshots both
   breakpoints.
6. **Mobile Key Create**: at 390×844 opens New key, ticks `ui-multi`,
   asserts the account checklist renders (0 of 2 accounts) and the dialog
   fits without horizontal scroll, then cancels without creating a key.
7. **Virtual MCP UI (both accounts)**: opens Create, names it `Studio`
   (slug `studio`), attaches `Work` then `Personal` from the per-account
   picker, asserts two attached rows and two 2-tool groups labelled
   `Multi Echo · Work` / `Multi Echo · Personal`, checks `echo` in both
   groups (`2 of 4 selected`), measures the 600px form, submits, and asserts
   the stored rules are two `account_id` echo includes (Work and Personal).
   View shows subtitle `Read-only view · 1 server · 2 accounts · 2 of 4
   tools exposed`, two cards in attach order with `echo` included and
   `other` excluded, and the 720×558 dialog; at 390×844 the View and
   prefilled Update form show the same two account groups without
   horizontal scroll.
8. **VMCP MCP**: creates (via API, because the key form keeps VMCP grants
   target-wide) a both-account VMCP key with explicit account grants Work +
   Personal and a Work-only VMCP key. `/mcp/studio` with the both-account
   key lists exactly `__studio__ui-multi__<workHandle>__echo` and
   `__studio__ui-multi__<personalHandle>__echo`, calls both plus the hidden
   legacy `__studio__echo` alias (primary Work), and rejects
   `__studio__ui-multi__<workHandle>__other` with `-32601`. The Work-only
   key lists only the Work name, rejects Personal's canonical name with
   `-32601`, and calls Work's canonical name and `__studio__echo`.
9. **Logs**: opens `/workspace/logs` and waits for rows carrying both
   `Work` and `Personal` labels, asserts the desktop source lines read
   `/mcp/ui-multi · Work` / `/mcp/ui-multi · Personal` and the accessible
   names carry the account; opens the fourth Account filter, asserts facets
   offer Work and Personal, applies Work, asserts every visible row is Work
   and the count reads `<Work filtered_total> of <total>`, clears and
   asserts the count is restored. At 390×844 asserts visible rows are 65px
   with `Work`/`Personal` account labels, no horizontal scroll, and the
   Account menu still offers the account options.
10. **Cleanup**: deletes the VMCP, the `ui-multi` server, and revokes the
    three keys created by the drive.

Evidence is under `.verify/evidence/multi-account/`:
`01-accounts-dialog-1440.png`, `02-account-form-1440.png`,
`03-accounts-dialog-390.png`, `04-account-form-390.png`,
`05-key-form-accounts-1440.png`, `06-key-view-grants-1440.png`,
`07-key-view-grants-390.png`, `08-key-form-accounts-390.png`,
`09-vmcp-form-accounts-1440.png`, `10-vmcp-view-accounts-1440.png`,
`11-vmcp-view-accounts-390.png`, `12-vmcp-form-accounts-390.png`,
`13-logs-accounts-1440.png`, `14-logs-account-menu-1440.png`,
`15-logs-account-filtered-1440.png`, `16-logs-accounts-390.png`.

## Gotchas

- **Second account needs auth**: the API rejects a second account on an
  `auth_mode: none` server (`no-auth servers support a single account`), so
  the drive seeds the echo fixture with `auth_mode: api_key` and supplies an
  API key per account. The stdio fixture ignores the header but the account
  rows and runtime supervisors still connect per account.
- **Desktop table and mobile card share testids**: the Servers, Virtual
  Keys and Virtual MCP pages render both layouts in the DOM (CSS hides one),
  so `server-actions-<id>`, `virtual-key-actions-<id>` and
  `vmcp-actions-<id>` can match two nodes. The drive's `clickSel` picks the
  visible hit target; a plain `querySelector` at 390px finds the hidden
  desktop copy.
- **Transient `/tools` 404**: the server status flips to `connected` a
  moment before its tool snapshot is published; `waitConnectedAccounts`
  declares the 404s with `errors.expectError` while polling until the
  snapshot is readable, and waits for both account statuses before opening
  the key/VMCP dialogs.
- **Account status polling**: the Accounts dialog refetches every 5 s, so
  after adding `Personal` the drive waits for both status badges to read
  `Connected` (up to 20 s), not just for the API statuses.
- **VMCP UI grants are target-wide**: the Key Create dialog leaves VMCP
  grants target-wide, which the backend rejects when a member server is
  multi-account. The drive therefore creates the VMCP keys over the API with
  explicit `{ target_kind: "vmcp", target_id, account_id, ... }` grants
  while still exercising the UI's per-account server grants and VMCP rules.
- **Logs account label is frozen at call time** and comes from the account
  name at that moment; the drive renames the primary to `Work` before any
  MCP calls. VMCP tool-call events carry the member server's id/slug, so
  their source line can read `/mcp/ui-multi · Personal` even though the
  call entered through `/mcp/studio`.
- **Evidence is git-ignored**: `.verify/evidence/multi-account/` is scratch
  proof; only the drive, feature doc, smoke wiring, README and CHANGELOG are
  committed.
