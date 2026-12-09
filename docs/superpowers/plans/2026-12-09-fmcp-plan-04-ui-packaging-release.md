# FMCP Plan 04 — Admin UI, Packaging, Release

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Dashboard web (login, MCP servers, virtual MCP, virtual keys, log ringkas) yang di-embed ke binary, Docker image, Makefile lengkap, dan pipeline rilis beta/stable mengikuti branch model.

**Architecture:** Vite + React + TypeScript + Tailwind di `ui/`; hasil build `ui/dist` di-embed via `rust-embed` dan disajikan oleh `fmcp-server` sebagai SPA fallback (`/workspace/*` → `index.html`). Semua data lewat API yang sudah ada (plan 01–03) — UI tidak menambah endpoint baru kecuali yang memang butuh agregasi.

**Tech Stack:** Vite 7, React 19, TypeScript 5, Tailwind 4, `@tanstack/react-query` 5, `react-router` 7 (atau hash routing sederhana), `rust-embed = "=8.14.0"`, `mime_guess`. Docker multi-stage (`node:22-alpine` build UI → `rust:1-alpine`? gunakan `ghcr.io/rust-lang/cargo:latest`-style builder dengan musl untuk static binary; final `FROM scratch` atau `debian:bookworm-slim` + `ca-certificates`).

**Spec:** Goals 5, 9; bagian Pengguna; Constraints (branch model, lisensi); kriteria sukses 3.

## Global Constraints

- Semua constraint plan 01–03.
- UI tidak boleh memanggil endpoint selain yang ada di plan 01–03; bila butuh field baru, tambahkan di plan terkait terlebih dahulu (perubahan API disetujui pemilik).
- Cookie sesi: `HttpOnly; SameSite=Lax; Path=/`; `Secure` bila `public_base_url` ber-scheme https.
- Semua string UI bahasa Inggris; tidak ada i18n di V1 (dicatat: keputusan pemilik, UI admin internal).
- `data-testid` pada setiap elemen interaktif (`<entity>-<element>-<qualifier>`) untuk pengujian.
- Build UI memakai `npm ci` (lockfile di-commit); tidak ada dependensi dengan `^`/`~` — semua di-pin exact.

## Review Focus

1. **Token key hanya sekali**: setelah reload halaman create, token tidak bisa dilihat lagi (UI menampilkan sekali dengan tombol copy + peringatan). Diuji di Task 3.
2. **Logout membersihkan state client**: setelah logout, back/forward tidak menampilkan data (react-query cache di-clear). Diuji di Task 3.
3. **Re-auth OAuth di UI**: server berstatus `needs_reauth` menampilkan tombol Authorize yang membuka URL dan menutup loop dengan callback. Diuji di Task 2 (API level) + manual checklist.
4. **SPA fallback tidak menelan API**: `/api/*` yang tidak dikenal tetap 404 JSON, bukan index.html. Diuji di Task 5.
5. **Docker image berjalan tanpa volume pre-init**: `docker run` pertama membuat DB + secret di `/data` (volume). Diuji di Task 6.

---

### Task 1: Scaffold UI + auth flow

**Files:**
- Create: `ui/package.json`, `ui/vite.config.ts`, `ui/tsconfig.json`, `ui/index.html`, `ui/src/main.tsx`, `ui/src/App.tsx`
- Create: `ui/src/api/client.ts` (fetch wrapper: 401 → redirect `/login`; `ApiError` parsing sesuai bentuk `{"error":{"code","message"}}`)
- Create: `ui/src/pages/Login.tsx` (form email+password, POST `/api/login`, redirect `/`)
- Create: `ui/src/pages/Layout.tsx` (sidebar: Servers, Virtual MCP, Virtual Keys, Logs; header dengan email + Logout)
- Create: `ui/src/lib/session.ts` (`useMe()` query `/api/me`)
- Modify: `crates/fmcp-server/src/lib.rs` — bila feature `embed-ui`, route `/workspace` dan fallback static; `GET /` → redirect `/workspace`

**Interfaces:**
- `ui/src/api/client.ts`: `api<T>(path: string, init?: RequestInit): Promise<T>` — throw `ApiClientError { code, message, status }`.
- Vite dev proxy: `/api` → `http://127.0.0.1:8080` (dev mode saja).

- [ ] **Step 1: Scaffold + implement Login/Layout.**
- [ ] **Step 2: Run** — `cd ui && npm ci && npm run build` sukses; `mise exec -- cargo build -p fmcp --features embed-ui` sukses; `curl /` → redirect `/workspace`; `/workspace` menampilkan index.html.
- [ ] **Step 3: Commit** — `feat(ui): scaffold, login, layout with embedded serving`

### Task 2: Halaman MCP Servers

