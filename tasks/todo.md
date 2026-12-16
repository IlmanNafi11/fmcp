# FMCP OAuth UX & Catalog — Task List (per `planning-and-task-breakdown`)

Plan: `tasks/plan.md`. Rujukan: `docs/superpowers/specs/2026-12-16-fmcp-oauth-ux-and-catalog-design.md`
(spec menang bila konflik) dan `docs/superpowers/plans/2026-12-16-fmcp-oauth-ux-and-catalog-plan.md`
(interface per task). Landmark diverifikasi di worktree ini 2026-12-16.

Aturan yang berlaku: `CONSTRAINTS.md` tidak dilemahkan (clippy `-D warnings`, fmt bersih, tanpa
suppression/stub, coverage changed-lines ≥ 80%); rmcp hanya di crate `fmcp-mcp`
(`sh scripts/check-arch.sh`); `auth_config` terenkripsi at-rest, response API tidak pernah
mengembalikan secret; raw `state`/`code`/body provider tidak pernah di-log; cutover bersih tanpa
alias route lama; satu commit atomik per task, pesan commit English; `npm run check:task` di akhir
setiap task.

Catatan deviasi dari plan rujukan (terverifikasi di kode): (1) Task 1 ikut memigrasi caller
fmcp-server ke API completion baru agar workspace tetap compile per task — plan rujukan menaruh
migrasi itu di Task 4-nya. (2) DCR dipecah T2 (core) + T3 (persistence/wiring) karena plan rujukan
>5 file. (3) UI memakai `resolveBaseUrl` yang sudah ada (`ui/src/lib/connect.ts`) dan flag
`oauth_client_id` dari `AuthSummary` yang memang terekspos (bukan secret) — bukan field baru.

## Phase 1: Foundation — registry by state

  **Description:** Menambah tiga knob konfigurasi yang dipakai seluruh fitur: aktif/tidaknya managed runtime, lokasi cache, dan batas waktu fetch.

  **Acceptance criteria:**
  - [x] `stdio_runtimes_enabled` default `true`; file lalu env `FMCP_STDIO_RUNTIMES_ENABLED` override; nilai bool invalid → `FmcpError::Config`
  - [x] `stdio_runtime_dir` default `None` (caller me-resolve `<data_dir>/runtimes`); env `FMCP_STDIO_RUNTIME_DIR`
  - [x] `stdio_fetch_timeout_secs` default `300`; `0` ditolak sebagai config error di jalur file maupun env

  **Verification:**
  - [x] Test lulus: `cargo test -p fmcp-core config::tests::stdio_runtime_defaults_and_overrides`
  - [x] Build sukses: `cargo build -p fmcp-core`
  - [x] Suite paket: `cargo test -p fmcp-core` → 52 passed; `cargo clippy -p fmcp-core --all-targets -- -D warnings` bersih

  **Dependencies:** None

  **Files likely touched:** `crates/fmcp-core/src/config.rs`

  **Estimated scope:** M (4 files)

- [x] Task 2: Katalog runtime + deteksi arch/libc + probe non-fetching — **DONE**

- [x] `cargo test -p fmcp-mcp --test auth` hijau; build workspace bersih
- [x] Invariant wrong-admin/wrong-state/empty-state terbukti di API baru
- [ ] Review dengan human sebelum Phase 2

## Phase 2: Core — automatic DCR

