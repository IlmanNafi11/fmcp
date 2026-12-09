# FMCP Plan 02 — Upstream MCP Registry, Connectors, Catalog

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Admin bisa mendaftarkan MCP upstream (Streamable HTTP / SSE / STDIO) dengan auth apa pun yang didukung, melihat status koneksi, memicu uji koneksi dan re-auth OAuth, dan menerima daftar tool hasil discovery — semuanya persisten di SQLite dan teruji melawan upstream nyata in-process.

**Architecture:** Crate baru `fmcp-mcp` memegang seluruh pemakaian `rmcp` (connectors, discovery, supervisor) di balik trait internal, agar upgrade SDK kelak tidak merambat. `fmcp-store` menambah tabel registry; `fmcp-server` menambah handler REST. Status runtime (`connected`/`reconnecting`/`needs_reauth`/`disabled`) hidup di supervisor, bukan di DB.

**Tech Stack:** semua dari plan 01, ditambah `rmcp = "=0.9.1"` fitur `client, macros, server, transport-io, transport-child-process, transport-streamable-http-client-reqwest, transport-sse-client-reqwest, transport-sse-server, transport-streamable-http-server, auth, elicitation, schemars`; `reqwest = "=0.12.28"` (rmcp 0.9.1 menuntut `^0.12`; verifikasi `cargo tree -i reqwest` setelah resolve, sesuaikan bila berbeda), `tokio-util` (CancellationToken). **Tidak** ada `glob` di crate ini (matcher glob milik `fmcp-core`, plan 03).

**Spec:** `docs/superpowers/specs/2026-12-09-fmcp-design.md` (Goals 1, 7, 10; keputusan 3, 6, 9; Constraints versi SDK).

## Global Constraints

- Semua constraint plan 01 tetap berlaku.
- **Seluruh import `rmcp` hanya boleh muncul di crate `fmcp-mcp`.** Tambahkan test `crates/fmcp-server/tests/no_rmcp_outside_mcp_crate.rs` yang memindai `crates/*/src` dan gagal bila `rmcp::` muncul di crate selain `fmcp-mcp`.
- Secret upstream (API key, header, client secret, token OAuth) disimpan **terenkripsi** lewat `Crypto::encrypt`; DB hanya menyimpan ciphertext dan nama field.
- Setiap koneksi upstream punya satu task supervisor; kegagalan satu server tidak boleh mempengaruhi yang lain (diuji dengan dua upstream, satu dijatuhkan).
- Semua handler baru memakai `ApiError`; tidak ada pesan error internal (`rmcp` error string) yang diteruskan ke client — dipetakan ke `upstream_unavailable`/`upstream_auth_required`/`upstream_protocol_error`.

## Review Focus

1. **Kredensial tidak bocor lewat API**: `GET /api/mcp-servers` tidak pernah mengembalikan secret; field auth dikembalikan sebagai `has_secret: bool` + nama header saja. Diuji di Task 2.
2. **Reconnect tidak menggandakan koneksi**: setelah 3 kali putus-sambung, jumlah task/sesi upstream untuk server itu tetap 1 (dihitung lewat counter test di supervisor). Diuji di Task 5.
3. **OAuth 401 di tengah sesi** memicu refresh sekali, lalu `needs_reauth` (bukan loop). Diuji di Task 4/5.
4. **STDIO child mati** tidak menggantung request: call dijawab `upstream_unavailable` dan supervisor menjadwalkan ulang. Diuji di Task 3.
5. **Discovery tools besar** (2000 tool) tidak memblok request path: `tools/list` dari cache, refresh di background. Diuji di Task 5 dengan batas waktu.

---

### Task 1: Crate `fmcp-mcp` — tipe domain, trait, pemetaan error

