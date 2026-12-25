# 12. Keep `public_base_url` as the sole deployment origin and remove the UI base URL override

- Status: accepted
- Date: 2026-12-25
- Deciders: @IlmanNafi11 (project owner)
- Related: [contracts.md](../contracts.md) §26; Straye `specs/dashboard.md`; `ui/src/lib/connect.ts`, `ui/src/pages/views/ConnectGuide.tsx`, `ui/src/pages/Servers.tsx`, `ui/src/pages/VirtualMcp.tsx`, `ui/src/pages/views/ServerForm.tsx`

## Context

The issue states that the system currently offers a base URL override input and must not support overriding the base URL. Today `ConnectGuide.tsx` renders a `Base URL override` input (`connect-base-input`), `resolveBaseUrl(me, override, origin)` prefers that override over `public_base_url` from `/api/me` and the page origin, and `Servers.tsx`, `VirtualMcp.tsx` and `ServerForm.tsx` all pass `""` as the override. The Straye Dashboard spec's Connect panel has an endpoint in its header and four config blocks with Copy buttons — no override input. The owner answered `base_url: ui_override_only`: remove the override input and parameter across the UI while keeping `public_base_url` as the single deployment origin, with the page origin as fallback.

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| Remove the UI override, keep `public_base_url` config as sole authority (chosen) | Delete the input and the `override` parameter; `resolveBaseUrl(me, origin)` returns `public_base_url` trimmed or the page origin; every snippet/endpoint uses it | Small UI + test change; call sites updated | Behind a proxy the page origin may differ from the public origin only if `public_base_url` is unset (same behavior as today's fallback) | Yes (re-add the input) |
| Derive the origin from the request `Host` and drop `public_base_url` | Server computes the origin per request from headers | Config removal, proxy trust questions | Host-header spoofing risk; breaks deployments using an external origin; contradicts owner answer | No (config removed) |
| Keep the override behind an "advanced" control | Hide the input by default | Least UI change | Still supports overriding the base URL, which the issue forbids; snippets can advertise a wrong origin | Yes |

## Decision

`public_base_url` from `GET /api/me` is the only configurable origin; when it is absent or blank the SPA uses `window.location.origin`. `resolveBaseUrl` becomes `resolveBaseUrl(me, origin)` with no override input, and `ConnectGuide.tsx` is retired in favour of the Dashboard `ConnectPanel` with four config blocks (`Claude Code`, `Cursor`, `VS Code`, `Codex`) whose templates carry only `fmk_<your-virtual-key>` and whose 26px Copy buttons copy the exact displayed string. Servers, Virtual MCP and OAuth callback previews call the two-argument helper; no query parameter, localStorage key or env value in the browser can substitute an origin.

## Consequences

- Easier: one origin authority for snippets, endpoint cells and OAuth callback previews; the Connect panel matches the Straye block anatomy; an operator cannot accidentally hand a client a wrong base URL from the UI.
- Harder: callers and tests that passed an override string must be updated in the same change (`Servers.tsx`, `VirtualMcp.tsx`, `ServerForm.tsx`, connect/guide tests, `.verify` drives); previewing a different public origin from the browser now requires changing `public_base_url` server-side.
- Forbidden: a `Base URL override` input, a `connect-base-input` test id, an `override` argument on `resolveBaseUrl`, a query/localStorage override, or a snippet that copies a real token.
- Check: `grep -rn "connect-base-input\|Base URL override" ui/src` returns no live hit and `resolveBaseUrl` has two parameters at every call site; UI tests assert no override input and both `public_base_url` set/unset base resolution; `plan.md` lists the proof command.

## Rejected options

- **Host-derived origin without `public_base_url`**: risky behind proxies and contradicts the owner's choice to keep the config authority.
- **Advanced override toggle**: still supports the override the issue asks to remove.
