# Feature: Dashboard

The console home after sign-in, built to
`design-project/docs/design/specs/dashboard.md`: four stat cards fed by
`GET /api/dashboard/summary` (§24) and the Connect panel with one
copyable config block per client. The endpoint is `public_base_url` or
the page origin (ADR-012); there is no Base URL override input.

## Sub-features

- 64px top bar: `Dashboard` title, 240×36 search (hidden below sm
  where the 54px bar carries only title + Add), `Add server` linking to
  `/servers` (36px; 44px and labelled `Add` at 390px).
- Four equal stat cards — Servers (`<healthy> healthy · <degraded>
  degraded`), Virtual MCP (`tools across <n> upstreams`), Virtual Keys
  (`<n> expiring this week`), Requests today (`p95 <ms>ms · <pct>%
  errors`, or `p95 — · 0.00% errors` on an empty day) — values from
  the §24 summary at a 10s poll, no browser arithmetic.
- Empty install: every value `0`, the empty metas, no legacy
  `dashboard-empty` CTA.
- 390px: stat cards in a 2×2 grid, Connect blocks stacked one per row,
  no horizontal scroll.
- Connect panel: 52px header (`Connect`, the endpoint with the scheme
  stripped, `HTTP · bearer auth`), a 14px padded 2×2 grid (14px gaps)
  of four blocks in spec order — Claude Code (`shell`), Cursor
  (`~/.cursor/mcp.json`), VS Code (`.vscode/mcp.json`), Codex
  (`~/.codex/config.toml`) — each a 26px header row (client 13px, path
  mono 11px, a 26px `Copy <client> config` button) over a `pre/code`
  code surface carrying the endpoint and `fmk_<your-virtual-key>`.
- Copy writes the exact displayed string through the shared clipboard
  helper, swaps the label to `Copied` with a check for 1.5s in an 88px
  reserved width, announces `<client> config copied` in a polite live
  region, and reads `Copy failed` (destructive) when the clipboard
  refuses.
- No Base URL override input anywhere on the page; no localStorage /
  sessionStorage access.

## How to get to it (user POV)

Sign in at `/workspace/login` — login lands on `/` (the Dashboard);
side nav "Dashboard" (`layout-nav-home`, `/workspace`).

## Driving it with the harness

`bun .verify/drive/dashboard.mjs` runs right after `drive/auth.mjs` on
the bare install, before anything seeds a server, key or event row:

1. the four cards read `0` with the empty metas (`p95 — · 0.00%
   errors`), no legacy empty CTA, and `GET /api/dashboard/summary`
   equals the §24 zero object;
2. the endpoint is the page origin + `/mcp` (`public_base_url` is unset
   in the harness), `HTTP · bearer auth`, and the four blocks are in
   spec order with the right language, client, path and placeholder
   token;
3. each `Copy` button writes the exact displayed code to the real
   clipboard (CDP clipboard grant), flips the label and announces in
   the live region; the label returns to `Copy` after 1.5s;
4. no input mentions override/base URL;
5. at 390×844 the stats are 2×2, the blocks stack four rows, the bar
   is 54px, the search hides and there is no horizontal scroll.

`bun .verify/drive/logs-dashboard-geometry.mjs` pins the pixels:
64px bar, 240×36 search, 36px Add, 52px Connect header, four equal
cards in one row, 14px 2×2 grid with 14px gaps, 26px block headers and
Copy buttons, `pre/code` surfaces, and the 390px 2×2/stacked layout.

Evidence is under `.verify/evidence/dashboard/` and
`.verify/evidence/logs-dashboard/`.

### Console defects (`.verify/drive/console-defects.mjs`)

Runs last in `smoke.sh`, on the pages the other drives filled. Asserts at
1920×927 that every one of the four config blocks in the Connect panel,
and the Copy control inside each, ends above the panel's bottom edge
(`dashboard-connect` vs `dashboard-config-*`), so the card is never cut
off by a panel that did not grow with its content.

```bash
VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/console-defects.mjs
```

Evidence: `.verify/evidence/console-defects/11-dashboard-1920.png`.

## Gotchas
- The console-defects drive re-checks the Connect panel after
  every page has content; if the panel's `overflow` is set to `hidden`
  instead of growing, the bottom blocks are clipped rather than reported.

- The empty install is the only time every card is zero: the drive must
  run before `api.sh` seeds the echo server (which adds a server row and
  its lifecycle events).
- `public_base_url` is unset in the harness, so the endpoint is the
  ephemeral `127.0.0.1:<port>` origin; the drive composes it from
  `BASE` rather than hardcoding a host.
- Headless Chrome refuses clipboard writes without a CDP
  `Browser.grantPermissions` (`clipboardReadWrite`,
  `clipboardSanitizedWrite`); the Copy assertion checks both the
  clipboard text and the button label.
- The Codex block carries two `#` export comments before the
  `[mcp_servers.fmcp]` table; they are part of the copied text, so a
  template that drops them fails the drive.
- The Copy button deliberately holds a fixed 88px width so `Copy` →
  `Copied` → `Copy failed` never shifts the header row.