**Files:**
- Create: `crates/fmcp-mcp/Cargo.toml`
- Create: `crates/fmcp-mcp/src/lib.rs`
- Create: `crates/fmcp-mcp/src/error.rs`
- Create: `crates/fmcp-mcp/src/types.rs`
- Modify: root `Cargo.toml` (member baru + dep rmcp)
- Test: `crates/fmcp-server/tests/no_rmcp_outside_mcp_crate.rs` (guard pemindaian sumber; ditempatkan di plan 02 Task 1 agar berlaku sejak crate dibuat)
- Test: `crates/fmcp-mcp/src/types.rs`

**Interfaces:**
- Produces:
  - `fmcp_mcp::types::{Transport, AuthMode, McpServerRecord, AuthConfig, ServerStatus, ToolSnapshot}`:
    - `Transport { StreamableHttp, Sse, Stdio }` (serde lowercase).
    - `AuthMode { None, ApiKey, OAuth2ClientCredentials, OAuth2Code }`.
    - `McpServerRecord { id: String, slug: String, name: String, transport: Transport, url: Option<String>, command: Option<String>, args: Vec<String>, env: BTreeMap<String,String> /* plaintext, dienkripsi saat simpan */, auth_mode: AuthMode, auth_config: AuthConfig, enabled: bool, created_at: String, updated_at: String, verified_at: Option<String> }`.
    - `AuthConfig { api_key: Option<ApiKeyAuth>, oauth2: Option<OAuth2Auth>, headers: BTreeMap<String,String> }`; `ApiKeyAuth { location: ApiKeyLocation /*Header|Query*/, name: String, value: String }`; `OAuth2Auth { client_id: String, client_secret: Option<String>, scopes: Vec<String>, authorize_url: Option<String>, token_url: Option<String> }`.
    - `ServerStatus { Disabled, Connecting, Connected { tools: usize, since: String }, Reconnecting { attempt: u32, last_error: String }, NeedsReauth, Failed { last_error: String } }`.
    - `ToolSnapshot { server_id: String, tools: Vec<ToolDef>, fetched_at: String, stale: bool }`, `ToolDef { name: String, title: Option<String>, description: Option<String>, input_schema: serde_json::Value }`.
  - `fmcp_mcp::error::UpstreamError` — thiserror: `Unavailable(String)`, `AuthRequired(String)`, `Protocol(String)`, `Config(String)`; method `pub fn client_code(&self) -> &'static str` → `upstream_unavailable` / `upstream_auth_required` / `upstream_protocol_error` / `upstream_config_error`; `impl From<UpstreamError> for FmcpError` yang **tidak** menyertakan string mentah (menyimpan detail hanya untuk log via `tracing`) — detail diletakkan di field `#[doc(hidden)] pub detail: Option<String>` untuk log, tidak diserialisasi.

- [ ] **Step 1: Tulis test** — slug validation (`[a-z0-9-]{1,40}`), serde roundtrip `Transport`/`AuthMode`, `client_code()` mapping, dan bahwa `UpstreamError::Protocol("secret detail")` menghasilkan `FmcpError::Internal` yang `to_string()` tidak memuat `secret detail`.

- [ ] **Step 2: Run, fail** — `mise exec -- cargo test -p fmcp-mcp`

- [ ] **Step 3: Implement** sesuai Interfaces.

- [ ] **Step 4: Pass + commit** — `feat(mcp): domain types and error mapping`

### Task 2: Tabel registry + CRUD tersembunyi-secret

**Files:**
- Create: `crates/fmcp-store/migrations/0003_mcp_servers.sql`
- Create: `crates/fmcp-store/src/mcp_servers.rs`
- Modify: `crates/fmcp-store/src/lib.rs` (mod + re-export)
- Test: `crates/fmcp-store/src/mcp_servers.rs`

