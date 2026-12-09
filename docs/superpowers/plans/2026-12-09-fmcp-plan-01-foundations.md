# FMCP Plan 01 — Foundations & Admin Auth

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Binary `fmcp` yang boot, memuat konfigurasi, membuka SQLite (migrasi), mengenkripsi/dekripsi secret, menyediakan admin bootstrap via CLI dan REST (login/logout/me), serta `/health` — semuanya teruji.

**Architecture:** Cargo workspace 5 crate (`fmcp`, `fmcp-core`, `fmcp-store`, `fmcp-auth`, `fmcp-server`). Semua state panas di `AppState`; axum router di `fmcp-server`; binari tipis di `fmcp`. Error satu pintu: `FmcpError` internal → `ApiError` wire.

**Tech Stack:** tokio 1, axum 0.8.9, sqlx 0.8 (sqlite, runtime-tokio, migrate), argon2 0.5, aes-gcm 0.10, rand 0.9, base64 0.22, clap 4, toml 1, tracing + tracing-subscriber, tower-http 0.7 (trace, cors), thiserror 2, serde/serde_json, time 0.3, uuid 1, tempfile 3 (dev), tower 0.5 + `tower::ServiceExt::oneshot` (dev test router), reqwest tidak dipakai di plan ini.

**Spec:** `docs/superpowers/specs/2026-12-09-fmcp-design.md` (keputusan 7 & 8, Goals 6 & 9; bagian Permukaan API).

## Global Constraints

- Rust edition 2024, toolchain `stable` via mise (`mise.toml`: `rust = "stable"`), MSRV >= 1.88 (syarat rmcp).
- Semua crate di workspace dengan `[workspace.dependencies]` sebagai satu sumber versi; crate memakai `workspace = true`.
- Semua SQL lewat sqlx dengan placeholder `?` (SQLite) — tidak ada string format SQL.
- Nama tabel & kolom `snake_case`; semua path API memakai segmen `kebab-case`.
- Log memakai `tracing`; tidak ada `println!` di kode non-CLI (CLI boleh `println!` untuk output perintah).
- Setiap task diakhiri `git commit` di repo `~/projects/fmcp`.

**Tech Stack:** tokio 1, axum 0.8.9, sqlx 0.8 (sqlite, runtime-tokio, migrate), argon2 0.5, aes-gcm 0.10, rand 0.9, base64 0.22, clap 4, toml 1, tracing + tracing-subscriber, tower-http 0.7, thiserror 2, serde/serde_json, time 0.3, uuid 1, rpassword 7, tempfile 3 (dev), assert_cmd 2 + predicates 3 (dev), tower 0.5 (dev, `oneshot`). `assert_cmd` 2.2: pakai `assert_cmd::cargo::cargo_bin_cmd!`, bukan `Command::cargo_bin` (deprecated).

## Review Focus

1. **Password salah vs user tidak ada** harus tak terbedakan dari respons (sama-sama 401 `invalid_credentials`, durasi verifikasi argon2 tetap dijalankan pada dummy hash). Uji di Task 6.
2. **Secret file permissions**: file secret lokal dibuat dengan mode `0600`; bila sudah ada dengan mode lebih longgar, diperketat, bukan error. Uji di Task 4.
3. **Migrasi idempoten saat boot kedua**: boot ulang tidak boleh gagal atau menduplikasi admin/secret. Uji di Task 7.
4. **`FMCP_SECRET_KEY` salah format** (bukan base64 32 byte) → gagal boot dengan pesan yang menyebut panjang yang diharapkan, sebelum membuka DB. Uji di Task 4.
5. **Rate limit login** mengunci per (IP, email) tapi tidak boleh mengunci admin lain dengan IP sama. Uji di Task 6.

---

### Task 1: Workspace skeleton + CI check

