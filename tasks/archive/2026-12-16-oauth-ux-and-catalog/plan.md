# Implementation Plan: FMCP OAuth UX & Catalog — Global Callback, Automatic DCR, Paste-URL Fallback

## Overview

Menghubungkan MCP server OAuth2 di FMCP hari ini butuh kerja developer: callback URL per-server
(`{public_base_url}/api/mcp-servers/{uuid}/oauth/callback`) yang harus dirakit manual dari UUID,
`client_id` yang wajib diisi dari portal developer provider, dan katalog tanpa Linear/Trello.
Plan ini membalik semuanya: satu callback global `{public_base_url}/api/oauth/callback` yang
mengidentifikasi flow lewat `state`, automatic DCR (RFC 7591) sebagai jalur pertama dengan
credencial manual selalu tersedia, fallback paste-URL untuk sign-in lintas-device, dan dua entri
katalog baru (Linear, Trello) — supaya user normal bisa menambah server OAuth dari katalog dan
langsung sign-in.

Rujukan: `docs/superpowers/specs/2026-12-16-fmcp-oauth-ux-and-catalog-design.md` (spec menang bila
konflik) dan `docs/superpowers/plans/2026-12-16-fmcp-oauth-ux-and-catalog-plan.md` (kontrak
interface per task). Landmark kode diverifikasi ulang di worktree ini pada 2026-12-16.

## Architecture Decisions

- **Callback global + lookup by `state` (spec G1, Approach A).** Registry tetap keyed by server id
  (satu pending flow per server, replace semantics tak berubah); `PendingEntry` membawa `server_id`,
  dan take baru `take_if_state_matches_for_admin(incoming_state, expected_admin)` memindai hash
  SHA-256 state dalam satu lock secara atomik. Clean cutover: route per-server dihapus tanpa alias.
- **`complete_code_flow_by_state(admin, code, state) -> Result<String /*server_id*/>`** menggantikan
  `complete_code_flow` (signature lama dihapus; semua caller dimigrasi di task yang sama supaya
  workspace tetap compile per task).
- **DCR ditulis sendiri, jebakan rmcp dibuang.** `OAuthState::start_authorization` (auth.rs:537)
  memanggil `register_client` internal dengan `token_endpoint_auth_method: "none"` hardcoded dan
  membuang hasilnya menjadi `"mcp-client"`. Implementasi: discover → `validate_discovered_endpoint`
  (token/authorize/registration) → POST RFC 7591 lewat `self.http` yang sudah guarded →
  `configure_client`. Pilihan auth method: `"none"` bila diadvertise/absent, else
  `"client_secret_basic"` bila diadvertise, else DCR unsupported → error manual yang actionable.
- **Persistensi DCR lewat trait baru `ClientConfigBackend`** di `fmcp-mcp::auth` (di samping
  `CredentialBackend` yang sudah ada), diimplementasikan `McpServersRepo` di fmcp-store dan
  di-inject sebagai parameter baru `OAuthFlow::try_with_allowlist`. Crate boundary terjaga:
  fmcp-mcp tetap tidak bergantung ke fmcp-store (`scripts/check-arch.sh` nol pelanggaran).
  Token `CredentialBackend` **tidak** diubah (di luar scope; prod saat ini `InMemoryBackend`,
  state.rs:169 — dicatat, tidak diperbaiki diam-diam).
- **Stored `client_id` selalu menang.** DCR tidak pernah menimpa `client_id` yang tersimpan;
  re-register hanya lewat sinyal eksplisit `clear_oauth2: true` pada update (`ServerInput`).
  Form edit yang menghilangkan `auth` (secret kosong) **tidak** pernah dianggap clear.
- **`POST /api/oauth/complete` authenticated** memakai completion path yang sama persis dengan
  callback HTTP, terikat admin pemanggil (initiator). Provider `error` param → 400 tanpa konsumsi
  flow; flow salah/kedaluwarsa → pesan aman generik. Completion memicu
  `apply_change(Change::Updated)` untuk server enabled (gagal → `saved_not_applied`, bukan sukses palsu).