**Interfaces:**
- Consumes: `Crypto` (untuk `seal`/`open`), `McpServerRecord`, `AuthConfig`.
- Produces:
  - `fmcp_store::McpServersRepo` — `new(pool: SqlitePool, crypto: Arc<Crypto>)`.
  - `insert(&self, rec: &McpServerRecord) -> Result<(), FmcpError>` (Conflict bila slug ada), `update(&self, rec: &McpServerRecord) -> Result<(), FmcpError>` (NotFound bila tak ada), `delete(&self, id: &str) -> Result<(), FmcpError>`, `get(&self, id: &str)`, `get_by_slug(&self, slug: &str)`, `list(&self) -> Result<Vec<McpServerRecord>, FmcpError>`.
  - `redacted(&self) -> Vec<McpServerSummary>` di level record: `McpServerSummary` sama dengan record tetapi `auth_config` diganti `AuthSummary { auth_mode, has_api_key: bool, api_key_location: Option<ApiKeyLocation>, api_key_header: Option<String>, has_oauth_client_secret: bool, oauth_client_id: Option<String>, header_names: Vec<String> }` dan `env` diganti `env_keys: Vec<String>`.
  - Kolom: `id, slug UNIQUE, name, transport, url, command, args_json, env_enc, auth_mode, auth_config_enc, enabled, created_at, updated_at, verified_at`.
  - `seal`/`open` helpers di modul ini: satu-satunya tempat yang menyentuh `crypto.encrypt/decrypt` untuk registry.

- [ ] **Step 1: Tulis test** — roundtrip lengkap memuat semua field; `redacted()` tidak memuat nilai secret mana pun (assert `format!("{:?}", summary)` tidak mengandung `"sk-"`, `"secret"`, `"tok"`); slug duplikat → `Conflict`; `update` id asing → `NotFound`; ciphertext di DB (query langsung `SELECT auth_config_enc`) tidak memuat plaintext.

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Pass + commit** — `feat(store): mcp server registry with encrypted secrets`

### Task 3: Connectors tiga transport

**Files:**
- Create: `crates/fmcp-mcp/src/connect.rs`
- Create: `crates/fmcp-mcp/src/connect/streamable.rs`, `connect/sse.rs`, `connect/stdio.rs`
- Create: `crates/fmcp-mcp/tests/fixtures/echo_server.rs` (bin contoh, dibangun sebagai `[[bin]] name = "fmcp-test-echo-mcp"` di crate `fmcp-mcp`, di-`#[cfg(feature = "test-fixtures")]`)
- Test: `crates/fmcp-mcp/src/connect.rs`

**Interfaces:**
- Produces:
  - `fmcp_mcp::connect::UpstreamConnection` — struct yang menyimpan `RunningService<RoleClient, RelayClient>` dan `server_id`; method:
    - `pub async fn list_tools(&self) -> Result<Vec<ToolDef>, UpstreamError>`
    - `pub async fn call_tool(&self, name: &str, args: Option<serde_json::Map<String, Value>>) -> Result<CallToolOutcome, UpstreamError>`; `CallToolOutcome { content: Vec<ContentBlockJson>, structured: Option<Value>, is_error: bool }` (tipe JSON-own agar `rmcp` tidak bocor).
    - `pub fn relay(&self) -> RelayHandle` — `RelayHandle` (didefinisikan di `fmcp_mcp::connect`) membungkus `Peer<RoleClient>` + `CancellationToken` dan mengekspos method yang dibutuhkan relay (plan 03): `create_message`, `create_elicitation`, `list_roots`, `notify_progress`, `notify_logging_message`, `notify_tool_list_changed`, `cancel` — masing-masing menerima/mengembalikan tipe JSON-own (`serde_json::Value`) atau tipe `fmcp_mcp::types`, sehingga tipe `rmcp` tidak keluar dari crate.
    - `pub async fn close(self)`.
  - `fmcp_mcp::connect::Connector` — `pub async fn connect(rec: &McpServerRecord, secrets: &AuthSecrets, handler: RelayClient, ct: CancellationToken) -> Result<UpstreamConnection, UpstreamError>`.
  - `AuthSecrets` — hasil dekripsi (api key value, header map, oauth credential store id).
  - `RelayClient` — implementasi `rmcp::ClientHandler` yang meneruskan `create_message`/`create_elicitation`/`list_roots` ke callback yang disuntikkan (dipakai plan 03; di plan 02 callback-nya menolak dengan `method_not_found`).
  - Pemetaan header: `AuthMode::ApiKey` → header/query sesuai config; `headers` tambahan selalu ditambahkan; untuk Streamable HTTP pakai `reqwest::Client::builder().default_headers(...)` + `StreamableHttpClientTransport::with_client(client, cfg)`; untuk SSE pakai `SseClientTransport::start_with_client(client, SseClientConfig { sse_endpoint, .. })` dengan client ber-default-headers; untuk STDIO pakai `TokioChildProcess::new(Command)` + env dari record.

