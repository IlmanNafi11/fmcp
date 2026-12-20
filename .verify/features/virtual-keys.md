# Virtual keys

## Sub-features
- Create (`POST /api/virtual-keys` {name, expires_at?}) → the only
  response that ever carries the plaintext `fmk_…` token (`Cache-Control:
  no-store`).
- List (`GET /api/virtual-keys`), revoke in place (`DELETE …/:id`,
  record kept for audit).
- Grants editor (`GET/PUT …/:id/grants`): per-server / per-VMCP grants,
  tool patterns, allow/deny.
- Consumption: MCP clients call the mount with `fmk_…` (virtual key →
  visible servers/tools).

## How to get to it (user POV)
- Virtual Keys page (`VirtualKeys.tsx`): "Add" (`virtual-keys-add`) →
  name + optional expiry (`virtual-key-create-name`) → token shown once.

## Driving it with the harness
```bash
source .verify/run/env
curl -H 'Host: fmcp-verify.example.com' -b .verify/run/cookies.txt \
  -H 'Content-Type: application/json' -d '{"name":"verify-key"}' \
  "$BASE/api/virtual-keys"          # 201, {"token":"fmk_…", …}
curl -H 'Host: fmcp-verify.example.com' -b .verify/run/cookies.txt \
  "$BASE/api/virtual-keys"          # listed row "verify-key"
```

The smoke asserts token shape in the create response and the name in the
list (evidence `vk-create.json`, `vk-list.json`).

## Gotchas
- The token is shown exactly once; the harness evidence file is the only
  copy (gitignored, throwaway instance).
- Grant editing is a separate modal (`virtual-key-grants-modal`) and not
  yet driven by the smoke — extend the map before relying on it.