**Files:**
- Create: `ui/src/pages/Servers.tsx`, `ui/src/pages/views/ServerForm.tsx`, `ui/src/pages/views/ServerStatusBadge.tsx`
- Create: `ui/src/api/servers.ts` (typed client untuk `/api/mcp-servers` + `/api/catalog`)

**Interfaces:**
- Tabel: nama, slug, transport, status badge (`connected` hijau, `reconnecting` kuning + attempt, `needs_reauth` merah + tombol Authorize, `failed` merah + last_error, `disabled` abu), actions (Edit, Test connection, Tools, Delete).
- Tombol **Add from catalog**: modal daftar `GET /api/catalog` (`configured: false` ditandai), pilih → form terisi dari entri.
- Form: transport select; URL/command kondisional; auth mode select dengan field kondisional (api key location+name+value; oauth client id/secret/scopes; headers KV editor); env KV editor (STDIO).
- Tombol **Test connection** → `POST /api/mcp-servers/:id/test`, tampilkan hasil status + jumlah tool.
- Status di-poll tiap 5 detik (`useQuery` `refetchInterval`).
- Tombol **Authorize** (needs_reauth) → `POST /api/mcp-servers/:id/oauth/authorize` → `window.location.href = authorize_url`; halaman menangani `?reauth=ok` dari callback redirect.

- [ ] **Step 1: Implement halaman.**
- [ ] **Step 2: Run** — `npm run build` sukses; manual: buat server streamable-http menunjuk ke upstream in-process, test connection menunjukkan tool count; status badge berubah saat server upstream dimatikan.
- [ ] **Step 3: Commit** — `feat(ui): mcp servers page with catalog, test connection, oauth re-auth`

### Task 3: Halaman Virtual MCP + Virtual Keys

**Files:**
- Create: `ui/src/pages/VirtualMcp.tsx`, `ui/src/pages/views/VmcpForm.tsx`
- Create: `ui/src/pages/VirtualKeys.tsx`, `ui/src/pages/views/KeyCreatedDialog.tsx`, `ui/src/pages/views/GrantsEditor.tsx`
- Create: `ui/src/api/virtual.ts`

**Interfaces:**
- VMCP: daftar + form (slug, name, description; editor rules: server select (dari `/api/mcp-servers`), mode include/exclude, pattern input dengan hint `*`, `?`).
- Keys: daftar (name, prefix `fmk_xxxx…`, created, expires, revoked badge); create form (name, optional expiry date); setelah create → `KeyCreatedDialog` menampilkan token penuh **sekali** dengan tombol Copy dan peringatan "You won't see this again"; tidak ada endpoint untuk melihat ulang.
- Grants editor per key: pilih target (server / virtual MCP) + mode (All / Include pattern / Exclude pattern).
- Setelah logout: `queryClient.clear()`.

- [ ] **Step 1: Implement.**
- [ ] **Step 2: Run** — build sukses; manual: buat key dengan grant server A; token muncul sekali; revoke → badge revoked; VMCP dengan exclude → tools yang di-exclude tidak ada di preview (bila API preview tersedia, tambahkan `GET /api/virtual-mcp/:id/preview-tools` **ke plan 03** terlebih dahulu — jangan menambah endpoint dari UI).
- [ ] **Step 3: Commit** — `feat(ui): virtual mcp and virtual keys pages`

### Task 4: Halaman Logs + Health

**Files:**
- Create: `crates/fmcp-store/migrations/0008_event_log.sql`
- Create: `crates/fmcp-store/src/events.rs`
- Create: `crates/fmcp-server/src/handlers/events.rs` (`GET /api/events?limit=&server_id=&level=`)
- Create: `ui/src/pages/Logs.tsx`
- Modify: `crates/fmcp-mcp/src/manager.rs` (tulis event: connect/disconnect/reconnect/needs_reauth/refresh-tools, level info/warn/error)

**Interfaces:**
- Tabel `events(id INTEGER PK AUTOINCREMENT, at TEXT, level TEXT, server_id TEXT NULL, message TEXT, detail TEXT NULL)` + index `(at DESC)`, `(server_id)`.
- `fmcp_store::EventsRepo::append(&Event)`, `list(limit, server_id, level)`; retention: hapus > 10.000 baris terlama saat boot & tiap 1000 append.
- Halaman: tabel terbaru (waktu, level, server, message), filter server & level, auto-refresh 10s.

- [ ] **Step 1: Tulis test store** (append/list/filter/retention).
- [ ] **Step 2: Run, pass.**
- [ ] **Step 3: Implement handler + halaman.**
- [ ] **Step 4: Commit** — `feat: event log store, API, and logs page`

### Task 5: Embed + SPA fallback + e2e smoke

**Files:**
- Modify: `crates/fmcp-server/src/lib.rs` (embed + fallback + test 404 JSON untuk `/api/tidak-ada`)
- Create: `crates/fmcp-server/tests/embed_ui.rs`
- Create: `Makefile` (target: `build`, `build-ui`, `test`, `test-ui`, `lint`, `fmt`, `run`, `docker-build`, `release-prepare`)

