# Feature map

The maintained source of truth for what the harness verifies. One file
per user-facing feature; each names its sub-features, how a user
reaches it, how the harness drives it, and the gotchas that make the
drive fragile or currently incomplete.

A proof that drives one convenient entry point is incomplete when a
feature lists other entry points: extend the drive rather than
narrowing the map.

## The map

| Feature | Surface | Drive | File |
|---|---|---|---|
| Servers | UI + REST + geometry/dialogs | `drive/servers.mjs`, `drive/servers-geometry.mjs` | [servers.md](servers.md) |
| Virtual MCP | UI + REST + geometry/dialogs | `drive/virtual-mcp.mjs`, `drive/virtual-mcp-geometry.mjs` | [virtual-mcp.md](virtual-mcp.md) |
| Virtual keys & grants | UI + REST + geometry/dialogs | `drive/keys-and-mcp.mjs`, `drive/virtual-keys-geometry.mjs` | [virtual-keys.md](virtual-keys.md) |
| Dashboard | UI + REST | `drive/dashboard.mjs`, `drive/logs-dashboard-geometry.mjs` | [dashboard.md](dashboard.md) |
| Logs | UI + REST + geometry | `drive/logs.mjs`, `drive/logs-dashboard-geometry.mjs` | [logs.md](logs.md) |
| MCP inbound endpoint | MCP protocol | `drive/api.sh` | [mcp-inbound.md](mcp-inbound.md) |
| CLI and STDIO bridge | CLI + protocol | `drive/api.sh` | [cli-and-bridge.md](cli-and-bridge.md) |
| Admin auth (login, Google, reset) | UI + REST | `drive/auth.mjs` | [admin-auth.md](admin-auth.md) |
| Console defects (cross-page, 1920×927) | UI | `drive/console-defects.mjs` | [dashboard.md](dashboard.md), [servers.md](servers.md), [virtual-mcp.md](virtual-mcp.md), [virtual-keys.md](virtual-keys.md), [admin-auth.md](admin-auth.md) |
| Console round 2 (50-tool dialog, picker state) | UI | `drive/console-round2.mjs` | [servers.md](servers.md), [virtual-mcp.md](virtual-mcp.md) |

Driven by the redirect-policy smoke (`.verify/helpers/smoke.sh`, see
[../README.md](../README.md)) rather than a drive here:

- [server-catalog.md](server-catalog.md) — catalog picker + server registration
- [oauth-authorization.md](oauth-authorization.md) — OAuth2 code flow with redirect-policy fallback
- [admin-ui.md](admin-ui.md) — the embedded React admin UI (SPA)

Not yet mapped (candidates, each needs its own drive first): OAuth
authorize/disconnect for `oauth2_code` against a real provider. The
catalog picker, its search and prefill and the no-write discard guard
are driven by `drive/servers-geometry.mjs`; onboarding a real provider
still needs credentials.

Adding a feature: create `<feature>.md` from the sections below, add a
row here and in `.verify/README.md`'s Drive table, and make sure a drive
actually exercises it.
