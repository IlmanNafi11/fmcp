# Feature: Virtual keys & grants

Per-holder credentials (`fmk_…`, shown once) whose grants decide which
servers/VMCPs and tools a key sees.

## Sub-features

- Create a key (name, optional expiry); the token dialog is the only
  place the token appears.
- Grants editor per key: target kind (server / virtual MCP), target,
  all / include / exclude tool modes.
- Revoke (audit trail: revoked keys stay in the table; the menu hides
  Revoke but keeps Grants visible and disabled).
- Status badge: `Active` / `Expired` / `Revoked`.

## How to get to it (user POV)

Side nav "Virtual Keys" (`/workspace/virtual-keys`). Row menu "…"
(`virtual-key-actions-<id>`): Grants, Revoke.

## Driving it with the harness

`bun .verify/drive/keys-and-mcp.mjs`:

1. `virtual-keys-add` → name → `virtual-key-create-submit` → read the
   token from `key-created-token` (asserts the `fmk_` prefix).
2. Row menu → `virtual-key-grants` → pick the `Echo` server in
   `grant-target` → `grants-save` → `virtual-key-grants-saved`.
3. Over `/mcp` with that token: `tools/list` is exactly
   `["__echo__echo"]`; a granted `tools/call` echoes; an ungranted name
   is JSON-RPC `-32601`.
4. Row menu → `virtual-key-revoke` → confirm → badge `Revoked`; the
   token's `initialize` is then 401 `invalid_api_key`.

The redirect-policy smoke also creates a key over the REST API
(`POST /api/virtual-keys`, the endpoint the UI calls) and asserts it is
listed (evidence `vk-create.json`, `vk-list.json`).

## Gotchas

- The grants dialog's save button sits under the fading overlay right
  after opening; always go through `clickTestId` (hit-target wait).
- Key names are unique per run (`drive-key-<timestamp>`) because
  revoked keys stay listed.
- The token is shown once: the drive captures it from the dialog
  before closing it.
- A key with no grants sees no tools: grant before listing.
- `keys-and-mcp.mjs` creates its own key through the UI; the
  redirect-policy smoke additionally checks the REST create/list path
  (`vk-create.json`, `vk-list.json`).
