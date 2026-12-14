# FMCP STDIO Runtime — Task List (per `planning-and-task-breakdown`)

Plan: `tasks/plan.md`. Rujukan: `docs/superpowers/specs/2026-12-14-fmcp-stdio-runtime-design.md` (spec menang bila konflik) dan `docs/superpowers/plans/2026-12-14-fmcp-stdio-runtime-plan.md` (interface/aset/checksum).

Aturan yang berlaku: `CONSTRAINTS.md` tidak dilemahkan; tanpa suppression comment, stub, atau test yang di-skip; detail upstream hanya ke tracing (event/API hanya kode stabil); dependensi baru ter-pin exact dan `cargo deny` hijau; unit test tidak menyentuh jaringan.

## Phase 1: Foundation

- [x] Task 1: Config keys untuk runtime cache — **DONE, commit `c48f720`**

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

  **Estimated scope:** S (1 file)

- [x] Task 2: Katalog runtime + deteksi arch/libc + probe non-fetching — **DONE**

  **Description:** Modul `connect::runtime` yang memegang katalog ter-pin (node/uv/bun dengan URL dan SHA-256 per `(arch, libc)`), deteksi arch+libc host, pemetaan nama launcher ke runtime, dan probe `check_command` yang melaporkan `host`/`managed`/`missing` tanpa pernah mengunduh.

  **Acceptance criteria:**
  - [x] Katalog ter-pin persis spec: node `26.15.0`, uv `0.13.15`, bun `1.4.5`; setiap aset punya URL `https://` resmi + SHA-256 64 heksadesimal + host allowlist + format arsip
  - [x] Tidak ada entri node `aarch64`+`musl` (upstream tidak menyediakannya); tidak ada entri deno (gnu-only)
  - [x] `runtime_for_command` memetakan `npx`/`npm`/`node`→node, `uv`/`uvx`/`python`/`python3`→uv, `bun`/`bunx`→bun; command ber-`/` atau nama tak dikenal → `None`
  - [x] `check_command` melaporkan `managed` hanya bila `.ok` + launcher ada di cache; `host` bila ada di `PATH`; selain itu `missing` dengan detail terkurasi yang menyebut command/runtime/versi dan menyebut celah `(arch, libc)` bila asetnya tidak ada — tanpa OS error mentah dan tanpa panggilan fetch
  - [x] `RuntimeService::host_only()` tersedia sebagai default aman untuk test/bench

  **Verification:**
  - [x] Test lulus: `cargo test -p fmcp-mcp --lib connect::runtime` → 10 passed
  - [x] Build sukses: `cargo build -p fmcp-mcp`
  - [x] Manual check: `check_command("npx")` pada host musl tidak pernah menyentuh jaringan (fetcher belum ada di tipe ini)

  **Dependencies:** Task 1

  **Files likely touched:** `crates/fmcp-mcp/src/connect/runtime.rs` (create), `crates/fmcp-mcp/src/connect.rs` (modul), test di file yang sama

  **Estimated scope:** M (3 files)

### Checkpoint: Foundation

- [ ] Test T1 dan T2 hijau; build bersih
- [ ] Katalog ter-pin persis spec, termasuk tidak adanya entri arm64-musl Node dan tidak adanya deno
- [x] Review dengan human sebelum Phase 2 — APPROVED 2026-12-14

## Phase 2: Core Runtime

