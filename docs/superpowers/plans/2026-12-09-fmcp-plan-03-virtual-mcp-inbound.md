# FMCP Plan 03 — Virtual MCP, Virtual Keys, Inbound Server

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** MCP client (Claude Code, Cursor, dll) bisa connect ke FMCP memakai virtual key — via Streamable HTTP, SSE, atau STDIO bridge — dan hanya melihat/memanggil tool yang diizinkan oleh grant key-nya; Virtual MCP mengomposisikan tool dari beberapa upstream; permintaan server-initiated (sampling/elicitation/roots) dan notifikasi diteruskan ke client asli.

**Architecture:** `fmcp-server` menambah endpoint MCP inbound; `fmcp-mcp` menambah `InboundServer` (per-session handler yang menyusun tool view dari `UpstreamManager`) dan `SseInbound` (wire 2024-11-05 ditulis di atas axum + `sse-stream`). Matcher grant/filter adalah fungsi murni di `fmcp-core`. Relay server-initiated memakai `RelayHandle` yang sama dari plan 02 dengan callback yang diarahkan ke peer client inbound.

**Tech Stack:** seperti plan 02, ditambah `sse-stream = "=0.2.6"` (versi yang dipakai rmcp 0.9.1), `sha2 = "=0.10.9"` (hash token key), `subtle` (perbandingan konstan-waktu), `futures = "=0.3.34"`, `glob = "=0.3.4"` (matcher, di crate `fmcp-core`), `criterion = "=0.8.2"` (dev, benchmark).

**Spec:** Goals 2, 3, 4, 10; Topologi endpoint; keputusan 1–5, 9; Risks 2–3.

## Global Constraints

- Semua constraint plan 01–02.
- Virtual key token: `fmk_` + 32 byte acak base64url (43 char) → total 47 char. Yang disimpan: `sha256(token)` hex + 8 char prefix untuk tampilan. Token plaintext hanya muncul di respons create (sekali).
- Header inbound: `Authorization: Bearer <token>` atau `x-api-key: <token>`; keduanya diterima; bila dua-duanya ada dan berbeda → 401.
- Nama tool ter-expose: `__<server_slug>__<tool>` untuk upstream langsung dan `__<vmcp_slug>__<tool>` untuk virtual MCP; `__` di nama asli di-escape menjadi `_u_` saat memetakan (uji roundtrip).
- Matcher wildcard: `*` (satu segmen, tidak melewati `__`? — **tidak**, glob penuh atas nama asli), `?`, case-sensitive, full-match (`glob::Pattern::matches`).
- Grant hanya mempersempit; include menang atas exclude; key yang di-grant upstream langsung tetap tidak melihat tool yang disembunyikan VMCP yang memuat server itu **hanya bila key tidak di-grant server itu secara langsung** — lihat Task 2 (aturan eksplisit).

## Review Focus

1. **Key tanpa grant tidak melihat tool sama sekali** — `tools/list` kosong, bukan 403 per tool. Uji Task 5.
2. **Grant tidak bisa melebarkan**: key yang hanya di-grant VMCP tidak melihat tool yang di-exclude VMCP itu. Uji Task 2 & 5.
3. **Tool call ke tool yang tak terlihat** dijawab JSON-RPC error `-32601` (method not found), bukan detail internal. Uji Task 5.
4. **Relay dua upstream bersamaan**: dua upstream meminta sampling pada satu session inbound; keduanya mendapat balasan yang benar (remap id). Uji Task 6.
5. **SSE inbound menutup resource** saat client disconnect (sesi dihapus, task upstream ditutup). Uji Task 4 dengan assert terhadap `sessions_active` counter.

---

### Task 1: Skema — virtual MCP, grants, virtual keys

**Files:**
- Create: `crates/fmcp-store/migrations/0006_virtual_mcp.sql`
- Create: `crates/fmcp-store/migrations/0007_virtual_keys.sql`
- Create: `crates/fmcp-store/src/virtual.rs`
- Test: `crates/fmcp-store/src/virtual.rs`