**Files:**
- Create: `Cargo.toml` (workspace root), `rust-toolchain.toml`? **Tidak** — pakai `mise.toml` saja; rust-toolchain.toml akan menimpa mise.
- Create: `mise.toml`, `.gitignore`, `LICENSE` (MIT, copyright `2026 Ilman Nafi`), `README.md` (satu paragraf + badge placeholder).
- Create: `crates/fmcp/Cargo.toml`, `crates/fmcp/src/main.rs` (stub `fn main() {}`).
- Create: `crates/fmcp-core/Cargo.toml`, `crates/fmcp-core/src/lib.rs` (kosong).
- Create: `crates/fmcp-store/Cargo.toml`, `crates/fmcp-store/src/lib.rs` (kosong).
- Create: `crates/fmcp-auth/Cargo.toml`, `crates/fmcp-auth/src/lib.rs` (kosong).
- Create: `crates/fmcp-server/Cargo.toml`, `crates/fmcp-server/src/lib.rs` (kosong).
- Create: `.github/workflows/ci.yml`.

**Interfaces:**
- Produces: workspace dengan crate `fmcp`, `fmcp-core`, `fmcp-store`, `fmcp-auth`, `fmcp-server`; nama package dipakai semua task berikut.
- Produces: `.github/workflows/ci.yml` job `check` (fmt, clippy `-D warnings`, test) yang dipicu push/PR ke `dev`, `staging`, `main`.

- [ ] **Step 1: Tulis workspace Cargo.toml**

`[workspace]` members `crates/*`, `resolver = "2"`, `[workspace.package] edition = "2024"`, `[workspace.dependencies]` memuat semua crate di Tech Stack dengan versi yang di-pin `=` (contoh: `axum = "=0.8.9"`, `sqlx = { version = "=0.8.6", features = ["sqlite", "runtime-tokio", "migrate"] }`, `tokio = { version = "=1.54.1", features = ["full"] }`). Setiap crate `Cargo.toml` mewarisi `edition.workspace = true` dan mendeklarasikan deps yang ia pakai via `workspace = true`.

- [ ] **Step 2: Build kosong**

Run: `cd ~/projects/fmcp && mise exec -- cargo build --workspace`
Expected: selesai tanpa error.

- [ ] **Step 3: Tulis CI workflow**

