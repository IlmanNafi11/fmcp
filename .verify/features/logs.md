# Feature: Logs

The console's event log, one UTC day per view: gateway request
telemetry (§25) plus supervisor lifecycle rows, rendered to
`design-project/docs/design/specs/logs.md`. The API contract is
`docs/architecture/contracts.md` §23 (envelope) and ADR-011 (gateway
telemetry).

## Sub-features

- 64px top bar: title, `<filtered> of <total>` count (the §23 envelope
  numbers; `<shown> of <filtered>` while searching), 240×36 search,
  `Live` toggle (`Paused` + grey pulse off).
- 52px panel header: `All events`, a count badge, and four filter
  inputs (Level, Server, Account, Virtual key) rendered from one
  `LogFilterMenu` component, one axis each.
- 5-column desktop table (Time 88, Level 76, Server · Account 210,
  Message flex, Virtual key 150; 48px rows): `HH:MM:SS` local time,
  level badge (20px dot + uppercase word, word hidden below 640px),
  server name + `/mcp/<slug> · <account label>` (`Union`/`Gateway`
  fallbacks; rows without an account keep the slug-only line), one-line
  message with the cause after `: ` highlighted in the level colour,
  masked key (`fmk_` + 12 bullets + last 4; `—` for lifecycle rows;
  below `lg` the desktop cell shows only `…` + last 4).
- Filter menus (224px): options and counts from the §23 facets (never
  constants, zero-count options stay), 30px option rows with tick on
  the drafted choice, footer `Reset` (one axis to All, closes without
  refetching) + `Apply` (closes, sets the axis, refetches); focus
  trapped, Escape returns focus to the input.
- Empty state (`No events yet`, body naming the five columns plus the
  account, `Logs are kept for 30 days, then dropped.`) with the four
  inputs still present; no table head when empty.
- No-match state (`No events match these filters`, body repeating the
  active filters and the day total) with `Clear filters` primary and
  `Search messages instead` ghost.
- Paused tail: `N new` chip above the table, polite `N new events`
  region; the list never moves under the reader.
- 390px: 54px top bar, 44px filter inputs, 65px two-line rows (time +
  badge + source · account + mask on line one, message on line two), no
  horizontal scroll.
- API: `GET /api/events` day envelope; `limit` default 100 clamped to
  1000, `level`/`source`/`account_id`/`virtual_key_id` filters, optional `day`,
  legacy `server_id` alias; the documented `400` codes
  (`invalid_level`, `invalid_limit`, `invalid_day`, `invalid_source`,
  `invalid_filter`). Retention: 30 days, pruned at boot and every 1000
  appends.

## How to get to it (user POV)

Sign in at `/workspace/login`, side nav "Logs" (`layout-nav-logs`,
`/workspace/logs`).

## Driving it with the harness

`bun .verify/drive/logs.mjs` runs twice in `smoke.sh`:

- **`LOGS_EMPTY=1`** right after `drive/dashboard.mjs`, on the bare
  install before any server exists: asserts the empty state copy, the
  four inputs (`Level`, `Server`, `Account`, `Virtual key`), `0 of 0`,
  and no table head.
- **populated** (no flag) after `virtual-keys-geometry`: creates its
  own key granted to the seeded Echo server and drives real MCP
  requests through `/mcp` (initialize + tools/list → debug rows,
  tools/call → one info row, an unknown slug → one warn 403 row), then:
  1. the 5-column table renders with badge words, the `tools/call …
     completed` row, a masked key cell and the token nowhere in the
     DOM;
  2. the Level menu lists four options whose counts sum to the day
     total; `Apply` narrows to INFO only and the count reads
     `<facet> of <total>`; the clear `×` restores;
  3. Server=Echo + a level Echo never emits → the no-match state with
     both filters and the total in the body; `Clear filters` restores
     the table;
  4. client-side search narrows within the level filter (`<shown> of
     <filtered>`);
  5. §23 rejects `level=ALL` / bad day / bad source / `limit=0` with
     the documented codes;
  6. at 390×844 the two-line rows are 65px with the 20px badge and no
     horizontal scroll.

`bun .verify/drive/logs-dashboard-geometry.mjs` (after the populated
logs drive) asserts the spec pixels: 64px bar, 240×36 search, 52px
panel header, 40px head, 48px rows, columns 88/76/210/flex/150 with
row cells within 1px of their head, 224px panels on all four axes
inside the header, 30px options, 65px mobile rows, 54px mobile bar.

Evidence is under `.verify/evidence/logs/` and
`.verify/evidence/logs-dashboard/`.

## Gotchas

- The empty-state drive must run before `api.sh` seeds the echo
  server: a connected upstream writes a lifecycle `connected` row, and
  events are never deleted, so the zero-row proof is only possible on
  a fresh install.
- Gateway rows are written by a bounded async queue (§25), so the row
  appears a moment after the MCP response; the drive waits for the row
  instead of sleeping.
- The badge word is uppercase in the DOM (`INFO`) and the accessible
  name uses the title-case word (`Info`); match `textContent` for the
  rendered word.
- Radix-free filter inputs are `role="combobox"`; options commit only
  on `Apply` (or a double-click), so a drive that clicks an option and
  expects a refetch must click Apply too.
- Keys are revoked, never deleted: the drive's key stays active so the
  geometry run sees a stable mask, and the audit trail keeps every
  row even after a key is revoked.
- The level badge word hides below 640px; at 390px only the dot and
  `aria-label` carry the level — measure `aria-label`, not text.