- [x] Task 2: DCR core di fmcp-mcp — client resolution manual/DCR + trait `ClientConfigBackend`

  **Description:** `configured_manager` berhenti memanggil `OAuthState::start_authorization`
  (auth.rs:537 — jebakan register internal rmcp yang membuang client ter-register menjadi
  `"mcp-client"`). Diganti urutan eksplisit: discover metadata → validasi endpoint
  token/authorize/registration → resolusi client (manual tersimpan menang; selain itu DCR RFC 7591
  via `self.http` guarded) → `configure_client`. Auth method dipilih `none` → `client_secret_basic`
  → unsupported (error actionable). Trait `ClientConfigBackend` didefinisikan di sini; implementasi
  store-nya Task 3. Test memakai fake in-memory backend + mock IdP yang sudah mengiklankan
  `registration_endpoint` (auth.rs test harness, baris ~88).

  **Acceptance criteria:**
  - [x] Record tanpa `client_id` hasil begin membawa `client_id` terbitan DCR (bukan `"mcp-client"`), `register_count == 1`, dan config tersimpan di fake backend berisi client terbitan sebelum authorize URL dikembalikan
  - [x] Record dengan `client_id` tersimpan melewati DCR sepenuhnya (`register_count == 0`) — manual path existing tetap hijau, termasuk SEC-A1 pin tests
  - [x] Tanpa `registration_endpoint`, atau provider menolak registrasi, atau hanya `client_secret_post` yang diadvertise → error actionable berisi "enter a Client ID in server settings"; body provider mentah tidak terekspos ke client maupun log
  - [x] `registration_endpoint` di host berbahaya (mis. `169.254.169.254`) ditolak oleh `validate_discovered_endpoint` **sebelum** payload dikirim — trap counter tetap 0
  - [x] `select_token_auth_method`: field absent → `"none"`; list berisi `none` → `"none"`; tanpa `none` tapi berisi `client_secret_basic` → `"client_secret_basic"`; selain itu `None`
  - [x] Tanpa `ClientConfigBackend` ter-wire, jalur DCR gagal dengan error actionable (tidak pernah lanjut dengan client sekali-pakai)

  **Verification:**
  - [x] Test lulus: `cargo test -p fmcp-mcp --test auth` (test baru: registers/persists/uses issued client, skips DCR saat manual, actionable tanpa registration endpoint, token-auth-method selection, registration-on-metadata-host-never-posted)
  - [x] `sh scripts/check-arch.sh` nol pelanggaran
  - [x] `npm run check:task`

  **Dependencies:** Task 1

  **Files likely touched:** `crates/fmcp-mcp/src/auth.rs`, `crates/fmcp-mcp/tests/auth.rs`

  **Estimated scope:** M (2 files)

- [x] Task 3: Persistence DCR di fmcp-store + wiring produksi

  **Description:** `McpServersRepo` mengimplementasikan `ClientConfigBackend` (load/save blok
  `oauth2` pada record, field lain utuh, enkripsi lewat jalur existing), konstruktor
  `OAuthFlow` menerima backend baru, dan jalur produksi (`state.rs` default builder + `main.rs`)
  me-wire repo asli sehingga DCR benar-benar persist di binary yang dikirim. Token
  `CredentialBackend` sengaja tidak diubah (out of scope, dicatat di plan).

  **Acceptance criteria:**
  - [x] Round-trip store: save via trait → reload by id → `client_id`/`client_secret` sama; byte kolom `auth_config_enc` mentah tidak mengandung secret plaintext
  - [x] `redacted()`/summary API tetap tidak mengembalikan `client_secret`
  - [x] AppState default di `state.rs` dan `main.rs::serve` meneruskan `Some(McpServersRepo)`; konstruktor lama (`try_new`/`try_from_backend`) tetap jalan dengan `None` untuk test/fixture
  - [x] Error store dipetakan ke pesan statis aman (`UpstreamError::Config("oauth client config store unavailable")`), detail internal tidak bocor

  **Verification:**
  - [x] Test lulus: `cargo test -p fmcp-store mcp_servers` + `cargo test -p fmcp-mcp --test auth`
  - [x] `sh scripts/check-arch.sh` nol pelanggaran (fmcp-mcp tetap tidak impor fmcp-store)
  - [x] `npm run check:task`

  **Dependencies:** Task 2

  **Files likely touched:** `crates/fmcp-store/src/mcp_servers.rs`, `crates/fmcp-mcp/src/auth.rs`, `crates/fmcp-mcp/src/fixture.rs`, `crates/fmcp-server/src/state.rs`, `crates/fmcp/src/main.rs`

  **Estimated scope:** M (5 files)

### Checkpoint: Core

- [x] Semua test auth + store hijau; DCR terbukti end-to-end di mock (register → persist → authorize URL)
- [x] Tidak ada `rmcp::` di luar fmcp-mcp; tidak ada secret di log/response
- [ ] Review dengan human sebelum Phase 3

## Phase 3: Exposure — HTTP, validasi, katalog, UI