**Interfaces:**
- Tabel `virtual_mcps(id, slug UNIQUE, name, description, created_at, updated_at)`.
- Tabel `virtual_mcp_tools(id, vmcp_id FK CASCADE, server_id FK CASCADE, tool_pattern, mode TEXT CHECK(mode IN ('include','exclude')), UNIQUE(vmcp_id, server_id, tool_pattern, mode))`.
- Tabel `virtual_keys(id, name, token_hash UNIQUE, token_prefix, created_at, expires_at NULL, revoked_at NULL, last_used_at NULL)`.
- Tabel `virtual_key_grants(id, key_id FK CASCADE, target_kind TEXT CHECK IN ('server','vmcp'), target_id TEXT, tool_pattern TEXT NULL, mode TEXT CHECK IN ('include','exclude','all'), UNIQUE(key_id, target_kind, target_id, tool_pattern, mode))`. Target divalidasi di aplikasi (FK polimorfik tidak didukung SQLite).
- Produces:
  - `fmcp_store::VirtualRepo` — `new(pool, crypto)`:
    - VMCP: `create_vmcp(&NewVmcp) -> Result<Vmcp, FmcpError>`, `update_vmcp`, `get_vmcp(id)`, `get_vmcp_by_slug(slug)`, `list_vmcps()`, `set_vmcp_tools(vmcp_id, &[VmcpToolRule])`, `delete_vmcp(id)`.
    - Keys: `create_key(&NewKey) -> Result<(VirtualKey, String /*plaintext*/), FmcpError>`, `list_keys()`, `get_key(id)`, `get_key_by_token_hash(hash)`, `revoke_key(id)`, `set_grants(key_id, &[Grant])`, `grants_for_key(key_id)`, `touch_last_used(id, now)`.
  - Tipe publik: `VmcpToolRule { server_id, tool_pattern, mode: RuleMode }`, `Grant { target: GrantTarget, tool_pattern: Option<String>, mode: GrantMode }` dengan `GrantTarget { Server(String), Vmcp(String) }`, `RuleMode { Include, Exclude }`, `GrantMode { All, Include, Exclude }`.

- [ ] **Step 1: Tulis test** — FK cascade (hapus VMCP → rules hilang; hapus server → rules hilang); create key mengembalikan plaintext `fmk_...` 47 char dan DB hanya menyimpan hash; `get_key_by_token_hash` menemukan; revoke → `get_key_by_token_hash` tetap menemukan tetapi `revoked_at` terisi; grant unik.

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Pass + commit** — `feat(store): virtual mcp, grants, virtual keys`

### Task 2: Matcher murni + resolusi tool view

**Files:**
- Create: `crates/fmcp-core/src/grants.rs`
- Modify: `crates/fmcp-core/Cargo.toml` (tambah `glob = workspace = true`)
- Test: `crates/fmcp-core/src/grants.rs`

**Interfaces:**
- Produces:
  - `fmcp_core::grants::Pattern` — pembungkus `glob::Pattern` dengan `Pattern::parse(&str) -> Result<Pattern, FmcpError>`; `matches(&self, name: &str) -> bool` (full-match, case-sensitive); `*` cocok juga dengan `__` (glob standar).
  - `fmcp_core::grants::ToolRef { server_slug: String, tool: String }` → `exposed_name()` = `format!("__{}__{}", escape(slug), escape(tool))`; `parse_exposed(&str) -> Option<ToolRef>` (roundtrip).
  - `fmcp_core::grants::visible_tools(key_grants: &[ResolvedGrant], vmcp_rules: &[ResolvedVmcpRule], upstreams: &[UpstreamTools]) -> Vec<ExposedTool>`:
    - `UpstreamTools { server_id, slug, tools: Vec<ToolDef> }`, `ResolvedGrant { target: GrantTarget, tool_pattern, mode }`, `ResolvedVmcpRule { server_id, tool_pattern, mode }`, `ExposedTool { exposed_name, source: ToolSource, tool_def }`, `ToolSource { Server(server_id, tool), Vmcp(vmcp_id, server_id, tool) }`.
    - **Aturan**:
      1. Untuk tiap server: tool lolos bila (tidak ada grant untuk server itu) → tidak tampil; (grant `All`) → tampil; (grant `Include`) → tampil hanya bila pattern cocok; (grant `Exclude`) → tampil kecuali pattern cocok.
      2. Untuk tiap VMCP yang di-grant: view = tool server yang lolos aturan VMCP (include menang atas exclude; bila VMCP tak punya rule untuk server itu, tool server itu **tidak** ikut), lalu dipersempit oleh grant `Include`/`Exclude` level key untuk target VMCP itu.
      3. Bila key di-grant server langsung **dan** VMCP yang memuat server itu: yang tampil adalah union dari dua view; tidak ada aturan yang bisa menyembunyikan tool server dari view langsung (itu tanggung jawab grant langsung).
      4. Duplikat nama ter-expose di dua sumber (mis. server di-grant langsung dan VMCP bernama sama) → VMCP menang; tidak ada dua entri dengan `exposed_name` sama.
  - Fungsi ini **murni** (tanpa I/O) — input dirakit handler.