Job tunggal `check`: checkout, install rust via `dtolnay/rust-toolchain@stable`, `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. Cache via `Swatinem/rust-cache@v2`.

- [ ] **Step 4: Commit**

```bash
git add -A && git commit -m "chore: workspace skeleton, MIT license, CI check"
```

### Task 2: Config + FmcpError

**Files:**
- Create: `crates/fmcp-core/src/config.rs`
- Create: `crates/fmcp-core/src/error.rs`
- Modify: `crates/fmcp-core/src/lib.rs` (mod + re-export)
- Test: `crates/fmcp-core/src/config.rs` (mod tests inline) dan `crates/fmcp-core/src/error.rs`

**Interfaces:**
- Produces:
  - `fmcp_core::config::Config` — field: `http_listen: SocketAddr` (default `127.0.0.1:8080`), `data_dir: PathBuf` (default `./data`), `public_base_url: Option<String>`, `secret_key: Option<SecretKeyValue>`; method `Config::load(explicit_path: Option<&Path>) -> Result<Config, FmcpError>` (urutan: file `fmcp.toml` di cwd atau `explicit_path`, lalu env `FMCP_HTTP_LISTEN`, `FMCP_DATA_DIR`, `FMCP_PUBLIC_BASE_URL`, `FMCP_SECRET_KEY` menimpa).
  - `fmcp_core::config::SecretKeyValue` — enum `Env`, `File(PathBuf)`; `Display` tanpa membocorkan isi.
  - `fmcp_core::error::FmcpError` — thiserror enum: `Config(String)`, `Database(sqlx::Error)`, `Crypto(String)`, `Storage(String)`, `Auth(String)`, `NotFound(String)`, `Conflict(String)`, `Internal(String)`; method `pub fn category(&self) -> ErrorCategory` (`Config|Storage|Auth|NotFound|Conflict|Internal`).
  - `fmcp_server::api_error::ApiError` — struct `ApiError { status: StatusCode, body: ApiErrorBody }`, `ApiErrorBody { error: { code: &'static str, message: String } }`; `impl From<FmcpError> for ApiError` memetakan kategori → status (`Config`→500 boot-time saja; `Storage`→500; `Auth`→401; `NotFound`→404; `Conflict`→409; `Internal`→500) dengan `code` konstan per kategori (`config_error`, `storage_error`, `invalid_credentials`, `not_found`, `conflict`, `internal_error`), `message` satu kalimat generik.

- [ ] **Step 1: Tulis test Config di `config.rs`**

```rust
#[test]
fn env_overrides_file() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("fmcp.toml");
    std::fs::write(&cfg_path, "http_listen = \"127.0.0.1:9000\"\n").unwrap();
    // Config::from_parts menerima peta env agar test deterministik;
    // load() memanggil from_parts dengan env nyata.
    let cfg = Config::from_parts(
        Some(&cfg_path),
        &[("FMCP_HTTP_LISTEN", "0.0.0.0:1234"), ("FMCP_DATA_DIR", dir.path().join("d").to_str().unwrap())],
    )
    .unwrap();
    assert_eq!(cfg.http_listen.to_string(), "0.0.0.0:1234");
}

#[test]
fn toml_parse_error_is_config_error() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("fmcp.toml");
    std::fs::write(&cfg_path, "http_listen = ///").unwrap();
    let err = Config::from_parts(Some(&cfg_path), &[]).unwrap_err();
    assert!(matches!(err, FmcpError::Config(_)));
}
```

- [ ] **Step 2: Run, verify fail** — `mise exec -- cargo test -p fmcp-core config` → FAIL (belum ada).

- [ ] **Step 3: Implement `Config`, `SecretKeyValue`, `FmcpError`** — dari Interfaces di atas; parsing `SocketAddr` via `str::parse`, file config via `toml::from_str` ke struct helper `ConfigFile` yang hanya menampung field opsional.

- [ ] **Step 4: Run, verify pass** — perintah sama, PASS.

- [ ] **Step 5: Commit** — `feat(core): config loading and error taxonomy`

### Task 3: Crypto — secret key, AES-256-GCM, argon2

**Files:**
- Create: `crates/fmcp-core/src/crypto.rs`
- Modify: `crates/fmcp-core/src/lib.rs` (re-export)
- Test: `crates/fmcp-core/src/crypto.rs`

**Interfaces:**
- Produces:
  - `fmcp_core::crypto::Crypto` — `Crypto::from_raw_key(key: [u8; 32]) -> Self`; `Crypto::resolve(value: Option<&SecretKeyValue>, data_dir: &Path) -> Result<Self, FmcpError>`: env/base64 → pakai; file → baca; tidak ada → buat file `data_dir/secret.key` mode 0600 berisi base64 32 byte baru; file ada dengan mode longgar → `chmod 0600`.
  - `Crypto::encrypt(&self, plaintext: &str) -> Result<String, FmcpError>` — output `v1:<nonce_b64>:<ct_b64>`, nonce 12 byte acak per panggilan (AES-256-GCM, `aes_gcm::Aead::encrypt`).
  - `Crypto::decrypt(&self, token: &str) -> Result<String, FmcpError>` — parse format `v1:`, gagal parse → `FmcpError::Crypto`.
  - `fmcp_core::crypto::hash_password(&str) -> Result<String, FmcpError>` (argon2id, salt acak via `argon2::password_hash::SaltString::generate(&mut OsRng)`).
  - `fmcp_core::crypto::verify_password(&str, &str) -> Result<bool, FmcpError>` (never panics on malformed hash → `Ok(false)`).

- [ ] **Step 1: Tulis test**

```rust
#[test]
fn encrypt_roundtrip_and_unique_nonce() {
    let c = Crypto::from_raw_key([7u8; 32]);
    let a = c.encrypt("hello").unwrap();
    let b = c.encrypt("hello").unwrap();
    assert_ne!(a, b, "nonce harus unik per panggilan");
    assert_eq!(c.decrypt(&a).unwrap(), "hello");
}

#[test]
fn decrypt_rejects_garbage() {
    let c = Crypto::from_raw_key([7u8; 32]);
    assert!(c.decrypt("garbage").is_err());
    let other = Crypto::from_raw_key([8u8; 32]);
    assert!(other.decrypt(&c.encrypt("x").unwrap()).is_err());
}

#[test]
fn secret_key_env_bad_length_is_config_error() {
    // base64 dari 16 byte, bukan 32
    let short = base64::engine::general_purpose::STANDARD.encode([0u8; 16]);
    let err = Crypto::resolve(Some(&SecretKeyValue::EnvWithValue(short)), Path::new("/tmp/x"));
    assert!(matches!(err, Err(FmcpError::Config(m)) if m.contains("32")));
}

#[test]
fn password_roundtrip_and_wrong_password() {
    let h = hash_password("s3cret").unwrap();
    assert!(verify_password("s3cret", &h).unwrap());
    assert!(!verify_password("wrong", &h).unwrap());
}

#[test]
fn missing_secret_file_is_created_with_0600() {
    let dir = tempfile::tempdir().unwrap();
    let crypto = Crypto::resolve(None, dir.path()).unwrap();
    let path = dir.path().join("secret.key");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let again = Crypto::resolve(None, dir.path()).unwrap();
    assert_eq!(
        again.decrypt(&crypto.encrypt("roundtrip")).unwrap(),
        "roundtrip",
        "boot kedua memakai key yang sama"
    );
}
```

- [ ] **Step 2: Run, verify fail** — `mise exec -- cargo test -p fmcp-core crypto`

- [ ] **Step 3: Implement** sesuai Interfaces. Catatan: `SecretKeyValue::EnvWithValue` adalah konstruktor test-only (`#[doc(hidden)]`) agar env tak perlu disetel global di test; `SecretKeyValue::Env` dibaca `Config::load`.

- [ ] **Step 4: Run, verify pass.**

- [ ] **Step 5: Commit** — `feat(core): secret key resolution, AES-GCM secrets, argon2 passwords`

### Task 4: Store — migrasi, app_meta, admin_users, sessions

**Files:**
- Create: `crates/fmcp-store/src/lib.rs` (isi penuh, ganti stub)
- Create: `crates/fmcp-store/migrations/0001_init.sql`
- Create: `crates/fmcp-store/migrations/0002_session_indexes.sql`
- Test: `crates/fmcp-store/src/lib.rs`

**Interfaces:**
- Consumes: `fmcp_core::error::FmcpError`, `fmcp_core::crypto::{Crypto, hash_password}`.
- Produces:
  - `fmcp_store::Store` — `Store::open(db_path: &Path) -> Result<Self, FmcpError>` (sqlx `SqlitePoolOptions::connect` + `sqlx::migrate!()`; PRAGMA journal_mode=WAL, foreign_keys=ON via `SqliteConnectOptions`).
  - `Store::get_meta(&self, key: &str) -> Result<Option<String>, FmcpError>` / `set_meta(&self, key, value) -> Result<(), FmcpError>` (tabel `app_meta(key TEXT PK, value TEXT NOT NULL)`).
  - `fmcp_store::AdminUser { id: String, email: String, password_hash: String, created_at: String }`; `Store::count_admins()`, `get_admin_by_email(&str)`, `get_admin_by_id(&str)`, `insert_admin(email, password_hash)`, `list_admins()` — semua `Result<_, FmcpError>`; email lowercase saat insert, unik ( UNIQUE index).
  - `fmcp_store::Session { id: String, admin_id: String, expires_at: String }`; `Store::insert_session(&Session)`, `get_session(&str) -> Result<Option<Session>, FmcpError>`, `delete_session(&str)`, `delete_expired_sessions(now_rfc3339: &str) -> Result<u64, FmcpError>`.
  - Migrasi `0001_init.sql` membuat tabel di atas; `0002_session_indexes.sql` membuat `idx_sessions_expires`, `idx_admin_email_unique`.

- [ ] **Step 1: Tulis migrasi SQL** (schema di Interfaces; `id` TEXT PK diisi pemanggil dengan uuid v4).

- [ ] **Step 2: Tulis test**

```rust
async fn open_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("test.db")).await.unwrap();
    (dir, store)
}

#[tokio::test]
async fn reopen_runs_migrations_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    Store::open(&path).await.unwrap();
    Store::open(&path).await.unwrap(); // boot kedua
}

#[tokio::test]
async fn admin_email_is_lowercased_and_unique() {
    let (_d, s) = open_store().await;
    s.insert_admin("A@B.com", "hash").await.unwrap();
    let err = s.insert_admin("a@b.com", "hash2").await.unwrap_err();
    assert!(matches!(err, FmcpError::Conflict(_)));
    assert_eq!(s.get_admin_by_email("a@b.com").await.unwrap().unwrap().email, "a@b.com");
}

#[tokio::test]
async fn expired_sessions_are_counted_and_deleted() {
    let (_d, s) = open_store().await;
    s.insert_admin("a@b.c", "h").await.unwrap();
    let admin = s.get_admin_by_email("a@b.c").await.unwrap().unwrap();
    s.insert_session(&Session { id: "s1".into(), admin_id: admin.id.clone(), expires_at: "2020-01-01T00:00:00.000Z".into() }).await.unwrap();
    s.insert_session(&Session { id: "s2".into(), admin_id: admin.id, expires_at: "2999-01-01T00:00:00.000Z".into() }).await.unwrap();
    assert_eq!(s.delete_expired_sessions("2026-01-01T00:00:00.000Z").await.unwrap(), 1);
    assert!(s.get_session("s1").await.unwrap().is_none());
    assert!(s.get_session("s2").await.unwrap().is_some());
}
```

- [ ] **Step 3: Run, verify fail** — `mise exec -- cargo test -p fmcp-store`

- [ ] **Step 4: Implement** sesuai Interfaces.

- [ ] **Step 5: Run, verify pass.**

- [ ] **Step 6: Commit** — `feat(store): sqlite store, migrations, admins, sessions`

### Task 5: Auth service — login, sesi, throttle

**Files:**
- Create: `crates/fmcp-auth/src/lib.rs` (isi penuh)
- Create: `crates/fmcp-auth/src/password.rs`, `crates/fmcp-auth/src/session.rs`, `crates/fmcp-auth/src/throttle.rs`
- Test: `crates/fmcp-auth/src/throttle.rs`

**Interfaces:**
- Consumes: `Store`, `Crypto`, `FmcpError`.
- Produces:
  - `fmcp_auth::AuthService` — `AuthService::new(store: Store, crypto: Arc<Crypto>, session_ttl: Duration)`.
  - `AuthService::admin_count()`, `AuthService::create_admin(email, password) -> Result<(), FmcpError>` (validasi email mengandung `@` dan password >= 8 char → `FmcpError::Config`).
  - `AuthService::login(email, password) -> Result<String, FmcpError>` — mencari admin; **verifikasi selalu dijalankan** terhadap hash dummy bila admin tidak ada (dummy hash konstanta dibuat sekali via `LazyLock`), sehingga timing tidak membedakan; sukses → buat session id uuid v4, simpan, kembalikan id.
  - `AuthService::session_admin(session_id) -> Result<AdminUser, FmcpError>` — expired/tidak ada → `FmcpError::Auth("invalid_credentials")`.
  - `AuthService::logout(session_id) -> Result<(), FmcpError>`.
  - `fmcp_auth::throttle::LoginThrottle` — `LoginThrottle::new(max_attempts: u32, window: Duration)`; `LoginThrottle::check(key: &ThrottleKey) -> Result<(), FmcpError>` (melebihi → `FmcpError::Auth("too_many_attempts")`); `LoginThrottle::record_failure(key)`; `ThrottleKey { ip: String, email: String }`; map internal `Mutex<HashMap<ThrottleKey, Vec<Instant>>>` dengan pembersihan entri kadaluarsa tiap `check` — **ini state inflight, bukan konfigurasi**, dan ditaruh di `AuthService` pemiliknya (per design doc live-store hanya kewajiban Bifrost; di FMCP cukup komentar `// inflight: login attempts, entries expire with window`).
  - Password hashing memakai `fmcp_core::crypto::{hash_password, verify_password}` — satu sumber, tanpa duplikat di `fmcp-auth`.

- [ ] **Step 1: Tulis test throttle**

```rust
#[tokio::test]
async fn locks_after_max_attempts_per_key_only() {
    let t = LoginThrottle::new(3, Duration::from_secs(60));
    let k1 = ThrottleKey { ip: "1.1.1.1".into(), email: "a@b.c".into() };
    let k2 = ThrottleKey { ip: "1.1.1.1".into(), email: "x@y.z".into() };
    for _ in 0..3 { t.record_failure(&k1); }
    assert!(matches!(t.check(&k1), Err(FmcpError::Auth(_))));
    assert!(t.check(&k2).is_ok(), "admin lain di IP sama tidak ikut terkunci");
}

#[tokio::test]
async fn window_expiry_unlocks() {
    let t = LoginThrottle::new(1, Duration::from_millis(20));
    let k = ThrottleKey { ip: "i".into(), email: "e".into() };
    t.record_failure(&k);
    assert!(t.check(&k).is_err());
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(t.check(&k).is_ok());
}
```

- [ ] **Step 2: Run, verify fail** — `mise exec -- cargo test -p fmcp-auth throttle`

- [ ] **Step 3: Implement** sesuai Interfaces (password.rs mengekspos wrapper tipis, session.rs CRUD lewat `Store`).

- [ ] **Step 4: Run, verify pass.**

- [ ] **Step 5: Commit** — `feat(auth): admin login, sessions, login throttle`

### Task 6: HTTP server — router, middleware auth, endpoint admin

**Files:**
- Create: `crates/fmcp-server/src/lib.rs` (isi penuh)
- Create: `crates/fmcp-server/src/api_error.rs`
- Create: `crates/fmcp-server/src/state.rs`
- Create: `crates/fmcp-server/src/handlers/admin.rs`
- Create: `crates/fmcp-server/src/handlers/health.rs`
- Create: `crates/fmcp-server/src/middleware.rs`
- Test: `crates/fmcp-server/tests/admin_routes.rs`

**Interfaces:**
- Consumes: semua di atas.
- Produces:
  - `fmcp_server::AppState` — field `store: Store, auth: Arc<AuthService>, crypto: Arc<Crypto>, cfg: Arc<Config>, throttle: Arc<LoginThrottle>`, `#[cfg(test)] pub` agar test merakit sendiri.
  - `fmcp_server::AppStateBuilder` — struct dengan field `Option<T>` per field `AppState`; `new()`, setter per field, `build() -> Result<AppState, FmcpError>` (field wajib kosong → `FmcpError::Config`). Plan 02 menambah field `upstreams`/`oauth` di builder ini dan memvalidasinya di `build()`, bukan mengubah `AppState`.
  - Feature `embed-ui` (default **off**) didaftarkan dari awal di `crates/fmcp-server/Cargo.toml`; plan 04 mengisinya.
  - `fmcp_server::router(state: AppState) -> axum::Router` — route: `GET /health`, `POST /api/login`, `POST /api/logout`, `GET /api/me`; selain itu kosong (plan 02+ menambah handler di router yang sama lewat fungsi `router` yang menyusun dari modul).
  - Middleware auth: membaca cookie `fmcp_session`, memuat sesi + admin, menyisipkan `AuthedAdmin { id, email }` sebagai request extension; tidak ada sesi → 401 `ApiError` `invalid_credentials`.
  - Handler bentuk request/response:
    - `POST /api/login` body `{ "email": String, "password": String }` → 200 `{ "email": String }` + `Set-Cookie: fmcp_session=<id>; HttpOnly; SameSite=Lax; Path=/; Max-Age=<ttl_secs>`; kegagalan kredensial → 401; terkena throttle → 429 dengan kode `too_many_attempts`.
    - `POST /api/logout` → 204, cookie dikosongkan.
    - `GET /api/me` → 200 `{ "email": String }`.
  - `Set-Cookie` manual via `axum::response::AppendHeaders` — tanpa crate cookie tambahan.

- [ ] **Step 1: Tulis test integrasi** (`tests/admin_routes.rs`, router diuji via `tower::ServiceExt::oneshot`, tanpa listen):

```rust
// helper: buat tempdir + Crypto::resolve(None) + Store::open + AuthService + AppState
// test yang wajib ada:
#[tokio::test]
async fn login_sets_cookie_and_me_reads_it() { /* login a@b.c / password123 -> 200; GET /api/me dengan cookie -> 200 email a@b.c */ }

#[tokio::test]
async fn wrong_password_and_unknown_email_are_indistinguishable() {
    // keduanya 401, body error code sama-sama "invalid_credentials"
}

#[tokio::test]
async fn me_without_session_is_401() { /* GET /api/me tanpa cookie -> 401 invalid_credentials */ }

#[tokio::test]
async fn fifth_login_attempt_is_429() { /* 4x password salah untuk email sama -> ke-5 429 too_many_attempts */ }

#[tokio::test]
async fn logout_invalidates_session() { /* login, logout 204, /api/me dengan cookie lama -> 401 */ }
```

- [ ] **Step 2: Run, verify fail** — `mise exec -- cargo test -p fmcp-server`

- [ ] **Step 3: Implement** sesuai Interfaces.

- [ ] **Step 4: Run, verify pass** — `mise exec -- cargo test -p fmcp-server` PASS.

- [ ] **Step 5: Commit** — `feat(server): admin REST endpoints with session auth`

### Task 7: Binary `fmcp` — serve + admin create + boot seeding

**Files:**
- Modify: `crates/fmcp/src/main.rs` (ganti stub)
- Create: `crates/fmcp/src/cli.rs`
- Create: `crates/fmcp-server/src/boot.rs`
- Test: `crates/fmcp/tests/cli.rs` (pakai `assert_cmd` + `predicates`)

**Interfaces:**
- Consumes: semua di atas.
- Produces:
  - CLI (clap derive): `fmcp serve [--config <path>]` — load config, resolve crypto, `Store::open(<data_dir>/fmcp.db)`, jalankan `boot` lalu axum serve di `http_listen`; shutdown graceful di SIGINT/SIGTERM (`tokio::signal`).
  - `fmcp admin create --email <e> [--password-stdin | interaktif via rpassword]` — menolak bila sudah ada admin? **Tidak** — boleh membuat admin tambahan (keputusan 8); interaktif menanyakan password dua kali.
  - `fmcp-server::boot::run_boot(&AppState) -> Result<(), FmcpError>` — (a) `delete_expired_sessions(now)`; (b) bila env `FMCP_ADMIN_EMAIL`+`FMCP_ADMIN_PASSWORD` terisi DAN `count_admins() == 0`: seed admin; (c) tanpa env: no-op. Boot selalu sukses bila DB reachable; seed gagal → log `warn!` dan lanjut (fallback dev, tidak boleh menggagalkan server).
  - Env test: `FMCP_DATA_DIR` mengarah ke tempdir sehingga `fmcp serve` di test tidak menyentuh cwd.

- [ ] **Step 1: Tulis test CLI** (`tests/cli.rs`):

```rust
#[test]
fn admin_create_then_login_works() {
    let dir = tempfile::tempdir().unwrap();
    // 1) admin create dengan --password-stdin "password123"
    Command::cargo_bin("fmcp").unwrap()
        .env("FMCP_DATA_DIR", dir.path()).args(["admin", "create", "--email", "a@b.c", "--password-stdin"])
        .write_stdin("password123\n").assert().success();
    // 2) serve di port acak (port 0) — serve harus log "listening on 127.0.0.1:<port>" lalu dihentikan
    //    gunakan `--config` yang menulis http_listen = "127.0.0.1:0"
    // 3) POST /api/login ke port yang dilaporkan -> 200
}
```

Catatan: agar port 0 bisa diketahui, `serve` mencetak `listening on {addr}` ke stdout setelah bind sukses (alamat aktual dari `TcpListener::local_addr`); test membaca stdout baris tersebut.

- [ ] **Step 2: Run, verify fail** — `mise exec -- cargo test -p fmcp`

- [ ] **Step 3: Implement** sesuai Interfaces.

- [ ] **Step 4: Run, verify pass.**

- [ ] **Step 5: Full workspace green** — `mise exec -- cargo test --workspace && mise exec -- cargo clippy --workspace --all-targets -- -D warnings && mise exec -- cargo fmt --check`

- [ ] **Step 6: Commit** — `feat(bin): serve and admin create subcommands with boot seeding`