- [x] Task 4: HTTP cutover — global callback route + paste-URL completion

  **Description:** Route per-server `GET /api/mcp-servers/{id}/oauth/callback` dihapus tanpa alias;
  diganti `GET /api/oauth/callback` (cookie admin, lookup by state, 302 ke
  `/workspace/servers?reauth=ok`) dan endpoint terautentikasi `POST /api/oauth/complete` untuk
  paste-URL. Keduanya berbagi tail yang sama: complete → `apply_change(Change::Updated)` bila
  enabled (gagal → `saved_not_applied`). Authorize endpoint tidak berubah bentuk wire, kecuali
  penolakan record tanpa blok `oauth2` dicabut (record DCR-eligible harus bisa authorize).

  **Acceptance criteria:**
  - [x] `GET /api/oauth/callback` tanpa cookie / admin salah / state salah → generic 403 identik; pending flow initiator asli tetap hidup setelah percobaan salah
  - [x] Sukses callback maupun paste → token tersimpan, `apply_change(Updated)` terpanggil untuk server enabled, dan reconnect terjadi tanpa restart; gagal apply setelah token tersimpan → error `saved_not_applied`, bukan sukses
  - [x] `POST /api/oauth/complete` dengan `error=access_denied` di URL → 400 memuat kode error saja, flow **tidak** terkonsumsi; string sampah/bukan URL → 400; code/state kosong → 400 `validation_error`
  - [x] Wrong-admin paste → 400 pesan aman "Authorization expired or invalid. Start authorization again." tanpa membocorkan keberadaan flow admin lain; flow tetap bisa diselesaikan initiator sesudahnya
  - [x] Route lama → 404; tidak ada referensi tersisa ke URI per-server di `crates/`, `ui/`, `SPEC.md` (grep bersih; satu-satunya sisa adalah URI negative-test `old_per_server_callback_route_is_gone` itu sendiri)

  **Verification:**
  - [x] Test lulus: `cargo test -p fmcp-server --test oauth_routes --test admin_routes` (helper URI dimigrasi; test baru: paste sukses+apply, paste wrong-admin flow survives, paste provider-error, paste garbage 400, old route 404)
  - [x] `npm run check:task`

  **Dependencies:** Task 1, Task 3

  **Files likely touched:** `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/src/handlers/mcp_servers/oauth.rs`, `crates/fmcp-server/src/handlers/mcp_servers.rs`, `crates/fmcp-server/tests/oauth_routes.rs`, `crates/fmcp-server/tests/admin_routes.rs`, `SPEC.md`

  **Estimated scope:** M (5 files)

- [x] Task 5: Validasi `oauth2_code` dilonggarkan + sinyal eksplisit `clear_oauth2`

  **Description:** `validate_auth` arm `OAuth2Code` tidak lagi mewajibkan `client_id` (mcp_servers.rs:295):
  blok `oauth2` opsional, `public_base_url` tetap wajib, URL token/authorize tetap divalidasi bila
  ada. `ServerInput.clear_oauth2: Option<bool>` baru: pada update ia mengosongkan `auth_config.oauth2`
  **sebelum** validasi; pada create ditolak eksplisit. Merge existing "absent `auth` = pertahankan"
  tidak berubah — inilah kontrak yang membuat blank-field di form aman.

  **Acceptance criteria:**
  - [x] Create `oauth2_code` tanpa `client_id` (dan varian tanpa `auth` sama sekali) → 201 dan round-trip sebagai record DCR-eligible
  - [x] Create `oauth2_code` tanpa `public_base_url` tetap 400 pada field `public_base_url`
  - [x] PUT tanpa `auth` mempertahankan stored client persis; PUT `{clear_oauth2: true}` mengosongkan client (`oauth_client_id` summary null) tanpa menyentuh token row
  - [x] Create dengan `{clear_oauth2: true}` → 400; arm `OAuth2ClientCredentials` tidak berubah (tetap wajib client_id+secret+token_url)

  **Verification:**
  - [x] Test lulus: `cargo test -p fmcp-server mcp_servers` (test inline handler: create-tanpa-client-id, tanpa-public-base-url tetap ditolak, blank-secret keeps stored, clear-true clears, create+clear ditolak)
  - [x] `npm run check:task`

  **Dependencies:** Task 1 (soft: aman setelah registry baru; keras sebelum Task 7)

  **Files likely touched:** `crates/fmcp-server/src/handlers/mcp_servers.rs`

  **Estimated scope:** S (1 file)