- [ ] **Step 1: Tulis test** — tiga test, masing-masing menjalankan upstream sungguhan di port acak:
  - `streamable_http_lists_and_calls`: spawn `StreamableHttpService` in-process dengan handler echo, sambungkan, `list_tools` memuat `echo`, `call_tool("echo", {"text":"hi"})` mengembalikan `hi`.
  - `sse_lists_and_calls`: `SseServer::new(SseServerConfig { bind: 127.0.0.1:0, sse_path: "/sse", post_path: "/message", .. })` + `with_service`, sambungkan.
  - `stdio_child_death_is_unavailable`: spawn `fmcp-test-echo-mcp`, connect, bunuh child (drop handler + `kill`), lalu `call_tool` → `UpstreamError::Unavailable` dalam < 2 detik.

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Pass + commit** — `feat(mcp): connectors for streamable http, sse, stdio`

### Task 4: Auth OAuth2 — client credentials & code+PKCE dengan CredentialStore terenkripsi

**Files:**
- Create: `crates/fmcp-mcp/src/auth.rs`
- Create: `crates/fmcp-store/src/oauth_credentials.rs`
- Create: `crates/fmcp-store/migrations/0004_oauth_credentials.sql`
- Test: `crates/fmcp-mcp/src/auth.rs`

**Interfaces:**
- Produces:
  - `fmcp_store::OAuthCredentialRepo` — `load(server_id) -> Result<Option<StoredCredentials>, FmcpError>` (JSON terenkripsi), `save(server_id, &StoredCredentials)`, `clear(server_id)`.
  - `fmcp_mcp::auth::DbCredentialStore` — implementasi `rmcp::transport::auth::CredentialStore` membungkus `OAuthCredentialRepo` + `server_id`; dipasang lewat `AuthorizationManager::set_credential_store`.
  - `fmcp_mcp::auth::OAuthFlow`:
    - `pub async fn begin_code_flow(rec: &McpServerRecord, callback_url: &str) -> Result<PendingAuth, UpstreamError>`; `PendingAuth { authorize_url: String, csrf: String }` — memanggil `OAuthState::new(server_url, Some(reqwest_client))`, `start_authorization(AuthorizationRequest::new(callback_url).with_preregistered_client(client_id) [.with_scopes]), get_authorization_url()`. State disimpan sementara di `PendingAuthRegistry` (map in-memory, TTL 10 menit).
    - `pub async fn complete_code_flow(pending: PendingAuth, code: &str, state: &str) -> Result<(), UpstreamError>` — `handle_callback(code, state)`; simpan `AuthorizationManager` yang sudah authorized ke `DbCredentialStore` lewat `OAuthState::into_authorization_manager()`.
    - `pub async fn client_credentials(rec: &McpServerRecord) -> Result<(), UpstreamError>` — `authenticate_client_credentials` + persist.
    - `pub async fn authorized_client(server_id) -> Result<Option<AuthClient<reqwest::Client>>, UpstreamError>` — untuk connector: bila server pakai OAuth2 code, pakai `AuthClient` sehingga 401 memicu refresh otomatis.
  - Handler REST (ditambahkan di Task 6): `POST /api/mcp-servers/:id/oauth/authorize` → `{ authorize_url }`; `GET /api/mcp-servers/:id/oauth/callback?code=&state=` → redirect 302 ke `/workspace/servers?reauth=ok`.