- [ ] **Step 1: Tulis test** — tabel kasus (pattern, grant, vmcp rules) → expected visible set; khusus: `exclude_never_hidden_by_key_grant` (key grant `All` tetap tidak memunculkan tool yang di-exclude VMCP untuk jalur VMCP), `direct_grant_is_union`, `include_beats_exclude`, `escaped_names_roundtrip` (`tool "__x"` → `_u_x` → parse balik).

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Pass + commit** — `feat(core): grant and VMCP tool visibility matcher`

### Task 3: Virtual key auth + token endpoint

**Files:**
- Create: `crates/fmcp-auth/src/virtual_key.rs`
- Create: `crates/fmcp-server/src/handlers/virtual_keys.rs`
- Create: `crates/fmcp-server/src/handlers/virtual_mcp.rs`
- Modify: `crates/fmcp-server/src/lib.rs` (route + `AuthenticatedKey` extension)
- Test: `crates/fmcp-server/tests/virtual_keys_routes.rs`

**Interfaces:**
- `fmcp_auth::VirtualKeyAuth` — `new(repo: Arc<VirtualRepo>)`; `authenticate(token: &str) -> Result<VirtualKey, FmcpError>` (hash sha256 → lookup; revoked/expired → `FmcpError::Auth("invalid_api_key")` dengan pesan identik untuk semua kegagalan dan waktu konstan via `subtle::ConstantTimeEq` pada hash lookup); `touch(id)`.
- Admin REST (di balik auth admin):
  - `GET /api/virtual-keys` (tanpa token), `POST /api/virtual-keys` → 201 `{ id, name, token: "fmk_...", expires_at }` (**satu-satunya** tempat token muncul), `DELETE /api/virtual-keys/:id` (revoke), `PUT /api/virtual-keys/:id/grants` body `{ grants: [{ target_kind, target_id, tool_pattern?, mode }] }`.
  - `GET /api/virtual-mcp`, `POST /api/virtual-mcp`, `PUT /api/virtual-mcp/:id`, `DELETE /api/virtual-mcp/:id`, `PUT /api/virtual-mcp/:id/tools`.
  - `GET /api/virtual-mcp/:id/preview-tools` → `{ exposed_name, server_slug, tool }[]` — memakai `visible_tools` yang sama dengan jalur MCP (tanpa grant key; hanya aturan VMCP), sehingga UI menampilkan persis apa yang akan terlihat. Dipakai plan 04 Task 3.
- MCP inbound auth extractor: membaca Bearer / `x-api-key`, memanggil `VirtualKeyAuth::authenticate`, menyimpan `AuthenticatedKey { key_id, grants }` di `RequestContext.extensions` (lewat layer axum yang menyisipkan ke `http::request::Parts` — tersedia di `RequestContext.extensions` bila service factory menerima `Extension`).

- [ ] **Step 1: Tulis test** — create key → token hanya di respons; revoke → 401 di endpoint MCP; expired → 401; grants disimpan & dibaca; dua header berbeda → 401; token salah format → 401 (bukan 500).

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Pass + commit** — `feat: virtual key auth, key and virtual MCP admin routes`

### Task 4: Inbound Streamable HTTP + SSE (union & per-slug)

**Files:**
- Create: `crates/fmcp-mcp/src/inbound/mod.rs`
- Create: `crates/fmcp-mcp/src/inbound/handler.rs` (implementasi `rmcp::ServerHandler`)
- Create: `crates/fmcp-mcp/src/inbound/sse.rs` (wire 2024-11-05: `GET /mcp/<slug>/sse` + `POST /mcp/<slug>/messages?sessionId=`)
- Modify: `crates/fmcp-server/src/lib.rs` (mount `/mcp`, `/mcp/:slug`, `/mcp/sse`, `/mcp/:slug/sse`, `/mcp/:slug/messages`)
- Test: `crates/fmcp-mcp/tests/inbound_http.rs`