**Interfaces:**
- `rust-embed` folder `ui/dist` di-embed saat `feature = "embed-ui"` (default **off** di dev; `make build` menyalakannya).
- Fallback: `GET /workspace{/*}` → `index.html`; aset `/assets/*` → file embed dengan `mime_guess`; `Cache-Control: no-cache` untuk index.html, `max-age=31536000, immutable` untuk `/assets/` (hash di nama file oleh Vite).
- `Makefile`:
  ```makefile
  build: build-ui ; cargo build --release -p fmcp --features embed-ui
  build-ui: ; cd ui && npm ci && npm run build
  test: ; cargo test --workspace
  lint: ; cargo clippy --workspace --all-targets -- -D warnings
  fmt: ; cargo fmt --all -- --check
  run: ; cargo run -p fmcp -- serve
  ```

- [ ] **Step 1: Tulis test embed** (`/api/tidak-ada` → 404 JSON `not_found`; `/workspace/apa-saja` → 200 HTML; `/assets/*` → 200 dengan content-type benar).
- [ ] **Step 2: Run, pass** — `mise exec -- cargo test -p fmcp-server`
- [ ] **Step 3: Commit** — `feat: embed UI, SPA fallback, Makefile`

### Task 6: Docker image

**Files:**
- Create: `Dockerfile`, `.dockerignore`
- Create: `docker/entrypoint.sh`
- Modify: `Makefile` (`docker-build`)

**Interfaces:**
- Multi-stage: `node:22-alpine` (build UI) → `rust:1.88-alpine` + `musl-tools` (build static `x86_64-unknown-linux-musl` dengan `--features embed-ui`) → final `FROM scratch`, COPY binary + `/data` volume + `EXPOSE 8080`, `ENTRYPOINT ["/fmcp"]`, `CMD ["serve", "--config", "/data/fmcp.toml"]`.
- entrypoint: bila `/data/fmcp.toml` tidak ada → tulis default; log ke stdout.
- Healthcheck bawaan image: `HEALTHCHECK CMD /fmcp health --url http://127.0.0.1:8080 || exit 1` (butuh subcommand `fmcp health` yang GET `/health` dan exit 0/1 — tambahkan di `crates/fmcp/src/cli.rs`).

- [ ] **Step 1: Implement.**
- [ ] **Step 2: Run** — `make docker-build` sukses; `docker run -p 8080:8080 -v fmcp-data:/data image` → `/health` 200 setelah ≤10s; login dari UI bekerja.
- [ ] **Step 3: Commit** — `build: docker image with embedded UI and healthcheck`

### Task 7: Release pipeline beta/stable

**Files:**
- Create: `.github/workflows/release.yml`
- Create: `.github/workflows/docker.yml` (publish GHCR: tag `beta` dari `staging`, `stable` + `vX.Y.Z` dari `main`)
- Create: `docs/release.md` (alur: dev → staging → main; cara cut release; cara mengumumkan breaking change)

**Interfaces:**
- Trigger: push ke `staging` → build binary linux (musl x86_64 + aarch64) + docker `beta`; push ke `main` + tag `v*` → binary semua platform + docker `stable` + GitHub Release dengan changelog dari commit sejak tag sebelumnya (`git log --oneline`-based, sederhana).
- Binary di-attach via `softprops/action-gh-release`; checksum sha256 per artifact.
- Workflow reuse satu job `build` dengan input branch.

- [ ] **Step 1: Implement workflow.**
- [ ] **Step 2: Verifikasi sintaks** — `actionlint` (jika tersedia) atau review manual; dry-run lokal `docker build` sudah tercakup Task 6.
- [ ] **Step 3: Commit** — `ci: beta and stable release pipelines`

### Task 8: Acceptance final V1

**Files:**
- Create: `docs/manual/acceptance-final.md`

**Interfaces:**
- Checklist manual yang mengikuti kriteria sukses spec:
  1. Onboard GitHub (API key) + Notion (OAuth) + Context7 dari katalog.
  2. Buat virtual key dengan scope; connect Claude Code via `claude mcp add --transport http fmcp <public>/mcp --header "Authorization: Bearer fmk_..."`; tools terlihat & callable sesuai scope.
  3. Key tanpa grant → tools kosong.
  4. `docker run` + beta/stable image dapat ditarik.

- [ ] **Step 1: Tulis checklist + jalankan yang bisa dijalankan lokal** (katalog GitHub + Context7 butuh kredensial — tandai langkah yang butuh pemilik).
- [ ] **Step 2: Full green** — `mise exec -- cargo test --workspace && mise exec -- cargo clippy --workspace --all-targets -- -D warnings && mise exec -- cargo fmt --all -- --check && cd ui && npm run build`
- [ ] **Step 3: Commit** — `docs: final v1 acceptance checklist`