- Catatan implementasi: `public_base_url` dari config wajib; bila kosong → `UpstreamError::Config` dengan pesan `public_base_url is required for OAuth`.

- [ ] **Step 1: Tulis test** — dengan mock OAuth server (`axum` test router yang menyajikan `/.well-known/oauth-protected-resource`, `/.well-known/oauth-authorization-server`, `/authorize`, `/token`):
  - `code_flow_persists_credentials_and_refreshes`: selesaikan flow, assert `authorize_url` memuat `code_challenge_method=S256`; `complete_code_flow` menyimpan credential (query DB → ciphertext tidak memuat token); connector memakai token dari DB; setelah token ditandai kadaluarsa (mock `/token` mengembalikan token baru), call berikutnya memakai token baru tanpa re-auth.
  - `client_credentials_persists`: `client_credentials` → token tersimpan.
  - `missing_public_base_url_is_config_error`.

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Pass + commit** — `feat(mcp): oauth2 flows with encrypted credential store`

### Task 5: Supervisor — status, health, reconnect, refresh tools

**Files:**
- Create: `crates/fmcp-mcp/src/manager.rs`
- Create: `crates/fmcp-mcp/src/manager/backoff.rs`
- Test: `crates/fmcp-mcp/src/manager.rs`

**Interfaces:**
- Produces:
  - **Dua lapis koneksi** (mengikuti keputusan desain 3: sesi upstream per inbound session, channel HTTP di-pool):
    - **Lapisan 1 — probe & discovery (milik supervisor):** `UpstreamManager` memelihara satu koneksi discovery per server untuk `list_all_tools` dan health-check berkala. Koneksi ini yang statusnya dilaporkan ke UI.
    - **Lapisan 2 — sesi per inbound session (milik request):** `UpstreamManager::session(server_id, auth_ctx) -> Result<UpstreamConnection, UpstreamError>` membuat sesi upstream baru lazily untuk satu inbound session (initialize dengan `RelayClient` yang diarahkan ke peer client itu); dibuang saat session inbound berakhir. Channel HTTP (reqwest pool) di-reuse antar sesi — yang murah adalah sesi, bukan koneksi TCP.
  - `fmcp_mcp::manager::UpstreamManager` — `new(repo, crypto, oauth)`:
    - `pub async fn start_all(&self, ct: CancellationToken)` — muat semua server `enabled`, spawn satu supervisor per server (lapisan 1).
    - `pub async fn apply_change(&self, server_id: &str, action: Change) -> Result<(), FmcpError>`; `Change { Added, Updated, Removed, Enabled, Disabled }` — idempoten, membaca DB sendiri (handler menulis dulu); `Updated`/`Removed` menutup semua sesi lapisan 2 yang terbuka untuk server itu.
    - `pub fn status(&self, server_id: &str) -> Option<ServerStatus>` / `statuses()`.
    - `pub fn tools(&self, server_id: &str) -> Option<ToolSnapshot>` (cache lapisan 1; `stale=true` saat status bukan Connected).
    - `pub async fn session(&self, server_id: &str, relay: RelayClient) -> Result<UpstreamConnection, UpstreamError>` — dipakai plan 03 per inbound session.
    - `pub async fn call_probe(&self, server_id: &str, tool: &str, args: Option<JsonObject>) -> Result<CallToolOutcome, UpstreamError>` — hanya untuk tombol Test connection dari UI (memakai lapisan 1); jalur request client memakai `session()`.
    - `pub async fn reconnect_now(&self, server_id: &str) -> Result<(), UpstreamError>`.
  - `Backoff { base: Duration, max: Duration }` — `next(attempt) -> Duration` eksponensial + jitter (`rand`), `base=1s`, `max=60s`.
  - Supervisor loop (lapisan 1): connect → discover (`list_all_tools`) → publish snapshot → tunggu (a) `closed()`, (b) health `ping` 30s, (c) perintah reconnect; error → `Reconnecting` + backoff; `AuthRequired` → `needs_reauth`, berhenti sampai `apply_change`/`reconnect_now`.
  - `tools/list` inbound selalu dari cache; refresh dipicu `tools/list_changed` dari upstream (lewat `ClientHandler::on_tool_list_changed` pada lapisan 1).

