# Implementation Plan: FMCP STDIO Runtime — Managed On-Demand Runtimes

## Overview

STDIO upstreams fail permanently in the slim `fmcp:beta` image because the Alpine runtime has no Node, Python, uv, Git, or Bash for FMCP to spawn. This plan makes a single `docker run` work by resolving each STDIO `command` through a pinned, checksum-verified, on-demand managed runtime cache stored in the data directory — no sidecar per upstream, no bloated image, non-root preserved. It also fixes the hazards that hid the bug: spawn failures map to `Config` and park as `failed` instead of retrying every 60 s forever, raw detail goes to tracing only, and the API/UI probe reports whether a command is resolvable (`host` / `managed` / `missing`) without ever downloading.

Rujukan: `docs/superpowers/specs/2026-12-14-fmcp-stdio-runtime-design.md` (keputusan D1–D14) dan `docs/superpowers/plans/2026-12-14-fmcp-stdio-runtime-plan.md` (interface, aset, checksum). Bila keduanya konflik, spec yang mengikat.

Setiap task adalah vertical slice yang dapat diamati operator sendiri-sendiri: config yang bisa disetel, command yang bisa di-probe, runtime yang terinstall, proses yang ter-spawn, kegagalan yang parkir dengan alasan, kejujuran API/UI, dokumentasi, dan bukti Docker. Tidak ada layer horizontal yang dibangun membabi buta sebelum jalur pengguna bekerja.

## Architecture Decisions

- **Pendekatan B (managed on-demand) dipilih; A (image gemuk) dan C (container per upstream via Docker socket) ditolak** — hanya B yang memenuhi sekaligus: user-friendly tanpa sidecar, model non-root `USER fmcp` utuh, dan semangat single-binary. (Spec D1, §Approaches.)
- **Katalog ter-pin, bukan installer generik.** Hanya nama launcher yang dikenal (node/npm/npx, uv/uvx/python, bun/bunx) yang boleh diunduh; URL resmi + SHA-256 per `(arch, libc)`. Command tak dikenal hanya lewat path/host `PATH`. (Spec D2.)
- **Aset dikunci per `(arch, libc)`.** Terverifikasi 2026-12-14: Node tidak punya build `linux-arm64-musl`, Deno tidak punya build musl sama sekali — keduanya parkir dengan alasan tepat pada kombinasi yang tidak ada asetnya, bukan fetch yang 404.
- **Python lewat uv** (keputusan owner, spec Q2): katalog hanya menambah uv; mekanisme shim `python3` dipin oleh spike di T3. Gagal spike → STOP & lapor, fallback entri CPython standalone, bukan diam-diam memperluas scope.
- **Dependensi arsip baru disetujui owner** (spec Q1): `tar`, `flate2`, `xz2`, `zip` ter-pin exact. Bila `zip` gagal `cargo deny`, Bun dibuang dari katalog — `deny.toml` tidak dilemahkan.
- **Park berdasarkan varian error, bukan transport.** `UpstreamError::Config` dari transport mana pun parkir sebagai `ServerStatus::Failed` via `park()` yang sudah ada (pola `NeedsReauth`); tidak ada varian status atau kode wire baru. (Spec D3/D12.)
- **Raw detail hanya ke tracing.** Kontrak terverifikasi: `Event.detail` "stable codes only" (`events.rs:68`), SPEC melarang detail internal ke client/key holder. Event/API hanya membawa kode stabil dan teks terkurasi bebas rahasia. (Spec D10.)
- **Probe tidak pernah download.** Status adalah cek stat/`PATH` non-fetching; download hanya terjadi di jalur connect. (Spec D14.)
- **`HOME`/`TMPDIR` per-server hanya untuk spawn terkelola.** Command hasil resolusi host menjaga environment persis hari ini — binary mode tidak berubah. (Spec D8.)
- **Runtime adalah cache yang dapat diregenerasi** di `<data_dir>/runtimes`, single-writer, di luar unit backup, tidak pernah dihapus otomatis siklus ini. (Spec D6/D11.)

## Dependency Graph

```mermaid
graph TD
    T1[T1 Config DONE] --> T2[T2 Catalog + probe]
    T2 --> T3[T3 Fetch/install]
    T1 --> T4
    T2 --> T4
    T3 --> T4
    T4 --> T5[T5 Park Config]
    T2 --> T6[T6 API probe]
    T5 --> T6
    T6 --> T7[T7 UI status]
    T4 --> T9[T9 Docker smoke + gates]
    T6 --> T9
    T9 -.-> T8[T8 Docs]
```