- [x] Task 3: Download + verifikasi + ekstraksi + install atomik — **DONE**

  **Description:** Pipeline yang mengambil arsip resmi, memverifikasi SHA-256, mengekstrak dengan penolakan traversal/oversize, dan memasangnya secara atomik (`.tmp` → verify → ekstrak → `.ok` → rename) di bawah satu lock proses, sehingga N server yang connect bersamaan memicu satu download.

  **Acceptance criteria:**
  - [ ] Dependensi baru ter-pin exact (`tar`, `flate2`, `xz2`, `zip`); `cargo deny check` hijau; bila `zip` gagal lisensi → Bun dibuang dari katalog, `deny.toml` tidak disentuh
  - [ ] Concurrent first-connect (dua `ensure_runtime` paralel) memicu tepat satu panggilan fetcher dan menghasilkan satu pohon terpasang ber-`.ok`
  - [ ] Checksum mismatch / unduhan rusak meninggalkan direktori tanpa `.ok` sehingga `check_command` tetap `missing`
  - [ ] Ekstraksi menolak entri path absolut dan `..` sebelum menulis apa pun; total ukuran ekstraksi dibatasi
  - [ ] Fetcher adalah trait ter-injeksi; test memakai arsip kecil buatan sendiri, tanpa jaringan
  - [ ] Spike tervalidasi: shim `python3` via uv menyelesaikan handshake STDIO di musl x64; gagal → STOP & lapor sebelum wiring

  **Verification:**
  - [ ] Test lulus: `cargo test -p fmcp-mcp connect::runtime::fetch`
  - [ ] Dependency gate: `cargo deny check`
  - [ ] Manual check: hasil spike tercatat di commit message (perintah + keluaran handshake)

  **Dependencies:** Task 2

  **Files likely touched:** `Cargo.toml`, `crates/fmcp-mcp/Cargo.toml`, `crates/fmcp-mcp/src/connect/runtime/mod.rs`, `crates/fmcp-mcp/src/connect/runtime/fetch.rs`

  **Estimated scope:** M (4 files)

- [x] Task 4: Resolve sebelum spawn + environment child terkelola

  **Description:** Connector STDIO me-resolve command sebelum `Command::new` (path → host `PATH` → cache terkelola → fetch → `Config`), memetakan spawn yang gagal ke `Config`, dan menyiapkan environment child: prepend `bin/` runtime terkelola ke `PATH`, `HOME`/`TMPDIR` per-server untuk spawn terkelola saja, dengan record env tetap menang dan whitelist tidak berubah.

  **Acceptance criteria:**
  - [x] Command hasil resolusi host menjaga environment persis hari ini (tanpa per-server home, `PATH` apa adanya) — binary mode tidak berubah perilakunya
  - [x] Spawn terkelola: `PATH` diawali `bin/` runtime, `HOME`/`TMPDIR` menunjuk `stdio-homes/<server_id>/` (+ `tmp/` dibuat); record env tetap menang; `FMCP_SECRET_KEY` tidak pernah ada di env child
  - [x] Tidak pernah jatuh ke spawn nama bare setelah resolusi gagal; kegagalan resolusi/spawn → `UpstreamError::Config` dengan detail yang menyebut command
  - [x] `RuntimeService` dapat dijangkau dari semua jalur connect (`Connector::connect_with`, `stdio::connect_wrapped`, `connect_with_oauth`, `session`, `call_probe`), dengan `host_only()` sebagai default `UpstreamManager::new` agar test/bench tak pernah fetch
  - [x] `cargo test -p fmcp-mcp` hijau setelah call site di-thread (bench dan `tests/connect.rs` memakai `None`)

  **Verification:**
  - [x] Test lulus: `cargo test -p fmcp-mcp connect::stdio`
  - [x] Suite paket: `cargo test -p fmcp-mcp`
  - [x] Build sukses: `cargo build --workspace --all-targets`

  **Dependencies:** Task 1, Task 2, Task 3

  **Files likely touched:** `crates/fmcp-mcp/src/connect/stdio.rs`, `connect.rs`, `manager.rs`, `benches/proxy_overhead.rs`, `tests/connect.rs`

  **Estimated scope:** L (5 files)

