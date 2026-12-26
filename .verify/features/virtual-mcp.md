# Feature: Virtual MCP

The aggregation screen backed by `/api/virtual-mcp`: a gateway endpoint
`<base>/mcp/<slug>` that composes several upstream servers with a chosen
subset of their tools, plus its read-only View dialog and the
Disable/Enable lifecycle.

## Sub-features

- Empty state (`No virtual MCPs yet`) with the create action; the table
  head is absent.
- List: five columns (Name, Endpoint, Tools, Status, Actions); Tools reads
  `<exposed> of <total>` and is empty when disabled; Status is dot +
  `Enabled`/`Disabled`; Endpoint prints the gateway `/mcp/<slug>` with a
  copy button.
- 390px cards: status merged into the head, meta reads
  `<n> servers · <exposed> of <total> tools` when enabled (a disabled
  card shows only the server count), URL row shortened.
- Search over name, slug and description, with a no-match state.
- Row actions menu: Update, View, Disable/Enable (partial
  `PUT {"enabled": bool}` that patches the cached row from the response —
  no reload, no list refetch), one rule, Delete.
- Create/Update dialog: 600px, Name + derived Slug + `/mcp/<slug>` line,
  Description counter, attached server rows + add picker, one tool group
  per server with filter, tri-state select-all over the whole group and
  collapsed rows, summary `<exposed> of <total> selected`, footer Enable
  switch. Nothing checked in a group, or every known tool checked,
  submits one `{tool_pattern:"*", mode:"include"}` rule; otherwise one
  include rule per selected name. `409 slug_taken` renders under Slug.
- View dialog: 720×558 read-only, driven only by
  `GET /api/virtual-mcp/{id}/view`; one card per attached server in attach
  order with Included chips and the 196px Excluded list; an unavailable
  server keeps its card with the retry line; Update opens the prefilled
  form; scrim click closes.
- Delete confirmation naming the endpoint.

## How to get to it (user POV)

Sign in at `/workspace/login`, side nav "Virtual MCP"
(`layout-nav-virtual-mcp`, `/workspace/virtual-mcp`). Row menu is
`vmcp-actions-<id>` (accessible name "Actions for <name>").

## Driving it with the harness

`bun .verify/drive/virtual-mcp.mjs` (env `BASE`, `ECHO_BIN`,
`VERIFY_CHROME`, `VERIFY_PUPPETEER`), after `smoke.sh` seeded the echo
server. The drive creates two STDIO servers backed by the echo fixture
binary in `--tools` mode (`ui-books` with 5 tools, `ui-notes` with 3),
then:

1. Empty state renders with no table (`vmcps-empty`).
2. `vmcps-empty-add` → Name `Design and docs`, attach both servers,
   Books select-all then `Show more` and uncheck `gamma`/`delta`/`epsilon`
   leaving `alpha`+`beta`, summary `5 of 8 selected` → submit → row Tools
   cell reads `5 of 8`.
3. Row menu → `vmcp-toggle-enabled` sends `{"enabled":false}`; the row
   shows `Disabled` and an empty Tools cell while a `window` marker proves
   no reload happened; toggling again restores `5 of 8`.
4. Row menu → `vmcp-view` issues only the `/view` GET: subtitle
   `Read-only view · 2 servers · 5 of 8 tools exposed`, Books card `2
   included` / `3 excluded` with chips `alpha,beta` and rows sorted by
   name `delta,epsilon,gamma`, Notes card all included and no Excluded column;
   a scrim click closes the dialog.
5. `vmcp-view-update` opens the prefilled Update form (name, slug, two
   attached rows, `5 of 8 selected`), rename → `Save changes` → row
   renamed with tools unchanged.
6. `vmcp-delete` confirms with the endpoint URL in the copy → row removed
   → empty state returns.

`bun .verify/drive/virtual-mcp-geometry.mjs` asserts the spec numbers in
pixels at 1440×900 and 390×844: 64px top bar, 52px panel header, 240×36
search, 40px head, 64px row, 140/190/72 columns, 212px menu with four
items and one separator, 720×558 View dialog with 24px insets and the
16/16/12px rhythm plus pinned footer, 600px Update dialog inside 900px
with 24px insets, the scrim not dismissing the form, the 390px bar/card
(54px / 101px) and no horizontal scroll. Evidence is under
`.verify/evidence/virtual-mcp/`.

### Console defects (`.verify/drive/console-defects.mjs`)

Runs last in `smoke.sh`. At 1920×927 it asserts the two Virtual MCP
findings from the console review:

1. `vmcp-row-icon` draws the layered-nodes tile on every row: an `<svg>`
   with exactly two `<rect>` children, and no letter monogram `<span>` and
   no `<img>` — an upstream-derived monogram used to appear instead.
2. `vmcp-form-add-server` is the shared Select (not a native `<select>`)
   and picking a server attaches it: `vmcp-form-servers` appears after the
   selection.

```bash
VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… ECHO_BIN=… bun .verify/drive/console-defects.mjs
```

Evidence: `.verify/evidence/console-defects/14-vmcp-form.png`.

Gotchas: the picker offers only servers whose status is `connected`, so
the drive registers its own `pickable-echo` and waits for the row to say
`connected` before opening the dialog. After a picker selection the
Select's presence layer is still dismissing; the drive waits for
`[role="option"]` to be gone before the next click, and closes the dialog
through its own `[aria-label="Close"]` control rather than Escape, which
the closing layer would swallow.

## Gotchas

- Seeded servers must be `connected` with their full tool snapshot before
  creating a VMCP, or the list's Tools count stays `0 of 0`. The drives
  wait for the list's connected status to carry the expected tool count and
  then for `GET /api/mcp-servers/{id}/tools` to answer 200; the status can
  flip a moment before the snapshot is published, and that transient 404
  is declared with `errors.expectError` before the wait probes it.
- The Create dialog's add-server picker only offers servers whose list
  status is `connected`, using the listed tool count instead of fetching
  `/tools` for every unattached server (a disconnected one would 404).
- The echo fixture binary serves a fixed tool set only when invoked with
  `--tools a,b,c`; its `args` are stored on the server record and passed
  through to STDIO.
- The endpoint cell prints the gateway path `/mcp/<slug>` (recorded
  override from `docs/architecture/building-blocks.md`); the Straye spec's
  `/virtual/<slug>` copy is the deviation, not the code.
- Tool names are exact selections, not globs: checking a subset sends one
  `tool_pattern` include rule per name, while nothing checked (or every
  known tool checked) sends a single `*`.
- Radix menus and dialogs animate: use `clickTestId` (stable hit target)
  and `settleAnimations` before measuring geometry.
- A row's menu trigger id is `vmcp-actions-<vmcp id>`; the fixture lookup
  must use the id returned by `POST /api/virtual-mcp`, not the slug.
- The geometry drive removes its VMCPs before returning; the servers it
  created (`ui-books`, `ui-notes`) are cleaned up at the start of
  `virtual-mcp.mjs` on the next run.

NOTICED BUT NOT TOUCHING: `.verify/drive/api.sh` still creates a VMCP
through the legacy `PUT /api/virtual-mcp/:id/tools` route, which is still
mounted server-side; the UI's `useSetVmcpTools` hook has no page caller
(the grants editor edits key grants, not VMCP rules).
