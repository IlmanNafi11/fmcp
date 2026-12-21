# OAuth credential lifecycle: disconnect and re-authorize

## Problem

Once an upstream MCP server is connected with OAuth (or an API key), the admin
has no way to detach or replace that credential. The only route is deleting the
server, which also destroys its Virtual MCP rules and key grants. The admin
cannot switch to another account, even though the stored token may belong to an
account they no longer control.

What exists today (verified in this worktree):

- `OAuthFlow::clear` (`crates/fmcp-mcp/src/auth.rs:1314`) and
  `OAuthCredentialRepo::clear` (`crates/fmcp-store/src/oauth_credentials.rs:102`)
  are implemented for a "revoke/logout path" but have no caller.
- `ServerInput.clear_oauth2` clears only the OAuth *client* block in
  `auth_config`; the token row is deliberately untouched
  (`crates/fmcp-server/src/handlers/mcp_servers.rs:510`).
- The Authorize action is rendered only when status is `needs_reauth`
  (`ui/src/pages/Servers.tsx`).
- The authorize URL is built without `prompt` (`crates/fmcp-mcp/src/auth.rs:1092`),
  so the IdP may silently reuse the existing browser session.

## Direction

Add an explicit "Disconnect account" action for a connected server that
quiesces the supervisor, drops any pending authorization flow, deletes the
stored token (and the stored API key when that is the auth mode), then
reconnects so the server parks in `needs_reauth`. Make Authorize available for
every `oauth2_code` server, not only failed ones, and add
`prompt=select_account` to the authorize URL so the next sign-in can choose a
different account.

## Key assumptions

| Assumption | How it gets checked | When |
|---|---|---|
| A quiesced supervisor cannot write a token after the clear (in-flight refresh or a late callback) | Test: block a refresh in the credential backend, disconnect, release it, assert the row stays empty | Before UI work |
| `prompt=select_account` is honored by the providers the catalog targets (GitHub, Notion, Linear, Trello, ...) | Mock IdP test asserts the parameter; manual sign-in against one real provider | Authorize task |
| Reconnecting without credentials lands in `needs_reauth` (OAuth) rather than a reconnect loop | Test: after disconnect, status is `NeedsReauth` and backoff attempts stop | Before UI work |
| Clearing an API key keeps the record editable and re-keyable | Test: disconnect an `api_key` server, PUT a new key, status recovers | API task |
| Admins understand that local deletion does not revoke the token at the provider | UI copy in the confirm dialog; documented in the manual checklist | UI task |

## MVP scope

- `POST /api/mcp-servers/{id}/disconnect` (admin session): quiesce, invalidate
  pending flow, clear token row, clear `api_key` value for `api_key` mode,
  reconnect. Returns the updated `ServerView`.
- Manager support to stop a supervisor and await its exit (bounded) before the
  credential write, so a refresh cannot resurrect the token.
- Pending-flow invalidation by server id (the registry is keyed by server id and
  currently exposes no removal).
- `prompt=select_account` on the authorize URL.
- UI: "Disconnect account" row action with a destructive confirmation for
  servers that have a credential; Authorize shown for every `oauth2_code`
  server. Invalidate the server list after both actions.
- Tests: server routes for each auth mode, the refresh race, the late-callback
  case, and the authorize URL parameter. Coverage of changed lines stays at or
  above the repo floor.

## Not doing

- Revoking the token at the provider (RFC 7009). Costs a metadata-dependent
  path and a mock IdP extension; local deletion is enough for account switching
  because the next sign-in overwrites the token. Revisit if tokens in the wild
  after disconnect become a real concern.
- Per-user upstream identity. V1 keeps one credential per server owned by
  admins (`SPEC.md` decision 7); this change does not alter that model.
- Audit events for credential removal. Cheap to add later through `EventsRepo`;
  not needed to make switching accounts work.
- Clearing the DCR-issued OAuth client on disconnect. Keeping it makes the next
  authorize reuse the same client; the existing "Clear OAuth client" button in
  the edit form still covers the rare case where a fresh registration is
  wanted.
- Expanding `clear_oauth2` on PUT to delete tokens. Mixing configuration edits
  with credential deletion is surprising and the token row is outside the
  `auth_config` CAS; an explicit endpoint is safer.
