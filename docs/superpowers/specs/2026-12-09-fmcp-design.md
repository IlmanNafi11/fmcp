# FMCP — Design Doc (V1)

Tanggal: 2026-12-09 · Status: **disetujui** (2026-12-09)
Repo: https://github.com/IlmanNafi11/fmcp.git

## Intent & Why

FMCP adalah **MCP gateway bridge** dalam satu binary: MCP client (Claude Code, Cursor, Copilot, Codex, VS Code, dll) terhubung ke satu endpoint FMCP, dan FMCP meneruskan ke MCP server upstream yang terdaftar. Nilai utamanya:

- Satu titik konfigurasi untuk semua MCP server (katalog bawaan + custom).
- **Virtual MCP**: komposisi/subset tools dari beberapa upstream menjadi satu server virtual bernama sendiri.
- **Virtual Key**: credential per pemakai dengan scope/grants — menentukan MCP server dan virtual MCP mana (sampai level tool) yang boleh diakses.

Dibangun open source dengan performa tinggi dan memory efisien (Rust), single binary, deploy via binary atau Docker.

## Pengguna

- **Admin** (bisa lebih dari satu): login email+password ke web UI. Mengelola MCP server (registrasi, enable/disable, auth, status koneksi), virtual MCP, dan virtual key.
- **Key holder**: tidak punya akun/UI. Menerima virtual key dan memasangnya di konfigurasi MCP client-nya. Scope key menentukan apa yang terlihat dan bisa dipanggil.

## Topologi endpoint (keputusan owner)

- Dua bentuk endpoint inbound, seperti Bifrost:
  - **Union** di `/mcp` (+ `/mcp/sse`): gabungan semua yang di-grant ke key.
  - **Per-slug** di `/mcp/<slug>` (+ `/mcp/<slug>/sse`): satu virtual MCP per endpoint.
  Satu key bisa di-grant beberapa virtual MCP sekaligus.
- **Fitur server-initiated di-relay sejak V1** (keputusan owner): permintaan upstream ke client (`sampling`, `elicitation`, `roots`) dan notifications (`progress`, `logging`, `tools/list_changed`) diteruskan ke client asli. Konsekuensinya multiplexing beberapa upstream ke satu session inbound dengan remap id JSON-RPC dan capability set gabungan; berlaku untuk jalur union maupun per-slug.

## Goals (V1)

1. **Upstream MCP registry**
   - Transport upstream: **Streamable HTTP**, **SSE**, **STDIO** (spawn proses lokal).
   - Auth per server: `none`, `api_key` (header/query/custom header), `oauth2` (authorization code + PKCE, client credentials; refresh otomatis; status `needs_reauth` saat interaksi user diperlukan), `client_id`/custom header fleksibel.
   - Katalog bawaan pre-seeded (disabled sampai dikonfigurasi): **Canva, Notion, Context7, Exa, Shadcn-UI, GitHub**. Endpoint & template auth tiap entri diverifikasi saat implementasi.
2. **Inbound aggregate MCP server**
   - Union Streamable HTTP + SSE; per-slug Streamable HTTP + SSE.
   - **STDIO bridge**: subcommand `fmcp stdio --url <fmcp-url> --key <vk>` — proses lokal yang bicara STDIO dengan client dan meneruskan ke FMCP via HTTP (untuk client yang hanya bisa STDIO, mis. Claude Desktop).
   - Auth inbound: virtual key via `Authorization: Bearer` atau `x-api-key`.
3. **Virtual MCP**: entitas bernama yang memilih subset tools dari satu atau beberapa upstream; include/exclude per nama atau wildcard. Menjadi endpoint per-slug dan anggota union.
4. **Virtual Key**: token (prefix `fmk_`), grants = daftar MCP server / virtual MCP yang boleh diakses + filter tool; revocable; optional expiry. Token disimpan ter-hash, ditampilkan sekali saat dibuat.
5. **Admin UI (web, wajib V1)**: login; CRUD MCP server (+ uji koneksi, status, re-auth OAuth); CRUD virtual MCP; CRUD virtual key; log ringkas (koneksi & error terkini).
6. **Penyimpanan**: SQLite embedded (tanpa service eksternal). Source of truth di DB; state panas di-memory dan di-refresh setelah tulis (live store).
7. **Resilience**: koneksi upstream terisolasi (kegagalan satu server tidak mengganggu yang lain); health check berkala; reconnect dengan backoff; retry refresh token saat 401.
8. **Performa**: async penuh (tokio), channel upstream di-reuse, registry hot in-memory; overhead forward tool-call ditargetkan < 5 ms p99; smoke benchmark ada.
9. **Packaging & rilis**: single binary (UI di-embed via `rust-embed`), Docker image, Makefile (build/test/lint/ui/docker/release), GitHub Actions.
10. **Abstraksi error**: error upstream dinormalisasi ke JSON-RPC error codes; client hanya menerima informasi umum (server tujuan + alasan generik); detail internal hanya di log server.