- T2 → T3 (katalog & probe mendefinisikan apa yang diunduh dan layout cache)
- T1, T2, T3 → T4 (config root/enabled/timeout, katalog, pipeline install dipakai resolusi spawn)
- T4 → T5 (mapping spawn `Config` adalah pemicu park)
- T2, T5 → T6 (probe untuk field API; perilaku park menentukan status yang dilaporkan)
- T6 → T7 (kontrak `command_status` dipakai UI)
- T4, T6 → T9 (smoke butuh spawn + API); T9 → T8 (dokumentasi menulis mekanisme yang terbukti)

## Task List

### Phase 1: Foundation

- [x] Task 1: Config keys untuk runtime cache — DONE `c48f720`
- [x] Task 2: Katalog runtime + deteksi arch/libc + probe non-fetching — DONE

### Checkpoint: Foundation

- [x] Test T1 + T2 hijau; build bersih; katalog ter-pin persis spec (termasuk tidak adanya entri arm64-musl Node)

### Phase 2: Core Runtime

- [x] Task 3: Download + verifikasi + ekstraksi + install atomik — DONE
- [x] Task 4: Resolve sebelum spawn + environment child terkelola — DONE
- [x] Task 5: Park kegagalan `Config`; raw detail hanya ke tracing — DONE

### Checkpoint: Core Runtime

- [x] `cargo deny check` hijau; concurrent first-connect = 1 download; host-resolved STDIO tidak berubah; command hilang parkir sebagai `failed` dan bangun via `ReconnectNow`
- [x] Review dengan human sebelum Phase 3 — APPROVED 2026-12-14

### Phase 3: Exposure (API + UI)

- [x] Task 6: Wiring `RuntimeService` + field `command_status` + endpoint preview — DONE
- [x] Task 7: UI status line form + alasan baris terparkir — DONE

### Checkpoint: Exposure

- [x] `cargo test --workspace` hijau; UI test + build hijau; probe terbukti tidak pernah memanggil fetcher

### Phase 4: Polish & Proof

- [x] Task 8: Dokumentasi (README, release runbook, SPEC, CHANGELOG) — DONE
- [x] Task 9: Bukti E2E Docker smoke + kasus negatif + gates — DONE

### Checkpoint: Complete

- [x] Semua acceptance T1–T9 terpenuhi; T1 tetap `[x]`
- [x] Docker smoke: STDIO nyata `connected` + tools terdaftar; kasus negatif parkir dengan alasan, tanpa WARN-loop
- [x] Review dengan human sebelum merge — APPROVED 2026-12-14; tanpa push/merge tanpa izin eksplisit terpisah

Detail per task (acceptance criteria, verification, dependencies, files, scope) ada di `tasks/todo.md`.

## Risks and Mitigations

| Risk | Impact | Mitigation |
|------|--------|------------|
| Shim `python3`-via-uv gagal handshake STDIO di musl | High | Spike di awal T3 sebelum wiring; gagal → STOP & lapor, fallback entri CPython standalone (spec Q2) |
| Celah katalog: Node tanpa `arm64-musl`, Deno gnu-only | Med | Kunci aset per `(arch, libc)` di T2; kombinasi tanpa aset parkir dengan alasan, bukan fetch 404 |
| Lisensi crate `zip` gagal `cargo deny` | Med | Gate di T3: buang Bun dari katalog, jangan lemahkan `deny.toml` |
| Deployment offline tidak bisa fetch saat connect pertama kali | Med | State parkir eksplisit dengan alasan (T5); resep pre-seed didokumentasikan (T8) |
| Raw detail bocor ke event/API/client | High | Kontrak stable-code di T5/T6; dijaga test `mcp_error_abstraction` yang sudah ada |
| Dua proses `fmcp serve` berbagi satu runtime dir | Low | Single-writer didokumentasikan (D11); `.ok` + checksum membuat kegagalan terburuk hanya download redundan |

## Open Questions

Tidak ada yang memblokir. Q1 (dependensi arsip baru) dan Q2 (Python via uv) diputuskan owner 2026-12-14; Q3 (carrier probe) dan Q4 (bun di katalog, deno host-only di Alpine) dipin builder di spec; Q5 (scope remap spawn-error) terverifikasi tertutup.

## Parallelization Opportunities

- **Aman paralel:** T8 (dokumentasi draf) bersama T9; penulisan test untuk T7 setelah kontrak T6 beku.
- **Harus sekuensial:** T2 → T3 → T4 → T5 → T6 → T7 (rantai interface `RuntimeService`).
- **Perlu koordinasi:** T6 ↔ T7 berbagi kontrak `command_status`/`command_detail` — definisikan dulu di T6, lalu paralelkan.