- **Katalog hanya data.** Linear + Trello sebagai entri `oauth2_code` dengan template kosong;
  tidak ada hardcoding provider di flow OAuth; Figma sengaja di-skip. Trait `OAuth2Auth.client_id`
  mendapat `#[serde(default)]` agar row canva/notion lama (tanpa blok `oauth2`) tetap usable
  tanpa migrasi.
- **UI: dialog, bukan redirect tab.** Authorize membuka `DialogShell`: link sign-in tab baru,
  input paste-URL, URL callback global + copy. Base URL dibangun dari helper yang sudah ada
  (`resolveBaseUrl` di `ui/src/lib/connect.ts` atas `public_base_url` dari `/api/me`), bukan helper baru.

## Dependency Graph

```mermaid
graph TD
    T1[T1 State-keyed registry + global callback URL] --> T2[T2 DCR core: client resolution]
    T1 --> T4[T4 HTTP cutover: global callback + paste-complete]
    T2 --> T3[T3 DCR persistence + wiring]
    T3 --> T4
    T1 -.-> T5[T5 Validation + clear_oauth2]
    T2 -.-> T5
    T3 --> T6[T6 UI dialog + form surfaces]
    T5 --> T6
    T4 --> T6
    T5 --> T7[T7 Catalog Linear/Trello]
    T6 --> T8[T8 Gate + smoke]
    T7 --> T8
    T4 --> T8
```

Keterangan graph:

- T1 → T2: DCR butuh `callback_url()` global sebagai `redirect_uris` registrasi.
- T1, T3 → T4: handler HTTP butuh `complete_code_flow_by_state` (T1) dan `OAuthFlow` yang sudah
  ter-wire `ClientConfigBackend` (T3) agar authorize via API benar-benar DCR.
- T2 → T3: trait + `resolve_client_config` (T2) baru bisa diimplementasikan `McpServersRepo`
  dan di-wire di `state.rs`/`main.rs` (T3).
- T1, T2 → T5 (soft): validasi longgar (`client_id` opsional) aman segera setelah registry/DCR core,
  tetapi dipasang sebelum T7 karena seeder katalog menghasilkan record tanpa `client_id`.
- T4, T5 → T6: dialog UI butuh `POST /api/oauth/complete` (T4) dan field `clear_oauth2` (T5).
- T6, T7, T4 → T8: gate penuh + smoke live butuh seluruh jalur pengguna terhubung.

## Task List

### Phase 1: Foundation — registry by state

- [ ] Task 1: State-keyed pending registry + global callback URL (fmcp-mcp)

### Checkpoint: Foundation

- [ ] `cargo test -p fmcp-mcp --test auth` hijau; authorize URL membawa `redirect_uri` global
- [ ] Wrong-admin/wrong-state tetap tidak membakar pending flow (invariant lama, API baru)
- [ ] Review dengan human sebelum Phase 2

### Phase 2: Core — automatic DCR

- [ ] Task 2: DCR core di fmcp-mcp — client resolution manual/DCR, trait `ClientConfigBackend`, jebakan `start_authorization` dibuang
- [ ] Task 3: Persistence DCR di fmcp-store + wiring `state.rs`/`main.rs`

### Checkpoint: Core

- [ ] `cargo test -p fmcp-mcp --test auth` + store round-trip hijau; `register_count` membuktikan DCR/manual
- [ ] Registration endpoint di host metadata berbahaya ditolak sebelum payload dikirim (trap = 0)
- [ ] `sh scripts/check-arch.sh` nol `rmcp::` di luar fmcp-mcp

### Phase 3: Exposure — HTTP, validasi, katalog, UI

