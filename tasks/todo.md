# Servers page, Catalogs dialog, server icons, `/mcp/[slug]` - Task List

Design: `docs/architecture/` (`contracts.md` §6–11, `data.md`, `building-blocks.md`, ADR-003, ADR-004, `diagrams/flow-mcp-endpoint.svg`).
Plan: `tasks/plan.md`. Specs: `design-project/docs/design/specs/{servers,servers-catalog}.md`, `components.md` → Create Server Dialog, `assets.md`.

Rules: `CONSTRAINTS.md` not weakened; no suppression/stub comments; rmcp only in `fmcp-mcp`
(`sh scripts/check-arch.sh`); secrets never logged or returned; every legacy `server-*` / `servers-*`
test id preserved.

Status: **all units done, full gate green** (2026-12-23; `bash scripts/verify.sh`).
Status: **complete** — U1–U9 done and verified (2026-12-24).

## Phase 1: Slug namespace and routing (risk-first)

- [x] U1: Migration 0013 + `endpoint_slugs` registry

  **Does:** adds nullable `icon_mime`, `icon_sha256`, `icon_bytes`, `icon_size` (+ CHECKs) to
  `mcp_servers`; creates `endpoint_slugs (slug PK, target_kind, target_id, created_at)` with
  `CHECK (slug NOT IN ('sse','messages'))` and `UNIQUE (target_kind, target_id)`; backfills servers
  then non-colliding VMCPs. `SlugRegistryRepo` exposes `claim_slug`, `release_slug`, `rename_slug`,
  `resolve_slug`; `McpServersRepo::insert/update*/delete` and `VirtualRepo::create_vmcp/update_vmcp/delete_vmcp`
  run the claim/release in the same transaction as the row write.

  **Done when:** creating a server then a VMCP with the same slug yields `409 slug_taken`; `sse`
  yields `400 validation_error`; two concurrent creates with one slug yield exactly one row and one
  registry entry; deleting or renaming releases the old slug.

  **Proof:** `cargo test -p fmcp-store endpoint_slugs`

  **Touches:** `crates/fmcp-store/migrations/0013_server_icons_and_slug_registry.sql`, `crates/fmcp-store/src/{slug_registry,mcp_servers,virtual,lib}.rs`

- [x] U2: `/mcp/[slug]` serves a server or a virtual MCP

  **Does:** `ResolvedScope::Slug` carries the target kind; `mount.rs::slug_middleware` resolves the
  slug through `endpoint_slugs`, requires a direct `GrantTarget::Server(id)` grant for a server and a
  `GrantTarget::Vmcp(id)` grant for a VMCP, and sets a scope that filters to that target's tools only.
  `/mcp` union behaviour unchanged. Legacy SSE mounts share the same middleware.

  **Done when:** `/mcp/{server-slug}` lists only that server's tools for HTTP, SSE and STDIO upstream
  fixtures; `/mcp/{vmcp-slug}` lists only the VMCP's tools; an unknown slug and an ungranted slug
  return byte-identical `403 forbidden`; `/mcp` tests stay green.

  **Proof:** `cargo test -p fmcp-server --test inbound_slug && cargo test -p fmcp-mcp inbound`

  **Touches:** `crates/fmcp-mcp/src/inbound/{mod,handler,sse}.rs`, `crates/fmcp-server/src/handlers/mount.rs`, `crates/fmcp-server/tests/inbound_slug.rs`

  **Depends on:** U1

## Phase 2: Icons and catalog

- [x] U3: Icon upload, validation and serving

  **Does:** `ServerInput.icon: { mime, data_base64 } | null` on create/update (absent = keep, `null` =
  clear); handler validates SVG/PNG/ICO magic, square dimensions, ≤ 65536 bytes and SVG safety;
  `GET /api/mcp-servers/{id}/icon` serves bytes with stored `Content-Type`, `ETag`, immutable cache,
  `nosniff` and `default-src 'none'; sandbox`; `ServerView` gains `base_url` and `icon_url`.

  **Done when:** 65536-byte PNG accepted and served with 304 on `If-None-Match`; 65537-byte, WebP,
  non-square PNG and `<script>` SVG rejected `400 validation_error`; anonymous GET is 401; list JSON
  contains no base64 and no `icon_bytes` read.

  **Proof:** `cargo test -p fmcp-server --test server_icons`

  **Touches:** `crates/fmcp-server/src/handlers/mcp_servers.rs`, `crates/fmcp-store/src/mcp_servers.rs`, `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/tests/server_icons.rs`

  **Depends on:** U1

