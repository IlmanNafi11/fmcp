# Feature: Logs

The supervisor event log page backed by `GET /api/events`: the
lifecycle messages (connected, reconnecting, needs reauth, config
error, tools refreshed, connection lost) for every upstream server,
newest first.

## Sub-features

- Table: Time, Level badge (`info` / `warn` / `error`), Server name
  (falls back to the raw server id for deleted servers, `—` for global
  events), Message plus optional detail.
- Filters: server (`All servers` or one registry entry) and level
  (`All levels`, `info`, `warn`, `error`) — both request query params
  (`server_id`, `level`); the UI maps its `__all__` Radix sentinel to an
  omitted param.
- Auto-refresh every 10 s (`useEvents` `refetchInterval`); an empty
  filter result shows the `No events` empty state.
- API contract (`crates/fmcp-server/src/handlers/events.rs`): `limit`
  default 100, capped at 1000 (`400 invalid_limit` for 0/non-numeric),
  `level` must be one of `info`/`warn`/`error` (`400 invalid_level`
  otherwise — a sent `level=ALL` is rejected, so the page omits it).
- Retention: newest 10 000 rows (`MAX_EVENTS`), pruned at boot and every
  1000 appends.

## How to get to it (user POV)

Sign in at `/workspace/login`, side nav "Logs" (`layout-nav-logs`,
`/workspace/logs`).

## Driving it with the harness

`bun .verify/drive/logs.mjs` (env `BASE`, `VERIFY_CHROME`,
`VERIFY_PUPPETEER`), after `smoke.sh` seeded and connected the echo
server:

1. `layout-nav-logs` → the page renders either `logs-table` or
   `logs-empty` once `logs-loading` is gone; the seeded echo server has
   a `connected` event so the table is present.
2. `logs-filter-server` → `Echo` narrows the rows to the `Echo` server
   only; `All servers` restores the full row count.
3. `logs-filter-level` → `warn` leaves only `log-row-level` = `warn`
   rows.
4. `GET /api/events` shape: `level=ALL` is `400 invalid_level` (the
   page must omit the param instead of sending the sentinel) and
   `level=warn` returns warn rows only.

Evidence is under `.verify/evidence/logs/`.

## Gotchas

- Events are emitted by the supervisor on real state transitions
  (`crates/fmcp-mcp/src/manager.rs`): a freshly seeded, connected echo
  server logs `connected` with detail `N tools`. If that row is missing,
  the server did not finish connecting before the drive — wait for the
  table rather than asserting immediately.
- Radix Select cannot hold an empty-string item value; the page uses
  `__all__` and maps it back to an omitted query param. Sending the
  sentinel to the API is a 400 (`invalid_level`), never a filtered list.
- The page polls every 10 s, so a filter change re-fetches with the new
  query key; wait for the row levels/counts to settle, not a fixed sleep.
- Deleted servers keep their events under the raw id; the drive expects
  registry names from the seeded rows.
