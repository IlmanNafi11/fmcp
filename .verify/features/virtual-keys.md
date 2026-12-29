# Feature: Virtual keys & grants

Per-holder credentials (`fmk_…`, shown once) whose grants decide which
servers/VMCPs and tools a key sees. The page is built to
`design-project/docs/design/specs/virtual-keys.md`; the API contract is
`docs/architecture/contracts.md` §16–22, ADR-008 (hash-only),
ADR-009 (immediate rotate) and ADR-010 (atomic create/edit).

## Sub-features

- Empty state on a zero-key database (`No virtual keys yet`,
  `Create your first key`, `A key is shown once, right after you create
  it.`), desktop and 390px; no table head when empty.
- List: 64px top bar (title, `<filtered> of <total>`, 240×36 search,
  `New key`), 52px panel header (`All virtual keys`, count badge, sort),
  8-column table (Name, Key, Created, Expires, Status, MCP servers,
  Virtual MCPs, Actions) at 64px rows, 390px cards (175–181px).
- Key cell: `fmk_` + 12 bullets + 4 chars of the UUID `display_id`; no
  copy control anywhere in the table or card (ADR-008).
- Search matches the key name and the `display_id` label only, never the
  mask, and updates the count to `<filtered> of <total>`.
- Row menu (`virtual-key-actions-<id>`, named `Actions for <name>`):
  View grants, Rotate `<name>` key (Active only), Edit, rule, Revoke —
  and View grants + Edit only on a Revoked key (constraints.md records
  the deviation from the Revoked artboard).
- Create/Edit dialog (560px): name (1–60), Expires select (`30 days`,
  `90 days`, `1 year`, `Never`), two separate grant blocks (MCP servers,
  Virtual MCPs) with counts and tri-state select-all, and a reach summary.
  One `POST /api/virtual-keys` / one `PUT /api/virtual-keys/{id}`
  carries name, preset and grants together. Both blocks empty submits and
  shows `Grant at least one server or virtual MCP.` without closing.
- Created dialog (540px): the only surface that shows the plaintext token;
  Copy writes the clipboard and announces `Key copied`; Escape and scrim
  are blocked until copied once; `Copy and close` copies then dismisses;
  the snippet never contains the key.
- View grants dialog: read-only `GET /api/virtual-keys/{id}/view`, naming
  each server/VMCP with its tool reach (`All tools` for a mode-all grant);
  Edit hands off to the prefilled Edit dialog.
- Rotate: confirmation naming the key and stating `The old key stops
  working immediately.`; one `POST /{id}/rotate` revokes the old row and
  returns the replacement's token (same name, absolute expiry, grants).
- Revoke: confirmation naming the key; the row stays Revoked (audit
  trail) and the token answers 401 `invalid_api_key`.

## How to get to it (user POV)

Side nav "Virtual Keys" (`layout-nav-virtual-keys`,
`/workspace/virtual-keys`). Row menu trigger is
`virtual-key-actions-<id>`; its items carry `virtual-key-grants`,
`virtual-key-rotate`, `virtual-key-edit`, `virtual-key-revoke`.

## Driving it with the harness

`bun .verify/drive/keys-and-mcp.mjs` runs first on the fresh instance,
before `api.sh` writes its own key (keys are revoked, never deleted, so
the empty-state proof needs the zero-key database):

1. Empty state renders (`virtual-keys-empty`), no table/`th`, count
   `0 of 0`.
2. `virtual-keys-add` → name, select `90 days`, tick the seeded Echo
   server → one POST → Created shows a `fmk_` token and meta
   `<name> · expires <date> · 1 server · 0 virtual MCPs`.
3. `key-created-copy` writes the real clipboard (CDP clipboard grant),
   flips the label to `Copied` and announces `Key copied`; Close leaves
   the list; the row shows the 12-bullet mask, `Active`, the Echo chip
   and `<owner> · not rotated`, and the token is nowhere in the DOM.
4. Over `/mcp` with that token: `tools/list` is exactly
   `["__echo__echo"]`; a granted `tools/call` echoes; an ungranted name
   is JSON-RPC `-32601`.
5. Row menu → View grants names Echo with reach `All tools`; read-only.
6. Row menu → Edit is prefilled (name, Echo checked), renames, changes
   the preset to `1 year`; one PUT persists both and keeps the grant.
7. Row menu → Rotate names the key, confirms the immediate cutover →
   Created shows a fresh token → old token `initialize` is 401
   `invalid_api_key`; old row `Revoked`, replacement `Active` reading
   `rotated 1×` and listing the granted tool.