**Interfaces:**
- `InboundHandler` — `Clone`, menyimpan `Arc<UpstreamManager>`, `Arc<VirtualRepo>`, `SessionScope { Union, Slug(String) }`, dan `SessionRelay` (map id → peer client).
  - **Satu `InboundHandler` per session inbound** (dibuat oleh service factory), memegang `HashMap<server_id, UpstreamConnection>` = sesi lapisan 2 yang dibuka lazily lewat `UpstreamManager::session(..)`; `Drop`/penutupan session menutup semuanya. Tool definitions dibaca dari `UpstreamManager::tools(..)` (cache lapisan 1), bukan dari sesi lapisan 2 — supaya `tools/list` murah dan tidak memaksa sesi upstream dibuka.
  - `get_info()` → `ServerInfo { protocol_version: default, capabilities: ServerCapabilities { tools: Some(default), .. }, server_info: Implementation { name: "fmcp", version: env!("CARGO_PKG_VERSION"), .. } }`.
  - `list_tools()` → rakit `visible_tools` (Task 2) lalu petakan ke `rmcp::model::Tool` (`input_schema: Arc<JsonObject>` dari `ToolDef.input_schema`).
  - `call_tool(req)` → parse `exposed_name` → bila tak terlihat oleh scope key → `McpError::method_not_found`; bila terlihat → ambil/buat sesi lapisan 2 (`UpstreamManager::session(server_id, relay untuk session ini)`) lalu `UpstreamConnection::call_tool(...)`; petakan `CallToolOutcome` → `CallToolResult`; error → `client_rpc_error` (Task 5).
  - `on_progress`, `on_cancelled` diteruskan ke upstream yang sedang melayani request itu (map `request_id → server_id` di `SessionRelay`).
- Mount:
  - `/mcp` → `StreamableHttpService::new(factory, LocalSessionManager::default().into(), StreamableHttpServerConfig { stateful_mode: true, sse_keep_alive: Some(15s) })`; factory membaca `SessionScope::Union` + key dari `Extension` request (dari layer auth).
  - `/mcp/:slug` → service yang sama dengan `SessionScope::Slug(slug)`; bila VMCP tak ada atau tidak di-grant → factory mengembalikan error → HTTP 403 dengan body `ApiError`.
  - SSE inbound: implementasi sendiri; `GET` mengembalikan stream `event: endpoint` (`/mcp/<slug>/messages?sessionId=<id>`) lalu `event: message`; `POST` menerima `ClientJsonRpcMessage` JSON, meneruskannya ke transport sesi (`OneshotTransport` untuk stateless, `SinkStreamTransport` untuk stateful).
- Header wajib dari client diteruskan ke `RequestContext.extensions` (bagian dari service factory) — dipakai untuk key.

- [ ] **Step 1: Tulis test** (memakai `reqwest` sebagai client MCP mentah; tidak lewat UI):
  - `union_lists_only_granted_tools`: dua upstream in-process (echo1, echo2); key grant hanya echo1 → `tools/list` memuat tool echo1 saja.
  - `per_slug_lists_vmcp_tools`: VMCP memilih subset → `/mcp/<slug>` hanya subset itu.
  - `call_unlisted_tool_is_method_not_found`: call tool echo2 → JSON-RPC `-32601`.
  - `sse_endpoint_event_then_message_works`: buka `GET /mcp/<slug>/sse`, baca `endpoint` event, POST `initialize` ke URL itu, baca `event: message` berisi respons initialize.
  - `sse_disconnect_closes_session`: putus stream → `sessions_active` (counter test) kembali 0 dalam ≤2s.

- [ ] **Step 2: Run, fail.**

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Pass + commit** — `feat(mcp): inbound streamable http and legacy sse per key scope`

### Task 5: Abstraksi error client + filter keyed-token

**Files:**
- Create: `crates/fmcp-server/src/handlers/mcp_errormap.rs`
- Test: `crates/fmcp-server/tests/mcp_error_abstraction.rs`