- [x] Task 5: Park kegagalan `Config`; raw detail hanya ke tracing — **DONE**

  **Description:** Supervisor memarkir kegagalan `Config` (binary hilang, runtime tak bisa diunduh) sebagai `ServerStatus::Failed` dan menunggu perintah operator, bukan retry 60 s selamanya; `detail` masuk tracing di semua jalur kegagalan, sementara event/API tetap hanya kode stabil.

  **Acceptance criteria:**
  - [ ] `Err(UpstreamError::Config)` → status `Failed`, event `Warn` dengan detail = `upstream_config_error`, log tracing memuat `detail`, lalu `park()`; bangun lagi hanya via `ReconnectNow`/edit/enable
  - [ ] `Unavailable`/`Protocol` tetap backoff-retry seperti hari ini dan mendapat `detail` di tracing
  - [ ] Kegagalan tool-discovery tetap retry dan mendapat `detail` di tracing
  - [ ] Event `detail` tidak pernah memuat teks mentah (hanya kode stabil)
  - [ ] Tidak ada hang/panic: server terparkir tetap bisa di-wake, dan status tidak berubah sendiri setelah melewati satu langkah backoff

  **Verification:**
  - [ ] Test lulus: `cargo test -p fmcp-mcp --test manager config_failure`
  - [ ] Test backoff transient dan test event-stable-code lulus
  - [ ] Suite paket: `cargo test -p fmcp-mcp`

  **Dependencies:** Task 4

  **Files likely touched:** `crates/fmcp-mcp/src/manager.rs`, `crates/fmcp-mcp/tests/manager.rs`

  **Estimated scope:** S (2 files)

### Checkpoint: Core Runtime

- [ ] `cargo deny check` hijau dengan dependensi baru
- [ ] Concurrent first-connect terbukti satu download; checksum mismatch & traversal ditolak
- [ ] Host-resolved STDIO tidak berubah; command hilang parkir sebagai `failed` dan bangun via `ReconnectNow`
- [x] Review dengan human sebelum Phase 3 — APPROVED 2026-12-14

## Phase 3: Exposure (API + UI)

- [x] Task 6: Wiring `RuntimeService` + field `command_status` + endpoint preview — **DONE**

  **Description:** `AppStateBuilder` membangun service dari `Config`; `ServerView` mendapat field aditif `command_status`/`command_detail` khusus STDIO; endpoint preview menjawab untuk form yang belum tersimpan, semuanya tanpa download.

  **Acceptance criteria:**
  - [x] Service dibangun dari `Config` (`stdio_runtime_dir` atau `<data_dir>/runtimes`, `stdio_runtimes_enabled`, `stdio_fetch_timeout_secs`) dan dipasang ke manager
  - [x] `ServerView` STDIO memuat `command_status` (`host`/`managed`/`missing`) + `command_detail`; record HTTP/SSE tidak memuat field itu sama sekali
  - [x] `POST /api/mcp-servers/command-status` menjawab status untuk input belum tersimpan; STDIO tanpa command → 400 `validation_error`
  - [x] Probe tidak pernah memanggil fetcher (dibuktikan dengan counting fetcher = 0)
  - [x] `validate_wiring` tetap permisif: menyimpan `command=npx` saat belum tersedia tidak ditolak

  **Verification:**
  - [x] Test lulus: `cargo test -p fmcp-server --test mcp_servers_routes` (12 passed; stdio vs http view, preview-never-downloads, create-stdio-tanpa-command tetap 400)
  - [x] Suite workspace: `cargo test --workspace` — semua target lulus kecuali `fmcp-mcp --test connect` yang gagal di baseline juga (`CARGO_BIN_EXE_fmcp-test-echo-mcp` tidak ter-set dengan cargo 1.99 + `required-features`; terverifikasi via stash, bukan regresi Task 6); `cargo build --workspace`, clippy `-D warnings`, fmt, `check-arch.sh` hijau

  **Dependencies:** Task 2, Task 5

  **Files likely touched:** `crates/fmcp-server/src/state.rs`, `handlers/mcp_servers.rs`, `crates/fmcp-server/src/lib.rs`, `crates/fmcp-server/tests/mcp_servers_routes.rs`

  **Estimated scope:** M (4 files)