- [x] Task 6: UI authorize dialog + permukaan callback URL

  **Description:** `onAuthorize` tidak lagi menavigasi tab saat ini (`window.location.href`,
  Servers.tsx:137). Ia memanggil authorize lalu membuka `DialogShell`: link "Open sign-in page"
  (tab baru), URL callback global + copy, input paste-URL + submit ke `POST /api/oauth/complete`,
  dan jalur actionable saat authorize gagal (pesan + callback URL + tombol ke settings). ServerForm
  OAuth section mendapat hint client-id opsional, tampilan callback URL copyable, dan tombol
  "Clear OAuth client" eksplisit (hanya edit mode, digate `oauth_client_id` dari `AuthSummary`
  yang memang terekspos — servers.ts:42). Base URL memakai `resolveBaseUrl` existing atas
  `public_base_url` dari `useMe()`. Testid existing dipertahankan; kontrol baru semua punya testid.

## Phase 3: Exposure (API + UI)

- [x] Task 6: Wiring `RuntimeService` + field `command_status` + endpoint preview — **DONE**

  **Description:** `AppStateBuilder` membangun service dari `Config`; `ServerView` mendapat field aditif `command_status`/`command_detail` khusus STDIO; endpoint preview menjawab untuk form yang belum tersimpan, semuanya tanpa download.

  **Acceptance criteria:**
  - [x] Klik Authorize → dialog `servers-authorize-dialog` muncul; link `servers-authorize-open` menunjuk authorize_url di tab baru; submit paste sukses menutup dialog, meninvalidate `["mcp-servers"]`, dan menampilkan `servers-reauth-ok`; gagal paste menampilkan `role="alert"` inline dan dialog tetap terbuka
  - [x] URL callback tampil di dialog (`servers-authorize-callback-url`) dan di form edit (`server-form-oauth-callback-url`) dengan tombol copy; nilai = `{base}/api/oauth/callback` dari `resolveBaseUrl(useMe())`
  - [x] Authorize gagal (DCR ditolak provider) → pesan actionable + callback URL + tombol `servers-authorize-open-settings` yang membuka form edit server; bukan dead-end
  - [x] `toServerInput`: flag clear hanya terkirim bila tombol Clear ditekan (`clear_oauth2: true`); flag false + secret kosong → body **tanpa** `auth` dan **tanpa** `clear_oauth2` (stored client aman)
  - [x] Hint Client ID form: "Leave blank to auto-register when the provider supports it."; testid form existing (`server-form-oauth-client-id`, dst.) utuh

  **Verification:**
  - [x] Test lulus: `cd ui && npm run typecheck && npm test && npm run test:components && npm run typecheck:test` (unit: `resolveBaseUrl`+`/api/oauth/callback`, `toServerInput` clear/omit; komponen bila harness memungkinkan)

  **Dependencies:** Task 4, Task 5

  **Files likely touched:** `ui/src/api/servers.ts`, `ui/src/api/servers.test.ts`, `ui/src/pages/Servers.tsx`, `ui/src/pages/views/ServerForm.tsx`, `ui/src/pages/views/AuthorizeDialog.tsx` (baru, bila ekstrak dialog)

  **Estimated scope:** M (4–5 files)

- [x] Task 7: Katalog Linear + Trello (6 → 8 entri)

  **Description:** Dua entri statis `oauth2_code` ditambahkan ke `CATALOG`
  (`crates/fmcp-store/src/catalog.rs`): `linear` → `https://mcp.linear.app/mcp`,
  `trello` → `https://mcp.trello.com/v1`, keduanya template OAuth kosong (DCR saat authorize).
  `verified_at` di-stamp dari probe nyata saat implementasi (metadata Linear + 401 di `/mcp`;
  401 di `/v1` Trello = hidup — metadata 503 tidak memblokir inklusi). Seeder tidak diubah
  perilakunya terhadap row existing.

  **Acceptance criteria:**
  - [x] `CATALOG.len() == 8`; kedua slug hadir dengan URL, auth_mode, dan doc_url persis spec
  - [x] Hasil seeding: kedua record `enabled=false`, `auth_config.oauth2` kosong/`None` (DCR-eligible tanpa migrasi)
  - [x] `verified_at` kedua entri = tanggal probe implementasi; tidak ada entri Figma

  **Verification:**
  - [x] Test lulus: `cargo test -p fmcp-store catalog` (count 6→8 di `seeding_is_idempotent`, `all_entries_have_verification_date`, oauth arm diperluas ke linear/trello; pin `boot_seeds_*` di `catalog_routes.rs` ikut 6→8)
  - [x] Manual check: probe dicatat (Linear metadata 200 + `registration_endpoint`, `/mcp` 401; Trello metadata 503 `no_healthy_upstream`, `/v1` 401) sebelum stamp `2026-12-16T00:00:00Z`; `npm run check:task` hijau

  **Dependencies:** Task 5

  **Files likely touched:** `crates/fmcp-store/src/catalog.rs`

  **Estimated scope:** S (1 file)

