# Plan: Servers page, Catalogs dialog, server icons, `/mcp/[slug]` endpoint

Design: `docs/architecture/` (ADR-003 slug registry, ADR-004 icons in SQLite; `contracts.md` §6–11, `data.md`, `building-blocks.md`, `diagrams/flow-mcp-endpoint.svg`).
Specs: `design-project/docs/design/specs/servers.md`, `specs/servers-catalog.md`, `components.md` → Create Server Dialog, `assets.md`.
Tasks: `tasks/todo.md`. Previous plan archived at `tasks/archive/2026-12-23-server-page-baseurl/`.

## Approach

Risk-first on the routing invariant (a slug must mean one target), then the screen that depends on it:

```
U1 migration 0013 + slug registry (fmcp-store)          ← risk-first: one namespace, reserved slugs
 └─ U2 scope by target kind + slug middleware (fmcp-core, fmcp-mcp, fmcp-server)
     ├─ U3 icon storage + endpoint (fmcp-store, fmcp-server)
     │   └─ U4 catalog shape + no boot seeding (fmcp-store, fmcp-server)
     │       └─ U5 Servers page per Straye (ui)  ← consumes U2/U3/U4 contracts
     │           └─ U6 Catalogs dialog + Create Server dialog with Icon (ui)
     │               └─ U7 browser proof at 1440×900 and 390×844, CHANGELOG, full gate
```

Order notes:

- **U1** carries the data risk: cross-table uniqueness, reserved words, backfill of existing rows, and the atomic claim inside both repos' transactions. Everything else assumes it.
- **U2** is the contract fix the issue names: `/mcp/{slug}` must serve a server *and* a virtual MCP, with direct-server-grant semantics for a server slug. It ships with route tests for HTTP, SSE and STDIO upstreams before any UI work.
- **U3** and **U4** are independent of each other after U2; both are backend-only and can be verified with `curl`/tests.
- **U5/U6** consume only `contracts.md`: `ServerView.base_url`, `icon_url`, the extended catalog and the existing mutations. They keep every legacy `data-testid` used by `.verify` and `ui/src/pages/*.test.tsx`.
- **U7** proves the visual surface in the bundled Chrome at both breakpoints against the specs, then runs the full gate.

## Risks

| Risk | Mitigation |
|---|---|
| Cross-table slug collision in an existing DB | Backfill registers servers first and only non-colliding VMCPs; the upgrade query lists collisions; `/mcp/{slug}` returns the generic 403 for the unregistered side until renamed (ADR-003 consequences) |
| Removing boot seeding surprises an operator with a previously non-empty table | The table starts empty by design (issue); existing boot-seeded rows remain until the admin deletes them, and the empty state only appears when the list is empty — `data.md` pre-existing data notes |
| SVG icon becomes stored XSS in the console origin | Handler rejects doctype/script/on*/foreignObject/external refs; the endpoint sends `Content-Security-Policy: default-src 'none'; sandbox` + `nosniff`; tests cover both |
| Icon bytes slow the 5 s status poll | `COLUMNS` excludes `icon_bytes`; list returns `icon_url` only; test asserts the list JSON has no base64 |
| Reserved slugs collide with the SSE routes | `endpoint_slugs` CHECK + handler validation reject `sse` and `messages`; test creates both and expects 400 |
| Straye fidelity regressions while rewriting `Servers.tsx` | Keep every `server-*`/`servers-*` test id; browser check against `specs/servers.md` measurements (64px rows, 52px header, 240×36 search, 72px actions column) |
| `ServerForm` is 556 lines and already used by authorize flows | Extract, do not rewrite blind: keep `toServerInput`/`formFromServer` semantics and the blank-secret-omits-`auth` rule; add `icon` as an optional third field of row 1 |

## Out of scope

Dashboard, Virtual MCP page, Virtual Keys page, Logs page UI; Straye/design-project edits; new auth modes in the catalog; moving icons out of SQLite.
