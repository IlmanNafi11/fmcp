# Server catalog + registration

## Sub-features
- `GET /api/catalog` serves a static list of 8 provider entries (canva,
  notion, linear, trello, github, context7, exa, shadcn). It does **not**
  seed servers into the registry: a fresh install registers zero, and an
  entry exists only once an operator adds it. Each entry carries
  `category` (`code | docs | design | issues | search`), `auth_detail`,
  `endpoint` and `configured` (true when a server or virtual MCP already
  owns the slug, read from the slug registry).
- Catalog install path: the Catalogs dialog (1040px, search over
  name/category/transport/auth, category pills with counts, 4-column
  cards) → **Add** opens the Create server form prefilled with the
  entry's endpoint, transport and auth mode (and `enabled: true`) and
  writes nothing until submit. The admin then edits the URL/auth and
  submits.
- Free-form server creation (`POST /api/mcp-servers`) with transport
  `streamable_http` / `sse` / `stdio`, auth mode `none` / `api_key` /
  `oauth2_client_credentials` / `oauth2_code`; slug is a global
  namespace, `sse` and `messages` are refused (`400`), a duplicate
  across servers and virtual MCPs is `409`.
- Optional per-server icon: `GET /api/mcp-servers/{id}/icon` serves
  the stored SVG/PNG/ICO bytes with an ETag and `sandbox` CSP; the list
  carries `base_url` and `icon_url`, never the icon bytes.
- Connection test (`POST /api/mcp-servers/:id/test`) and supervisor
  status in the list (`connected`, `needs_reauth`, `failed`, …).

## How to get to it (user POV)
- Servers page (`Servers.tsx`): "Catalogs" (`servers-add-from-catalog`,
  mobile `servers-catalogs-mobile`) or "Add server" (`servers-add`,
  mobile `servers-add-mobile`); row actions enable/test/authorize.

## Driving it with the harness
The feature-map browser drive exercises the picker
(`servers-geometry.mjs`: Catalogs dialog, search, prefill, discard
guard), and the redirect-policy smoke drives the free-form creation path
(the catalog canva row points at the real `mcp.canva.com`, which the
harness must not touch):

```bash
source .verify/run/env
curl -H 'Host: fmcp-verify.example.com' -b .verify/run/cookies.txt \
  -d '{"slug":"canva-mock","name":"Canva (mock)","transport":"streamable_http","url":"'"$MOCK"'/mcp","args":[],"auth_mode":"oauth2_code","enabled":true}' \
  "$BASE/api/mcp-servers"
```

Then the list shows the row and, after the OAuth drive, its status flips
`connecting → connected` (mock upstream serves `initialize`/`tools/list`).

## Gotchas
- No boot seeding: a fresh install has zero servers (`GET
  /api/mcp-servers` is `[]`), and the catalog stays a picker. The smoke
  asserts this and creates rows over the API itself.
- A catalog entry's `url` points at the real provider (e.g.
  `mcp.canva.com`); the harness must never touch that network. It uses
  the same user path with a mock boundary: add the entry, then point it
  at the mock.
- Enabling before authorize is what makes completion actually reconnect
  (`apply_change` skips disabled rows).
- `oauth2_code` requires `public_base_url` in the deployment config — the
  harness sets it, and it doubles as the redirect probe's trigger.
- Status flips asynchronously (supervisor backoff); poll like the UI does
  instead of asserting the response of the completion call.