## Non-goals (V1)

- Multi-tenant dengan akun per user, tim, budget, rate limit per key, billing.
- Code mode (sandbox eksekusi tool via script).
- Per-user discovery sessions.
- Clustering/HA; V1 = single node.
- Relaying MCP **resources & prompts** best-effort (boleh ditunda ke V2 jika menambah kompleksitas protokol berarti).

## Anti-goals

- Tidak meng-copy seluruh arsitektur Bifrost (terlalu luas untuk V1).
- Tidak menambah service eksternal wajib (postgres/redis) — SQLite cukup.
- Tidak membocorkan detail error internal (stack, DSN, token) ke client.

## Constraints

- Rust stable (toolchain 1.100+, MSRV mengikuti `rmcp` 1.88); stack: `tokio` + `axum` + `rmcp` (SDK resmi MCP), `sqlx` (SQLite), `argon2` (password), UI React+Vite+TS embedded.
- **Versi SDK: `rmcp` 0.9.1, di-pin.** Alasan (diverifikasi di crates.io & repo SDK): (a) rmcp 3.x **menghapus** transport HTTP+SSE lama (2024-11-05) secara sengaja — hanya `client-side-sse` yang tersisa, sehingga kebutuhan inbound/outbound SSE tidak bisa dipenuhi; 0.9.1 masih menyediakan `transport-sse-server` dan `transport-sse-client`. (b) rmcp 1.8+ **men-deprecate** sampling dan roots (SEP-2577), sedangkan desain ini memilih relay penuh; 0.9.1 belum berisi deprecation itu. Upgrade ke 3.x = pekerjaan V2 (lihat Risks).
- **SSE inbound ditulis sendiri di atas `rmcp` 0.9.1 + `sse-stream`/axum**, mengikuti wire format `2024-11-05` (event `endpoint` lalu event `message`, `POST /messages?sessionId=`), karena `SseServer::new` di 0.9.1 mengunci router-nya sendiri. Ini memberi kontrol penuh atas auth virtual key dan mount di `/mcp/sse`.
- Branch model: `main` → release stable, `staging` → beta, `dev` → pengembangan. SemVer; release GitHub + GHCR.
- Lisensi: **MIT** (keputusan owner).

## Approaches

| | Alternatif | Keputusan |
|---|---|---|
| A | Port konsep Bifrost penuh (config store, per-user sessions, code mode, dsb.) | Ditolak — terlalu luas untuk V1; sebagian fitur bukan kebutuhan |
| B | **Inti lean di atas SDK resmi (`rmcp` 0.9.1)** — fokus daftar Must | **Dipilih** |
| C | Fork/adopsi proxy MCP Rust yang sudah ada | Ditolak — belum ada yang menyatukan virtual key + grants + UI + 3 transport; biaya integrasi > membangun |
| D | Bahasa lain (Go/Node) | Ditolak — memory efficiency & single binary paling kuat di Rust (keputusan bahasa milik owner) |
| E | `rmcp` 3.x (terbaru) | Ditolak untuk V1 — SSE lama dihapus & sampling/roots deprecated; lihat Constraints |

## Arsitektur (sketsa)

- **Workspace crates**: `fmcp` (binary + subcommands), `fmcp-core` (state, store, registry, error mapping), `fmcp-mcp` (upstream client + inbound server + stdio bridge), `fmcp-auth` (oauth flows, virtual key, session admin), `ui/` (frontend, hasil build di-embed).
- **Request path**: verify VK → resolve grants → resolve tool ke upstream (tools cached) → forward → normalisasi response/error. Hot path hanya read-lock registry.
- **Discovery**: `tools/list` per upstream di-cache, di-refresh saat connect, saat notifikasi perubahan, dan on-demand dari UI.
- **Isolasi**: satu task tokio per koneksi upstream; health monitor berkala; reconnect backoff eksponensial; status per koneksi terlihat di UI (`connected`, `reconnecting`, `needs_reauth`, `disabled`).

### Keputusan builder-check

