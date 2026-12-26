# 4. Store server icons as validated BLOBs in SQLite

- Status: accepted
- Date: 2026-12-23
- Deciders: @IlmanNafi11 (project owner)
- Related: [contracts.md](../contracts.md) §8–9, [data.md](../data.md), Straye `design-project/docs/design/components.md` → Create Server Dialog

## Context

The Straye Create Server dialog draws an optional 40×40 Icon tile (first column of row 1) that accepts a square image up to 64 KB and renders it in the 28×28 table tile. The issue asks for optional icon upload on server CRUD; the issue text lists webp/svg/png, the Straye spec lists svg/png/ico; the owner resolved in favour of the spec (SVG, PNG, ICO, ≤ 64 KB, square). FMCP is a single Rust binary on embedded SQLite (`SPEC.md`), the admin console is served from the same binary, and there is no object-store or static file directory in the deployment. No icon column exists today in `mcp_servers` or the API.

## Options

| Option | What it means | Cost | Risk | Reversible |
|---|---|---|---|---|
| BLOB columns on `mcp_servers` (chosen) | `icon_bytes`, `icon_mime`, `icon_sha256`, `icon_size`; served by authenticated `GET /api/mcp-servers/{id}/icon` with ETag and sandbox CSP | ~0.5 day; one migration + handler + UI picker | Keeps the DB self-contained; backups grow by at most 64 KB per server; SVG needs strict sanitisation and sandbox headers | Yes; bytes move to files later behind the same endpoint |
| File on a configured data directory | Store `icon_path` in DB, serve bytes from disk via the same endpoint | ~1 day; needs dir config, atomic write/delete, backup/restore story | New filesystem state to keep in sync with SQLite backup/rollback; path traversal surface | Medium |
| Inline base64 data URL in API responses | Return `data:image/...;base64,...` in `ServerView` | ~0.25 day; no endpoint | Every 5 s list poll carries up to 64 KB per server; breaks ETag caching; CSP must allow data: images | Medium |

## Decision

Store the optional icon in the `mcp_servers` row as `icon_bytes` BLOB plus `icon_mime`, `icon_sha256` and `icon_size`, all NULL when no icon exists (CHECK all-or-none and `icon_size <= 65536`). Accept only `image/svg+xml`, `image/png`, `image/x-icon`; validate magic bytes / SVG content (no doctype, script, event handlers, foreignObject, external refs) and square dimensions in the handler before write. The list/read API returns only `icon_url` (`/api/mcp-servers/{id}/icon?v=<sha256-12>`); the bytes are served only inside the admin router with `AuthedAdmin`, `Content-Type` from the row, `ETag`, `Cache-Control: private, max-age=31536000, immutable`, `X-Content-Type-Options: nosniff`, and `Content-Security-Policy: default-src 'none'; sandbox`. Without an icon the UI falls back to the platform mark from `design-project/docs/design/assets.md` when the slug matches a known platform, else a monogram.

## Consequences

- Easier: no new deployment state; SQLite backup/rollback carries icons with the server row; migration and rollback are drop-column reversible; the UI caches icons by ETag.
- Harder: SVG is an active-content format, so the handler must sanitise on write and the endpoint must send sandbox headers — a saved SVG that slips script or external refs is a stored XSS in the console origin. List queries must keep excluding `icon_bytes` (`COLUMNS`) so polling stays cheap.
- Forbidden: public unauthenticated icon URLs; WebP; reading icon bytes in `list`; serving an SVG with `Content-Type: image/svg+xml` without the sandbox CSP/nosniff headers; storing files outside the DB and DB pointers that outlive their files.
- Check: handler tests upload a valid PNG (accepted, served with ETag/304), a 65537-byte PNG (400), a WebP (400), a non-square PNG (400) and an SVG containing `<script>` or an external `href` (400); a scoping test asserts `GET /api/mcp-servers` JSON never contains base64 bytes and anonymous GET `/icon` is 401 (see `plan.md`).

## Rejected options

- **Data directory files**: adds filesystem state that SQLite rollback and backup do not cover, and a path-traversal surface, for a ≤ 64 KB asset.
- **Inline data URLs**: inflate the 5 s status poll and defeat caching; the 64 KB cap would multiply across rows.
- **WebP acceptance from the issue text**: the owner resolved the conflict in favour of the Straye spec (SVG, PNG, ICO); WebP has no artboard state and the spec message names “square image up to 64 KB”.