- [ ] Task 4: HTTP cutover — `GET /api/oauth/callback` + `POST /api/oauth/complete`, route lama dihapus
- [ ] Task 5: Validasi `oauth2_code` dilonggarkan + sinyal eksplisit `clear_oauth2`
- [ ] Task 6: UI authorize dialog (paste-URL) + permukaan callback URL di form
- [ ] Task 7: Katalog Linear + Trello (6 → 8 entri)

### Checkpoint: Exposure

- [ ] Test oauth_routes/admin_routes/catalog/UI hijau; route lama 404; paste-complete wrong-admin aman 4xx dan flow selamat
- [ ] Blank secret di edit form tidak menghapus stored client; hanya clear eksplisit yang menghapus

### Phase 4: Proof

- [x] Task 8: Full gate (`check:task` + `check:full`) + live smoke callback & paste-URL

### Checkpoint: Complete

- [ ] Semua acceptance T1–T7 terpenuhi; coverage changed-lines ≥ 80%
- [ ] Smoke: sign-in tab baru reconnect tanpa restart; paste-URL lintas-device berhasil
- [ ] Review dengan human sebelum merge; tanpa push/merge tanpa izin eksplisit terpisah

Detail per task (acceptance criteria, verification, dependencies, files, scope) ada di `tasks/todo.md`.

## Risks and Mitigations

| Risk | Impact | Mitigation |
|------|--------|------------|
| rmcp 0.9.1 `configure_client` ternyata butuh metadata internal terisi setelah `start_authorization` dibuang | High | Verifikasi sumber vendored 0.9.1 di T2 sebelum implementasi; jalur satu-satunya tetap discover → validate → `configure_client`; gagal total → STOP & lapor |
| Registration endpoint hasil discovery menunjuk host internal (SSRF) | High | `validate_discovered_endpoint` untuk registration **sebelum** POST apa pun (T2); test trap-counter = 0 |
| Admin kedua / state tebakan membakar pending flow orang lain | High | Take atomik satu lock + cek admin + hash konstan-waktu (T1); test wrong-admin flow-stays-alive di T1 & T4 |
| DCR loop: re-register tiap authorize/refresh | Med | Stored `client_id` selalu menang; persist sebelum flow dimulai (T2/T3); test `register_count == 1` lalu 0 |
| Edit form blank-secret tidak sengaja me-clear stored client | Med | `clear_oauth2` hanya dari tombol Clear eksplisit; `auth` omitted ≠ clear (T5 + T6, dua test penjaga) |
| Metadata Trello 503 saat probe implementasi | Low | `verified_at` di-stamp dari probe nyata; DCR dicoba, manual fallback tetap jalan (T7) |
| Coverage < 80% karena wiring/route baru | Med | Test terarah per task (auth routes, store round-trip, UI unit/component); coverage diukur eksplisit di T8 |

## Open Questions

Tidak ada yang memblokir. Keputusan yang sudah diambil owner (spec 2026-12-16): callback global
satu URL + cutover bersih tanpa alias; DCR automatic-first dengan manual selalu didukung; paste-URL
fallback authenticated; Figma di-skip. Dua hal sengaja tidak dipin di plan ini dan diputuskan
builder dalam batas invariant spec: (1) detail urutan rmcp-internal di T2, (2) apakah dialog
authorize auto-close saat completion terjadi di tab lain — baseline polling status sudah cukup,
auto-close bersifat opsional.

## Parallelization Opportunities

- **Aman paralel:** T7 (katalog, data murni) setelah T5; penulisan test UI T6 setelah kontrak T4/T5 beku.
- **Harus sekuensial:** T1 → T2 → T3 → T4 → T6 (rantai `OAuthFlow` → route → dialog).
- **Perlu koordinasi:** T4 ↔ T6 berbagi kontrak `POST /api/oauth/complete`; T2 ↔ T3 berbagi trait
  `ClientConfigBackend` — definisikan di T2, implementasikan di T3.