- [x] Task 7: UI status line form + alasan baris terparkir — **DONE**

  **Description:** Form server menampilkan status resolusi command (host/cached/akan diunduh/hilang) untuk STDIO, dan daftar server menampilkan alasan pada baris yang parkir, tanpa pernah menampilkan detail mentah.

  **Acceptance criteria:**
  - [x] `commandStatusMessage` memetakan `host`/`managed` → `ok`, `missing` → `warn`, teks = detail terkurasi apa adanya
  - [x] Form memanggil probe ter-debounce hanya saat transport STDIO dan merender di `server-form-command-status`
  - [x] Baris `failed` menampilkan alasan di `server-row-status-detail`
  - [x] Test-connection tidak pernah mengklaim `connected` palsu dan tidak menampilkan raw detail

  **Verification:**
  - [x] Test lulus: `cd ui && npm test` → 84 passed; `npm run test:components` → 35 passed (termasuk `server-command-status.test.tsx`: debounce coalescing, gating non-STDIO/kosong, parked-row detail); `npm run typecheck:test` bersih
  - [x] Build sukses: `cd ui && npm run build`

  **Dependencies:** Task 6

  **Files likely touched:** `ui/src/api/servers.ts`, `ui/src/pages/views/ServerForm.tsx`, `ui/src/pages/Servers.tsx`, `ui/src/api/servers.test.ts`

  **Estimated scope:** S (4 files)

### Checkpoint: Exposure

- [ ] `cargo test --workspace` hijau; UI test + build hijau
- [ ] Probe terbukti tidak pernah memanggil fetcher; field HTTP/SSE tidak berubah
- [x] Review dengan human sebelum Phase 4 — APPROVED 2026-12-14

## Phase 4: Polish & Proof

- [x] Task 8: Dokumentasi (README, release runbook, SPEC, CHANGELOG)

  **Description:** Menulis mekanisme yang sudah terbukti di smoke: cara kerja managed runtime, escape hatch dan resep pre-seed offline, celah aset (Node arm64-musl, Deno host-only), aturan backup cache, prosedur bump pin katalog, dan perubahan perilaku yang terlihat.


  **Acceptance criteria:**
  - [x] README: first-connect download, `FMCP_STDIO_RUNTIMES_ENABLED=false`, resep pre-seed (`cp -a runtimes/ <volume>/`), celah arm64-musl Node dan Deno host-only di Alpine
  - [x] `docs/release.md`: `runtimes/` + `stdio-homes/` adalah cache yang dapat diregenerasi dan di luar unit backup; prosedur bump satu entri katalog (versi + checksum per arch + `cargo deny check`)
  - [x] `SPEC.md`: klaim kemampuan "docker run works" menyebut mekanisme runtime secara jujur (Normative Decision 11 + Success Criterion 7)
  - [x] `CHANGELOG.md`: bug, fix, tiga config key, dan perubahan perilaku (command hilang parkir `failed`, bukan reconnect selamanya)
  - [x] Tidak ada klaim "STDIO langsung jalan di Docker" tanpa menyebut mekanisme


  **Verification:**
  - [x] Manual check: `grep` kata kunci (`FMCP_STDIO_RUNTIMES_ENABLED`, `runtimes/`, `arm64`, `parked`) ada di keempat file — terverifikasi True semua
  - [x] Build sukses: tidak ada perubahan kode, `cargo build --workspace` bersih; `cargo fmt --check` + clippy `-D warnings` bersih (di dalam `npm run check:fast`); semgrep via `uvx` pada 4 file docs bersih. `semgrep`/`gitleaks` binaries tidak di PATH host ini (sama seperti catatan T9) — `check:fast` penuh tidak diklaim hijau di host ini

  **Dependencies:** Task 9

  **Files likely touched:** `README.md`, `docs/release.md`, `SPEC.md`, `CHANGELOG.md`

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

- [ ] Semua acceptance T1–T9 terpenuhi; T1 tetap `[x]`
- [ ] Docker smoke hijau dan kasus negatif terbukti; perintah tercatat
- [x] Review dengan human sebelum merge — APPROVED 2026-12-14; tanpa push/merge tanpa izin eksplisit terpisah