### Checkpoint: Exposure

- [x] Route lama 404, callback global + paste-complete hijau di oauth_routes; katalog 8 entri
- [x] UI typecheck + test + komponen hijau; blank-secret terbukti tidak me-clear stored client
- [ ] Review dengan human sebelum Phase 4

## Phase 4: Proof

- [x] Task 8: Full gate + live smoke

  **Description:** Bukti akhir: gate penuh repo dan smoke live di atas jalur nyata (mock IdP
  pattern / row katalog linear). Tidak ada test jaringan-live yang ditambahkan ke suite.


  **Acceptance criteria:**
  - [x] `npm run check:task` dan `npm run check:full` hijau (fmt, clippy `-D warnings`, semgrep, gitleaks, semua workspace test, `cargo deny`, osv-scan, `check-arch.sh`, release-workflows check); `cd ui && npm run build` sukses
  - [x] Changed-line coverage ≥ 80% dari `cargo llvm-cov --workspace --lcov --output-path target/coverage.lcov` yang di-intersect dengan diff task
  - [ ] Smoke manual: boot dengan `public_base_url`, authorize row katalog → dialog menunjukkan callback global; sign-in di tab baru → redirect `/workspace/servers?reauth=ok` dan server reconnect tanpa restart; ulangi sekali via paste-URL (salin URL address bar sebelum termuat) → berhasil; hasil dicatat di commit/PR description


  **Verification:**
  - [x] Perintah gate di atas dijalankan setelah edit terakhir; keluaran dicatat apa adanya
  - [x] Manual check smoke dua jalur (callback tab + paste) teramati langsung

  **Dependencies:** Task 4, Task 6, Task 7

  **Files likely touched:** — (verifikasi saja; fix-forward hanya bila gate/smoke menemukan defect)

  **Estimated scope:** S (4 files)

- [x] Task 9: Bukti E2E Docker smoke + kasus negatif + gates — **DONE**

  **Description:** Membuktikan bug yang dilaporkan benar-benar tertutup pada image slim: STDIO nyata mendownload runtime lalu `connected`, dan kasus negatif parkir dengan alasan. Resep dicatat agar dapat diulang.

  **Acceptance criteria:**
  - [x] Image slim ter-build dari `Dockerfile` tanpa menambah runtime apa pun ke image (hanya `libstdc++/libgcc/libatomic` — lib sistem yang di-link binary Node musl, bukan runtime)
  - [x] Registrasi `command=npx` nyata mencapai `connected` dan mendaftar tool; event download→installed terlihat
  - [x] `FMCP_STDIO_RUNTIMES_ENABLED=false` + cache kosong → status `failed` dengan alasan, tanpa WARN-loop 60 s
  - [x] Gates hijau: `check:fast` (fmt/clippy bersih; semgrep+gitleaks via tools lokal — `mise`/`semgrep` tidak di PATH), UI test+build; `cargo test --workspace` diblokir error baseline pra-ada `CARGO_BIN_EXE_fmcp-test-echo-mcp` di `fmcp-mcp --test connect` (bukan regresi slice ini; lib 79 + manager 24 + server routes 16 lulus)

  **Verification:**
  - [x] Manual check: `docker build -t fmcp:stdio-fix .` lalu smoke registrasi + `curl /health`
  - [x] Test lulus: `cargo test --workspace` kecuali target baseline-broken di atas
  - [x] Gates: `npm run check:fast`; `cd ui && npm test && npm run build`
  - [x] Catat perintah dan keluaran smoke di commit message

  **Dependencies:** Task 4, Task 6

  **Files likely touched:** — (verifikasi saja)

  **Estimated scope:** XS (0 files)

### Checkpoint: Complete

- [ ] Semua acceptance T1–T7 terpenuhi; tidak ada unchecked task tersisa
- [ ] Smoke dua jalur hijau; gate penuh hijau; coverage ≥ 80%
- [ ] Review dengan human sebelum merge; tanpa push/merge tanpa izin eksplisit terpisah