- [x] U4: Extended catalog, no boot seeding

  **Does:** `CatalogEntry` gains `category`, `auth_detail`, `endpoint_label`; `CatalogView` serves them
  and derives `configured` from `endpoint_slugs`; `boot::seed_catalog` removed; every entry's
  `auth_mode` is an implemented `AuthMode` with `auth_detail` naming the real constraint.

  **Done when:** a fresh DB boots with `SELECT COUNT(*) FROM mcp_servers` = 0; `/api/catalog` returns
  8 entries with a category and `auth_detail`; adding one from the catalog is the only way it appears
  in the table.

  **Proof:** `cargo test -p fmcp-server --test boot && cargo test -p fmcp-server --test catalog_shape`

  **Touches:** `crates/fmcp-store/src/catalog.rs`, `crates/fmcp-server/src/handlers/catalog.rs`, `crates/fmcp-server/src/boot.rs`, `crates/fmcp-server/tests/catalog_shape.rs`

  **Depends on:** U1

## Phase 3: Screens

- [x] U5: Servers page per Straye

  **Does:** 64px top bar (title + `N of N` count, 240×36 search, Catalogs, Add server), 12px panel with
  52px header + sort, 5-column table (`NAME`, `BASE URL` gateway URL + copy, `TRANSPORT` chip,
  `STATUS` dot + text, `ACTIONS` 72px), 64px rows, spec empty state with "Add your first server",
  390px stacked cards with copy and status line, row states (hover, menu-open, disabled).

  **Done when:** rendered at 1440×900 and 390×844 it matches the spec measurements; Base URL is
  `https://<public_base_url>/mcp/<slug>` for every row and never the upstream URL; empty DB shows the
  empty state and no table; legacy test ids still resolve.

  **Proof:** `cd ui && npm run typecheck && npm run test:components`

  **Touches:** `ui/src/pages/Servers.tsx`, `ui/src/pages/views/servers/*`, `ui/src/api/servers.ts`, `ui/src/styles.css`, `ui/src/pages/servers-page.test.tsx`

  **Depends on:** U2, U3, U4

- [x] U6: Catalogs dialog + Create Server dialog with Icon

  **Does:** 1040px catalog dialog (search over name/category/transport/auth, desktop category pills
  with counts, 4-col card grid, mobile full-height single column, `Add` prefills and opens Create
  server, "No servers match" + clear); Create server dialog with row 1 `40px 1fr 1fr` (Icon picker,
  Name, Slug with `/mcp/` prefix and read-only endpoint preview), transport-segmented wiring, auth
  cards, custom headers/env, footer switch; validation copy verbatim from the spec; row action menu
  with fixed dividers and flip-up geometry.

  **Done when:** picking a card opens the form prefilled and writes nothing until submit; a duplicate
  slug shows "`<slug>` is already used by another server."; a 100 KB or non-square icon shows "Use a
  square image up to 64 KB."; the HTTP form fits 900px with the Icon column; menu items appear per the
  spec's show/hide rules.

  **Proof:** `cd ui && npm run typecheck && npm run typecheck:test && npm run test:components`

  **Touches:** `ui/src/pages/views/servers/{CatalogDialog,ServerFormDialog,IconPicker,ServerIcon,RowActionsMenu}.tsx`, `ui/src/pages/views/ServerForm.tsx`, `ui/src/api/servers.ts`, `ui/src/pages/servers-dialogs.test.tsx`

  **Depends on:** U5

## Phase 4: Proof

- [x] U7: Browser proof, CHANGELOG, full gate

  **Done when:** driven in bundled Chrome at 1440×900 and 390×844 against a real `fmcp serve`;
  screenshots and measured geometry in `.verify/evidence/servers/`; empty → catalog → create with icon
  → Base URL copy → menu actions all exercised; `curl` against `/mcp/<slug>` with a granted key lists
  only that server's tools; CHANGELOG `[Unreleased]` and `.verify/features/servers.md` updated.

  **Proof:** `bash scripts/verify.sh` (exit 0, all stages)