- [ ] **Step 1: Tulis test** — upstream in-process yang bisa dimatikan/dihidupkan (listener yang bisa di-`abort`):
  - `status_transitions_connect_and_reconnect`: start → `Connected`; matikan listener → dalam ≤ backoff base+ε status `Reconnecting`; hidupkan kembali listener di port sama → `Connected` lagi; `attempt` kembali 0.
  - `only_one_discovery_connection_per_server`: field test `spawn_count` (AtomicUsize) — setelah 3 siklus putus/sambung nilainya tidak bertambah (lapisan 1 dipakai ulang oleh loop yang sama).
  - `tools_served_from_cache_while_down`: setelah mati, `tools()` masih mengembalikan snapshot dengan `stale=true` dan `call_probe` → `Unavailable` dalam < 500ms.
  - `stale_tools_refresh_on_notification`: upstream mengirim `notify_tool_list_changed` setelah menambah tool; dalam ≤ 1s `tools()` memuat tool baru.
  - `session_is_per_call_and_reused_channel`: dua panggilan `session()` berturut-turut membuat dua `UpstreamConnection` (diuji: session id upstream berbeda), tetapi jumlah koneksi TCP reqwest pool untuk host itu tidak bertambah (verifikasi via counter di handler test).

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Pass + commit** — `feat(mcp): upstream supervisor with status, backoff, tool cache`

### Task 6: REST — mcp-servers CRUD, test, status, oauth

**Files:**
- Create: `crates/fmcp-server/src/handlers/mcp_servers.rs`
- Modify: `crates/fmcp-server/src/state.rs` (tambah `upstreams: Arc<UpstreamManager>` dan `oauth: Arc<OAuthFlow>`, dibangun dari `AppStateBuilder`)
- Modify: `crates/fmcp-server/src/lib.rs` (daftarkan route)
- Test: `crates/fmcp-server/tests/mcp_servers_routes.rs`

**Interfaces:**
- Endpoints (semua di balik middleware auth plan 01):
  - `GET /api/mcp-servers` → `Vec<McpServerSummary + { status: ServerStatus }>`
  - `POST /api/mcp-servers` body: `{ slug, name, transport, url?, command?, args?, env?, auth_mode, auth: {...} }` → 201 `McpServerSummary`
  - `PUT /api/mcp-servers/:id` (partial: field absen = tak berubah; secret absen = pakai yang tersimpan — **tidak** pernah membaca nilai lama untuk ditulis balik, merge di SQL transaction seperti aturan Bifrost)
  - `DELETE /api/mcp-servers/:id` → 204
  - `POST /api/mcp-servers/:id/test` → `{ status: ServerStatus, tools: usize }` (memaksa reconnect)
  - `GET /api/mcp-servers/:id/tools` → `ToolSnapshot`
  - `POST /api/mcp-servers/:id/oauth/authorize`, `GET /api/mcp-servers/:id/oauth/callback`
- Validasi: `transport=stdio` wajib `command`, tanpa `url`; `transport=http|sse` wajib `url` dengan skema http(s); `auth_mode=api_key` wajib `auth.api_key`; `oauth2_client_credentials` wajib `token_url`+`client_id`+`client_secret`; `oauth2_code` wajib `client_id` + `public_base_url` terkonfigurasi. Pelanggaran → 400 `validation_error` dengan field yang salah.
- Setelah tiap write sukses → `upstreams.apply_change(id, Added|Updated|Removed)`; bila `apply_change` gagal → 500 `saved_not_applied` (write tetap tersimpan).

