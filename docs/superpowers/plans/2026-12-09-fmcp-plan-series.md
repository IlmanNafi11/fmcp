# FMCP V1 — Plan Series

**Spec:** `docs/superpowers/specs/2026-12-09-fmcp-design.md` (disetujui)

V1 dipecah menjadi 4 rencana karena tiap bagian menghasilkan software yang bisa dipakai & diuji sendiri. Urutannya mengikuti dependensi; setiap rencana hanya bergantung pada rencana di atasnya.

| # | Plan | Menghasilkan | Bergantung pada |
|---|------|--------------|-----------------|
| 01 | Foundations & admin auth | Binary `fmcp` yang boot, SQLite, enkripsi secrets, `admin create`, login/logout/me, `/health`, CI | — |
| 02 | Upstream MCP registry & katalog | CRUD MCP server (3 transport, semua mode auth), koneksi + discovery tools, health/reconnect, re-auth OAuth, 6 entri katalog | 01 |
| 03 | Virtual MCP, virtual key, inbound server | Model grants + matcher, union & per-slug, Streamable HTTP + SSE + STDIO bridge, relay server-initiated, abstraksi error client | 02 |
| 04 | Admin UI, packaging, rilis | Web UI (login, server, virtual MCP, key, log), UI di-embed, Docker, Makefile penuh, CI rilis beta/stable | 03 |

## Kontrak antar rencana

Plan 01 menetapkan dan tidak boleh diubah tanpa memperbarui rencana lain:

- Workspace crates: `fmcp` (bin), `fmcp-core` (config, error, crypto), `fmcp-store` (SQLite), `fmcp-auth` (password, session, nanti virtual key), `fmcp-server` (axum app), `fmcp-mcp` (MCP; dibuat di plan 03).
- `fmcp_core::error::FmcpError` + `ApiError` (bentuk body `{"error":{"code","message"}}`) — semua handler memakai ini.
- `AppState { db: SqlitePool, cfg: Arc<Config>, crypto: Arc<Crypto>, throttle: Arc<LoginThrottle> }` — plan 02–04 menambah field lewat `AppStateBuilder`, bukan mengubah struct.
- Nama cookie sesi `fmcp_session`, tabel `sessions`, tabel `admin_users`, tabel `app_meta`.
- Migrasi SQL berurutan di `crates/fmcp-store/migrations/NNNN_*.sql`; plan berikut menambah file baru, tidak menyunting yang lama.
- Config: `fmcp.toml` + env `FMCP_*`; `public_base_url` wajib untuk OAuth (plan 02).

## Titik yang sengaja ditunda ke rencana berikut

- Semua pemakaian `rmcp` (plan 03; plan 02 memakainya untuk koneksi upstream — lihat catatan di plan 02 nanti).
- UI (plan 04). Plan 01–03 hanya API; UI tidak boleh memaksa perubahan bentuk API.
- Docker & release channel (plan 04).