**Interfaces:**
- Semua error yang keluar ke MCP client lewat satu fungsi: `fn client_rpc_error(e: UpstreamError) -> McpError` dengan pesan tetap per kategori:
  - `Unavailable` → code `-32603`, message `"upstream unavailable"`.
  - `AuthRequired` → code `-32603`, message `"upstream authorization required"`.
  - `Protocol` → code `-32603`, message `"upstream protocol error"`.
  - `Config` → code `-32603`, message `"upstream configuration error"`.
  - Tidak ada `data` yang memuat detail; detail asli hanya `tracing::warn!(server_id, detail = %e.detail, "upstream error")`.
- Test memindai seluruh `crates/*/src` dan memastikan hanya `mcp_errormap.rs` yang membuat `McpError` di jalur client, serta gagal bila ada string `{e}`/`format!("{err}")` di pesan client (regex).

- [ ] **Step 1: Tulis test** (parameterized untuk 4 kategori; assert `data.is_none()` dan message persis).
- [ ] **Step 2: Run, fail.** — [ ] **Step 3: Implement.** — [ ] **Step 4: Pass + commit** — `feat(server): client errors are abstracted by category`

### Task 6: Relay server-initiated (sampling, elicitation, roots, notifikasi)

**Files:**
- Modify: `crates/fmcp-mcp/src/inbound/handler.rs` (`RelayClient` yang meneruskan ke peer client)
- Create: `crates/fmcp-mcp/src/inbound/relay.rs`
- Test: `crates/fmcp-mcp/tests/relay.rs`

**Interfaces:**
- `SessionRelay` — menyimpan `Weak<Peer<RoleServer>>` per session (peer client inbound). `RelayClient` (dipakai connector plan 02) memanggil:
  - `create_message(params)` → `client_peer.create_message(params)` (rmcp 0.9.1: `Peer<RoleServer>::create_message`); error client → `McpError` bermakna (`-32603` "client does not support sampling" bila client tak mendeklarasi capability).
  - `create_elicitation` → `client_peer.create_elicitation`.
  - `list_roots` → `client_peer.list_roots`.
  - `on_progress` upstream → `client_peer.notify_progress` (hanya bila request tersebut berasal dari client itu, dicocokkan via `request_id`).
  - `on_logging_message`, `on_tool_list_changed` → diteruskan ke `client_peer.notify_*` (jangan diteruskan bila tidak ada session aktif; drop dengan `tracing::debug`).
- Capability negotiation: `get_info()` inbound mendeklarasikan tools saja. Untuk relay, `RelayClient` harus tahu capability client: rmcp 0.9.1 menyimpannya di `peer.peer_info()` (bawaan `initialize` client) — verifikasi saat implementasi; bila tidak tersedia, simpan sendiri di `SessionRelay` saat `initialize` lewat `handle_request` (InitializeRequest).
- Dedupe: dua upstream berbeda mengirim progress untuk request yang sama → diteruskan dengan `progressToken` asli, tidak di-remap.

- [ ] **Step 1: Tulis test** — client MCP tiruan (`ClientHandler` yang menerima sampling & elicitation):
  - `one_upstream_sampling_reaches_client`.
  - `two_upstreams_sampling_same_session_both_answered` (Review Focus 4).
  - `client_without_sampling_gets_clean_error` (bukan panic, bukan hang).
  - `tool_list_changed_forwarded` (upstream mengubah daftar → client menerima `notifications/tools/list_changed` dari FMCP).
- [ ] **Step 2: Run, fail.** — [ ] **Step 3: Implement.** — [ ] **Step 4: Pass + commit** — `feat(mcp): relay server-initiated requests and notifications to clients`

### Task 7: STDIO bridge subcommand

**Files:**
- Create: `crates/fmcp-mcp/src/stdio_bridge.rs`
- Modify: `crates/fmcp/src/cli.rs` (subcommand `stdio`)
- Modify: `crates/fmcp/src/main.rs`
- Test: `crates/fmcp/tests/stdio_bridge.rs`