- [ ] **Step 1: Tulis test** — router + upstream in-process:
  - `create_list_update_delete_roundtrip` (secret tidak pernah kembali; `has_api_key=true`).
  - `update_without_secret_keeps_previous` (setelah PUT tanpa secret, koneksi masih berhasil memakai key lama).
  - `create_stdio_without_command_is_400`.
  - `test_endpoint_reports_tools_count`.
  - `status_reflects_disabled_after_disable`.

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Pass + commit** — `feat(server): mcp server CRUD, test and oauth routes`

### Task 7: Katalog bawaan

**Files:**
- Create: `crates/fmcp-store/src/catalog.rs` (data statis) + `migrations/0005_catalog.sql`
- Create: `crates/fmcp-server/src/handlers/catalog.rs` (`GET /api/catalog`)
- Modify: `crates/fmcp-store/src/lib.rs` (seed saat migrasi lewat `boot::seed_catalog`, bukan di SQL supaya `verified_at` mudah diperbarui)
- Test: `crates/fmcp-store/src/catalog.rs`

**Interfaces:**
- `fmcp_store::catalog::CATALOG: &[CatalogEntry]` — `CatalogEntry { slug, name, description, transport, url, auth_mode, doc_url, verified_at }` untuk 6 entri:
  - `canva` — Streamable HTTP, `https://mcp.canva.com/mcp`, OAuth2 code (`https://www.canva.dev/docs/apps/mcp`), verified 2026-12-09 (probe 401).
  - `notion` — Streamable HTTP, `https://mcp.notion.com/mcp`, OAuth2 code (`https://developers.notion.com/guides/mcp/get-started-with-mcp`), probe 401.
  - `context7` — Streamable HTTP, `https://mcp.context7.com/mcp`, API key (header `CONTEXT7_API_KEY`, opsional — tanpa key tetap melayani), probe 400.
  - `exa` — Streamable HTTP, `https://mcp.exa.ai/mcp`, API key (query param `exaApiKey`), probe 406.
  - `shadcn` — STDIO, `command: npx`, `args: ["-y","shadcn@latest","mcp"]` (`https://ui.shadcn.com/docs/mcp`).
  - `github` — Streamable HTTP, `https://api.githubcopilot.com/mcp/`, API key (header `Authorization: Bearer <PAT>`), probe 401.
- Seed: untuk setiap entri yang belum ada di `mcp_servers` (slug), insert dengan `enabled=false`; entri yang ada tidak disentuh (admin sudah mengubahnya).
- `GET /api/catalog` → `Vec<CatalogEntry + { configured: bool }>`.

- [ ] **Step 1: Tulis test** — `seeding_is_idempotent` (boot dua kali → 6 baris, tidak 12); `existing_rows_untouched` (ubah name lalu seed ulang, name tetap); `all_entries_have_verification_date`.

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement** + boot memanggil seed setelah migrasi.

- [ ] **Step 4: Pass + full green** — `mise exec -- cargo test --workspace && mise exec -- cargo clippy --workspace --all-targets -- -D warnings`

- [ ] **Step 5: Commit** — `feat: built-in MCP catalog (canva, notion, context7, exa, shadcn, github)`

## Catatan untuk pelaksana

- Bila `rmcp` 0.9.1 tidak ter-compile dengan Rust 1.100+ karena `edition2024` atau API `reqwest` yang berubah, **jangan** menaikkan versi rmcp; sesuaikan `reqwest` ke versi yang diminta `cargo tree -i reqwest`, dan catat penyimpangan di `docs/rmcp-pin.md`.
- `rmcp` 0.9.1 `StreamableHttpServerConfig` hanya punya `sse_keep_alive` + `stateful_mode`; jangan memakai nama builder 3.x.