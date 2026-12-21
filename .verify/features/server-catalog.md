# Server catalog + registration

## Sub-features
- Boot seeds a static catalog of 8 providers (canva, notion, linear,
  trello, github, context7, exa, shadcn), all disabled
  (`GET /api/catalog`).
- Catalog install path: admin picks a catalog entry (the row exists in
  `mcp_servers`, disabled) and edits URL/auth/enabled (`PUT
  /api/mcp-servers/:id`).
- Free-form server creation (`POST /api/mcp-servers`) with transport
  `streamable_http` / `sse` / `stdio`, auth mode `none` / `api_key` /
  `oauth2_client_credentials` / `oauth2_code`.
- Connection test (`POST /api/mcp-servers/:id/test`) and supervisor
  status in the list (`connected`, `needs_reauth`, `failed`, …).

## How to get to it (user POV)
- Servers page (`Servers.tsx`): "Add from catalog" (`servers-add-from-catalog`)
  or "Add server" (`servers-add`); row actions enable/test/authorize.

## Driving it with the harness
The smoke drives the free-form creation path (the catalog canva row points
at the real `mcp.canva.com`, which the harness must not touch):

```bash
source .verify/run/env
curl -H 'Host: fmcp-verify.example.com' -b .verify/run/cookies.txt \
  -d '{"slug":"canva-mock","name":"Canva (mock)","transport":"streamable_http","url":"'"$MOCK"'/mcp","args":[],"auth_mode":"oauth2_code","enabled":true}' \
  "$BASE/api/mcp-servers"
```

Then the list shows the row and, after the OAuth drive, its status flips
`connecting → connected` (mock upstream serves `initialize`/`tools/list`).

## Gotchas
- Catalog rows are seeded **disabled**; enabling before authorize is what
  makes completion actually reconnect (`apply_change` skips disabled rows).
- `oauth2_code` requires `public_base_url` in the deployment config — the
  harness sets it, and it doubles as the redirect probe's trigger.
- Status flips asynchronously (supervisor backoff); poll like the UI does
  instead of asserting the response of the completion call.