**Interfaces:**
- `fmcp stdio --url <fmcp-base-url> --key <vk> [--slug <vmcp>]` — proses lokal: STDIO ↔ MCP client; meneruskan ke `<url>/mcp/<slug>` atau `<url>/mcp` dengan header `Authorization: Bearer <key>`.
- **Implementasi (level wire JSON-RPC, bukan trait handler)** — bridge adalah proxy dua arah:
  1. Baca `ClientJsonRpcMessage` dari STDIO (newline-delimited JSON; `tokio_util::codec::LinesCodec`).
  2. POST setiap pesan ke `<url>/mcp[/<slug>]` dengan `Authorization: Bearer <key>` dan `Accept: application/json, text/event-stream`.
  3. Simpan `Mcp-Session-Id` dari respons `initialize`, sertakan di POST berikutnya (server rmcp 0.9.1 default `stateful_mode=true`).
  4. Setelah initialize sukses, buka `GET <url>/mcp[/<slug>]` dengan header sesi + `Last-Event-ID` untuk stream `text/event-stream`; setiap event → tulis `data`-nya ke stdout (`ServerJsonRpcMessage`).
  5. Request server→client (sampling/elicitation/roots) datang di stream itu sebagai request JSON-RPC — bridge menuliskannya ke stdout; jawaban client dari stdin di-POST seperti pesan lain (id asli dipertahankan; satu sesi = satu client, tidak perlu remap).
  6. Shutdown: EOF stdin → `DELETE` sesi (header sesi) → exit 0.
  - Test memakai FMCP in-process penuh (server + upstream echo) dan client MCP STDIO sungguhan (`().serve(TokioChildProcess::new(...))`) terhadap bridge sebagai child process.

- [ ] **Step 1: Tulis test** — `bridge_lists_and_calls`, `bridge_relays_sampling_request`.
- [ ] **Step 2: Run, fail.** — [ ] **Step 3: Implement.** — [ ] **Step 4: Pass + commit** — `feat(mcp): stdio bridge subcommand`

### Task 8: End-to-end acceptance (kriteria sukses 1–2)

**Files:**
- Create: `crates/fmcp/tests/acceptance_v1.rs`
- Create: `docs/manual/acceptance-v1.md`

**Interfaces:**
- Test end-to-end: boot server with 2 upstream echo mock (satu mewakili "github", satu "notion"), buat key dengan grant ke salah satunya, connect client MCP, assert:
  - `tools/list` memuat hanya tool server yang di-grant;
  - `tools/call` tool yang di-grant sukses, tool tak di-grant → `-32601`;
  - per-slug VMCP dengan include subset → hanya subset itu terlihat.
- `docs/manual/acceptance-v1.md` — langkah manual dengan Claude Code +
  GitHub MCP asli: perintah `claude mcp add --transport http fmcp <url>/mcp --header "Authorization: Bearer fmk_..."`, hasil yang diharapkan, dan cara mengecek log.

- [ ] **Step 1: Tulis test.** — [ ] **Step 2: Run, pass.** — [ ] **Step 3: Full green** — `cargo test --workspace`, `clippy -D warnings`, `fmt --check`, plus test larangan `rmcp::` di luar `fmcp-mcp`. — [ ] **Step 4: Commit** — `test: v1 acceptance and manual checklist`
### Task 9: Benchmark overhead request path

**Files:**
- Create: `crates/fmcp-mcp/benches/proxy_overhead.rs`
- Modify: `crates/fmcp-mcp/Cargo.toml` (`[[bench]] name = "proxy_overhead" harness = false`)
- Modify: `README.md` (angka hasil + tanggal pengukuran)

**Interfaces:**
- Benchmark memakai upstream in-process (echo) dan jalur penuh lapisan 2 (buwat `session()` + `call_tool`, tanpa HTTP inbound dan tanpa auth key) untuk mengukur **overhead proxy**: waktu `call_tool` lewat FMCP dikurangi waktu echo upstream murni, dengan `criterion` (sample 100, warmup 1s, `--measurement-time 10s`).
- Target spec: overhead < 5 ms p99. `criterion` tidak memberi p99 langsung; catat `median` dan `mean`, serta jalankan `--profile-time 10` bila perlu. Angka diterima bila `mean < 2 ms` (margin di bawah target p99).

- [ ] **Step 1: Tulis benchmark.**
- [ ] **Step 2: Jalankan** — `mise exec -- cargo bench -p fmcp-mcp --bench proxy_overhead`; catat hasil.
- [ ] **Step 3: Tulis angka ke README** (tabel: tanggal, commit, median, mean).
- [ ] **Step 4: Commit** — `perf: proxy overhead benchmark`
