# Plan: OAuth/API-key credential lifecycle (disconnect + re-authorize)

Spec: `spec/SPEC-oauth-credential-lifecycle.md` (approved 2026-12-21, open questions resolved).
Idea: `docs/ideas/oauth-credential-lifecycle.md`.
Tasks: `tasks/todo.md`.

## Approach

Satu jalur vertikal: aksi admin "Disconnect account" yang berakhir di status `needs_reauth`
yang teramati, lalu authorize biasa mengambil alih. Urutannya risk-first: fence kredensial
(generation + lock) dan quiesce supervisor dibangun lebih dulu, karena kalau race refresh tidak
bisa ditutup, desain endpoint berubah sebelum ada UI yang dibuang.

```
U0 fence+kredensial (fmcp-mcp)
 └─ U1 quiesce supervisor (fmcp-mcp)
     └─ U2 endpoint disconnect (fmcp-server)  ──┐
         └─ U3 prompt=select_account           │
             └─ U4 UI disconnect + authorize ──┘
                 └─ U5 coverage & gate
```

- **U2** adalah slice pertama yang bisa dipakai seorang admin (curl/UI-less).
- **U3** independen dari U0-U2 secara kode (hanya `auth.rs` + test), tapi masuk setelah U2 agar
  authorize yang sudah ada tetap hijau sebelum parameter ditambah.
- **U4** memakai kontrak U2 (route) dan U3 (selalu authorize untuk `oauth2_code`).

## Risks

| Risk | Level | Mitigation |
|------|-------|------------|
| Race post-clear: refresh atau callback menulis ulang token | High | U0 dulu: generation per-server dicek dan save di bawah lock yang sama; test backend save yang di-block (kriteria 4) dan callback basi (kriteria 5) |
| Supervisor tidak berhenti dalam 5 s (download/runtime) | Med | `quiesce` abort setelah batas; test dengan supervisor yang di-park |
| `park` hanya membangunkan supervisor pada `ReconnectNow`; clear tanpa re-register akan meninggalkan handle mati | Med | U1 menghapus handle sebelum clear; U2 selalu `apply_change(Updated)` sesudahnya |
| `api_key` upstream membalas 5xx, bukan 401, setelah key dihapus | Low | Status hasil tidak dipin di test; yang dipin: key hilang dan aksi 200 |
| Provider mengabaikan `prompt=select_account` | Low | Kriteria 6 menguji parameter terkirim, bukan perilaku provider; paste-URL tetap tersedia |
| `auth_config` CAS bentrok dengan edit lain saat clear API key | Low | `update_with_expected_auth` sudah punya retry terbatas dan error konflik yang jelas |
| Coverage < 80% pada route baru | Med | Test per auth mode + 404/400/401/idempoten di U2, komponen di U4 |

## Open questions

Tidak ada yang memblokir. Dua dari spec sudah diputuskan: server disabled tetap `disabled`
(tanpa reconnect), batas tunggu supervisor 5 s lalu abort. Detail yang diputuskan builder dalam
batas spec: bentuk persis method `Manager::quiesce` (nama dan return) dan apakah
`clear_credentials` membalas `Result<(), UpstreamError>` atau `FmcpError` - keduanya mengikuti
pola yang sudah ada di file masing-masing.

## Parallelization

- **Aman paralel:** U3 dapat dikerjakan bersamaan dengan U1/U2 (file berbeda); test UI U4 dapat
  ditulis setelah kontrak U2 beku.
- **Harus sekuensial:** U0 → U1 → U2 (rantai fence → quiesce → endpoint), lalu U4 setelah U2/U3.
- **Perlu koordinasi:** U2 ↔ U4 berbagi kontrak `POST /api/mcp-servers/{id}/disconnect`;
  U0 ↔ U3 berbagi `crates/fmcp-mcp/src/auth.rs` (fence vs authorize URL) - jangan dikerjakan
  bersamaan di file yang sama tanpa rebase.

## Unit index

| Unit | Title | Size | Depends on |
|------|-------|------|------------|
| U0 | Credential fence + pending cancellation in `OAuthFlow` | M | - |
| U1 | `Manager::quiesce` stops one upstream and awaits its exit | S | U0 |
| U2 | `POST /api/mcp-servers/{id}/disconnect` endpoint | M | U1 |
| U3 | `prompt=select_account` on the authorize URL | XS | - |
| U4 | UI disconnect action + Authorize availability | M | U2, U3 |
| U5 | Changed-line coverage and full gate | XS | U4 |

Checkpoints: setelah U1, setelah U3, setelah U5.