8. Row menu → Revoke confirms with the name → every row `Revoked`; the
   replacement token is 401 `invalid_api_key`; the revoked row's menu
   offers `View grants,Edit` only.

`bun .verify/drive/virtual-keys-geometry.mjs` seeds two Active keys
(with a server + its own VMCP grant) and one Revoked key through the API,
then asserts the spec numbers in pixels:

- 1440×900: 64px top bar, 52px panel header, 240×36 search, 36px
  `New key`, 40px head, 64px rows, fixed columns `96,96,104,132,150,72`,
  Name:Key width ratio `1.15:1.05` (±0.02), every row cell x equal to its
  head x (±1px), the Key label over each mask (±1px), the mask element is
  text (`P`) with zero controls and a row has only its actions button,
  the mask is `fmk_` + 12 bullets + 4 chars.
- Menu: 212px, items `View grants`, `Rotate <name> key`, `Edit`,
  `Revoke`, exactly one separator.
- Dialog widths: Create 560px, Created 540px.
- 390×844: 54px top bar reading `New key`, 48px panel header, no table,
  the Active card 175–181px with mask `fmk_••••…<last4>`, owner meta,
  `CREATED`/`EXPIRES` labels, both labelled chip rows and `Active`, and
  no horizontal scroll (`scrollWidth === innerWidth`).

Evidence is under `.verify/evidence/virtual-keys/` (`01…11` from
`keys-and-mcp`, `20…24` from the geometry drive).

The redirect-policy smoke also creates a key over the REST API and
asserts it is listed (`vk-create.json`, `vk-list.json`).

### Console defects (`.verify/drive/console-defects.mjs`)

Runs last in `smoke.sh`. At 1920×927 it asserts the grant-chip finding
from the console review, which failed before its fix:

- No `virtual-key-grant-chip` clips its own label
  (`scrollWidth <= clientWidth + 1`), so a chip is never cut mid-word.
- The `virtual-key-grant-chips` strip ends at or before its cell's right
  edge, and the servers strip stops before the Virtual MCPs cell's left
  edge — chips used to run into the next column with no gap.

```bash
VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… ECHO_BIN=… bun .verify/drive/console-defects.mjs
```

Evidence: `.verify/evidence/console-defects/15-virtual-keys.png`.

Gotchas: the chip count is data-dependent, so the drive seeds its own key
(`defect-chips-<time>`) with two server grants when no key already has two
or more, which is what exercises the `+<n>` overflow. The cell budget
itself is unit-tested in `ui/src/pages/virtual-keys-list.test.tsx`
(`chipFit`) against widths measured in Chrome, so a metrics drift shows
up in the fast suite before it reaches the browser.

## Gotchas
- The chip strip is measured against the *cell* box, not the table;
  a chip that overflows into the neighbouring cell keeps its own
  `scrollWidth` intact, so only the cross-cell comparison catches it.

- Copy needs a real clipboard grant: headless Chrome reports
  `clipboard-write` denied unless granted. puppeteer's
  `overridePermissions` rejects this page's context, so both drives send
  `Browser.grantPermissions` (`clipboardReadWrite`,
  `clipboardSanitizedWrite`) on a CDP session.
- `page.evaluate(fn)` runs in the browser: every wait callback must take
  its data as the second argument, not close over `keyName` from Node.
- The flexible columns are plain percentages (`52.27%`/`47.73%`) in a
  `table-fixed`; Chrome drops `calc()` lengths on `<col>` and the two
  columns silently fall back to equal halves.
- Key names are unique per run (`drive-key-<timestamp>`); revoked keys
  stay listed, so runs never reuse a name and empty-state assertions
  only hold on a fresh instance.
- The mask is `display_id`-derived (`fmk_…<first 4 of uuid>`), not a
  token fragment (ADR-008, owner answer `mask_suffix: uuid_label`).
- Dialogs and menus animate: `clickTestId` waits for a stable hit target
  and the geometry drive settles animations before measuring widths.
- The Expires Radix Select triggers on `key-form-expires` and its
  `SelectItem`s carry `key-form-expires-<value>`; `selectOption` picks by
  label (`90 days`, `1 year`, `Never`).
- The Created dialog blocks Escape/scrim close until Copy was pressed
  once; the drive copies before closing (and again after Rotate).
- A `409 key_not_active` on Edit keeps the dialog open with the message
  and offers Rotate/Create (ADR-010); the drive's Edit runs on an Active
  row so it never hits the conflict path.