1. **Topologi endpoint** — union + per-slug *(owner)*.
2. **Komposisi grant × filter** — *irisan*: grants key hanya mempersempit, tidak pernah melebarkan; key yang di-grant upstream langsung tidak bisa membocorkan tool yang disembunyikan virtual MCP. `include` menang atas `exclude` pada tool yang sama; wildcard glob (`*`, `?`, `**`), full-match, case-sensitive.
3. **Session upstream** — per **inbound session**, dibuat lazily: sesi upstream stateful (`initialize`), jadi tiap session inbound membuka sesi upstream untuk server yang ia serve saat pertama dibutuhkan; channel HTTP upstream di-pool dan di-reuse.
4. **Relay server-initiated** — penuh sejak V1 *(owner)*.
5. **Penamaan tool** — `__<server>__<tool>` pada permukaan union dan per-slug; matcher grants/filter bekerja atas nama mentah, lalu hasilnya dipetakan ke nama ter-expose.
6. **Credential OAuth upstream** — satu credential per MCP server, dimiliki admin (semua key = identitas upstream yang sama; token per server). Re-auth di dashboard admin: server berstatus `needs_reauth` → admin klik Authorize → code+PKCE di browser admin → callback `<public-base-url>/api/mcp-servers/<id>/oauth/callback` (public base URL dikonfigurasi).
7. **Secrets at rest** — AES-256-GCM; key dari env `FMCP_SECRET_KEY` (32 byte base64) atau file. Hilang saat boot padahal ada data terenkripsi → **menolak start** dengan pesan jelas. Tanpa env, key file lokal dibuat saat first boot (didokumentasikan).
8. **Bootstrap admin** — CLI `fmcp admin create --email <e>` (password interaktif atau `--password-stdin`) untuk admin pertama; admin berikutnya dibuat dari UI. Semua admin setara, tanpa super-admin. Fallback dev: env `FMCP_ADMIN_EMAIL`/`FMCP_ADMIN_PASSWORD` menyemai admin saat boot bila belum ada user.
9. **Upstream down / needs_reauth** — `tools/list` tetap menyajikan cache tools terakhir server yang terputus (ditandai `stale` di log UI), dan call-nya dijawab error JSON-RPC ternormalisasi ("upstream unavailable"); `needs_reauth` menyembunyikan tools sampai admin re-auth.

## Permukaan API (ringkas)

- Admin REST (session cookie setelah login): `/api/login`, `/api/mcp-servers` CRUD + test/re-auth, `/api/virtual-mcp` CRUD, `/api/virtual-keys` CRUD (+revoke), `/api/health`.
- MCP inbound: union `/mcp` + `/mcp/sse`; per-slug `/mcp/<slug>` + `/mcp/<slug>/sse`; STDIO bridge via subcommand.
- TLS di-terminate reverse proxy (didokumentasikan); CORS ketat; rate limit endpoint login; OAuth callback memakai public base URL terkonfigurasi (keputusan 6).

## Yang diserahkan ke builder

- Skema tabel SQLite final dan migrasinya, nama kolom grants.
- Struktur crate final, pemilihan library pendukung kecil (config file format: TOML, dsb.).
- Endpoint & template auth entri katalog bawaan (diverifikasi satu per satu saat implementasi).
- Library wildcard spesifik (diusulkan glob standar).
- Detail UI (halaman, komponen, gaya) — konsisten dengan cakupan di atas.

## Kriteria sukses V1

1. Onboard GitHub + Notion + Context7 dari katalog, buat virtual key dengan scope, connect Claude Code → tools terlihat dan callable sesuai scope.
2. Virtual key yang tidak diberi akses ke sebuah server tidak melihat tool-nya sama sekali (tidak hanya ditolak saat call).
3. `fmcp` jalan sebagai single binary dan `docker run`; beta (staging) & stable (main) terbit via CI.

## Risks & mitigasi

1. **`rmcp` 0.9.1 sudah tertinggal (3.x aktif).** Sampling/roots masih tersedia (dibutuhkan relay penuh), SSE masih ada (dibutuhkan inbound/outbound SSE), tapi tidak ada patch upstream. Mitigasi: isolasi seluruh pemakaian SDK di crate `fmcp-mcp` di balik trait internal (`UpstreamConnector`, `InboundServer`) supaya upgrade V2 → 3.x tidak merambat. Jejak upgrade dicatat di `docs/rmcp-upgrade.md` (V2).
2. **SSE inbound 2024-11-05 ditulis sendiri.** Wire format dan lifecycle punya detail (event `endpoint` dulu, `sessionId` di query POST, pembersihan saat stream ditutup). Mitigasi: test integrasi yang memutar ulang urutan event persis seperti contoh resmi; rujukan ke `rmcp` 0.8.5 `sse_server.rs` sebagai acuan perilaku.
3. **Relay server-initiated lintas upstream.** Beberapa upstream meminta sampling/elicitation pada satu session inbound; remap id dan kegagalan client tidak boleh menggantung. Mitigasi: skema id deterministik + test dengan dua upstream mock yang sama-sama meminta sampling.
4. **Katalog bawaan berubah kapan saja.** Endpoint diverifikasi saat implementasi (probe 2026-12-09: notion/canva/github 401, exa 406, context7 400 — semuanya hidup); kanva/notion/github butuh OAuth sehingga tidak bisa diuji tanpa akun. Mitigasi: entri katalog menyimpan `verified_at` dan uji koneksi manual dari UI.
5. **OAuth per server, bukan per user.** Konsekuensi desain: semua key memakai identitas upstream yang sama. Jika nanti dibutuhkan per-user upstream identity, itu perubahan model data (V2).