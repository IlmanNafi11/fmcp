# FMCP STDIO Runtime Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make STDIO upstreams work in the slim `fmcp:beta` Docker image by resolving `command` through a pinned, checksum-verified, on-demand managed-runtime cache — and make every resolution failure diagnosable and parked instead of retried blindly forever.

**Architecture:** A new `connect::runtime` module owns a compiled-in catalog (Node, uv, Bun; python via uv), arch/libc detection, a non-fetching resolvability probe, and a serialized fetch/install pipeline under `<data_dir>/runtimes/<arch>-<libc>/<runtime>/<version>/`. `stdio::connect_wrapped` resolves the command before spawning (path → host PATH → managed cache → fetch). The supervisor parks `UpstreamError::Config` as `ServerStatus::Failed` and logs raw `detail` to tracing only.

**Tech Stack:** Rust 2024 workspace (`fmcp-core`, `fmcp-mcp`, `fmcp-server`, `fmcp`), `reqwest` (rustls) for downloads, new pinned deps `tar`, `flate2`, `xz2`, `zip` for extraction, `async-trait` for the injectable fetcher, axum handlers for the probe fields, React/TS admin UI.

**Spec:** `docs/superpowers/specs/2026-12-14-fmcp-stdio-runtime-design.md` (D1–D14, Q1–Q5 resolved; read it before starting — every task argues from it)

## Global Constraints

- No new suppression comments (Rust allow attributes, ESLint disables, noqa); no stubs (Rust unimplemented macros); no skipped/deleted tests without a reason in the commit message.
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all -- --check` clean.
- `rmcp::` stays out of every crate except `fmcp-mcp` (`scripts/check-arch.sh`).
- Raw upstream error detail reaches **tracing only**; events carry stable `client_code` strings; API responses carry curated, secret-free text (`Event.detail` doc: `crates/fmcp-core/src/events.rs:68`).
- New dependency versions pinned exact (`=x.y.z`), `cargo deny check` green.
- Every fetched asset is keyed per `(arch, libc)`; no entry may assume one arch's asset exists on another (Node has **no** arm64-musl build).
- Unit tests never touch the network; the fetcher is injected.
- Changed-line Rust coverage ≥ 80%; `cargo test --workspace` green at task end.
- UI strings English; `data-testid` on every interactive element; `ui/package.json` pins exact versions.
- `CONSTRAINTS.md` is not weakened.

## Review Focus

1. **A command that exists on the host must keep working exactly as before** — binary-mode operators who installed `npx` themselves must not gain a managed download, a different `PATH`, or a changed `HOME`/`TMPDIR`. Pinned by Task 4's host-hit test.
2. **A command that can never run must not retry forever** — the reported bug. `Config` parks as `Failed` with an operator-visible reason; a transient failure still backs off. Pinned by Task 5's park/backoff tests.
3. **A download that fails must not leave a half-installed runtime** — checksum mismatch, torn `.tmp`, concurrent first-connects, oversize archives leave either a verified `.ok` tree or nothing. Pinned by Task 3's tests.
4. **A missing runtime must never be spawned as a bare name** — no "hope it's on PATH" fallback after resolution fails, and the child env must not silently lose the managed `bin/` prepend. Pinned by Task 4's resolution/env tests.
5. **Probe paths must never download** — an admin list/GET must not spend bandwidth or disk. Pinned by Task 6's counting-fetcher test.

---

### Task 1: Config keys for the runtime cache

**Files:**
- Modify: `crates/fmcp-core/src/config.rs:36-44` (`ConfigFile`), `:55-82` (`Config`), `:101-180` (`from_parts`)
- Test: `crates/fmcp-core/src/config.rs` (`mod tests`)

**Interfaces:**
- Produces on `Config`: `pub stdio_runtimes_enabled: bool`, `pub stdio_runtime_dir: Option<PathBuf>`, `pub stdio_fetch_timeout_secs: u64`.
- File keys `stdio_runtimes_enabled`, `stdio_runtime_dir`, `stdio_fetch_timeout_secs`; env `FMCP_STDIO_RUNTIMES_ENABLED`, `FMCP_STDIO_RUNTIME_DIR`, `FMCP_STDIO_FETCH_TIMEOUT_SECS`.
- Defaults: `true`, `None` (caller resolves `<data_dir>/runtimes`), `300`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn stdio_runtime_defaults_and_overrides() {
    let cfg = Config::from_parts(None, &[]).unwrap();
    assert!(cfg.stdio_runtimes_enabled);
    assert_eq!(cfg.stdio_runtime_dir, None);
    assert_eq!(cfg.stdio_fetch_timeout_secs, 300);

    let env = [
        ("FMCP_STDIO_RUNTIMES_ENABLED", "false"),
        ("FMCP_STDIO_RUNTIME_DIR", "/srv/rt"),
        ("FMCP_STDIO_FETCH_TIMEOUT_SECS", "45"),
    ];
    let cfg = Config::from_parts(None, &env).unwrap();
    assert!(!cfg.stdio_runtimes_enabled);
    assert_eq!(cfg.stdio_runtime_dir.as_deref(), Some(std::path::Path::new("/srv/rt")));
    assert_eq!(cfg.stdio_fetch_timeout_secs, 45);

    assert!(Config::from_parts(None, &[("FMCP_STDIO_RUNTIMES_ENABLED", "maybe")]).is_err());
    assert!(Config::from_parts(None, &[("FMCP_STDIO_FETCH_TIMEOUT_SECS", "0")]).is_err());
}
```

- [ ] **Step 2: Run to verify it fails** — `mise exec -- cargo test -p fmcp-core config::tests::stdio_runtime_defaults_and_overrides` → FAIL (fields do not exist).
- [ ] **Step 3: Implement** the three fields in `ConfigFile`/`Config` and parse them in `from_parts` beside `FMCP_TRUSTED_HOSTS` (bool via `parse_bool`; timeout via a `parse_u64` that rejects `0`); file values first, env overrides after.
- [ ] **Step 4: Run to verify it passes** — same command → PASS; then `mise exec -- cargo test -p fmcp-core`.
- [ ] **Step 5: Commit** — `feat(config): stdio managed-runtime keys`.

---

### Task 2: Runtime catalog, arch/libc detection, non-fetching probe

**Files:**
- Create: `crates/fmcp-mcp/src/connect/runtime.rs`
- Modify: `crates/fmcp-mcp/src/connect.rs:1-20` (add `pub mod runtime;`)
- Test: `crates/fmcp-mcp/src/connect/runtime.rs` (`mod tests`)

**Interfaces:**
- Produces:
  - `pub enum Arch { X86_64, Aarch64 }`, `pub enum Libc { Gnu, Musl }`, `pub enum ArchiveFormat { TarGz, TarXz, Zip }` (all `Copy, PartialEq, Eq, Debug`)
  - `pub struct RuntimeAsset { pub arch: Arch, pub libc: Libc, pub format: ArchiveFormat, pub url: &'static str, pub sha256: &'static str, pub hosts: &'static [&'static str] }`
  - `pub struct ManagedRuntime { pub id: &'static str, pub version: &'static str, pub launchers: &'static [&'static str], pub assets: &'static [RuntimeAsset] }`
  - `pub fn catalog() -> &'static [ManagedRuntime]`
  - `pub fn runtime_for_command(command: &str) -> Option<&'static ManagedRuntime>` (basename match against `launchers`; a command containing `/` never matches)
  - `pub fn host_arch() -> Arch`, `pub fn host_libc() -> Libc` (`/lib/ld-musl-x86_64.so.1` or `/lib/ld-musl-aarch64.so.1` present ⇒ `Musl`, else `Gnu`)
  - `pub struct RuntimeConfig { pub root: PathBuf, pub enabled: bool, pub fetch_timeout: Duration }`
  - `pub struct RuntimeService { /* root, enabled, timeout, fetcher, install lock */ }`
  - `impl RuntimeService { pub fn new(cfg: RuntimeConfig) -> Self; pub fn host_only() -> Self; pub fn check_command(&self, command: &str) -> CommandStatus }`
  - `RuntimeService::host_only()`: `enabled = false`, no root — the **default** for `UpstreamManager::new` (Task 4), so tests and benches that build a manager directly can never download.
  - `pub struct CommandStatus { pub status: CommandAvailability, pub detail: String }`; `pub enum CommandAvailability { Host, Managed, Missing }` (`Serialize`, `snake_case`)
- Catalog data — exactly these values, verified 2026-12-14:

```rust
// node v26.15.0 — upstream ships NO linux-arm64-musl asset.
// id "node", version "26.15.0", launchers ["node","npm","npx","corepack"]
RuntimeAsset { arch: X86_64, libc: Musl, format: TarXz,
  url: "https://nodejs.org/dist/v26.15.0/node-v26.15.0-linux-x64-musl.tar.xz",
  sha256: "849aafad2cb8c9d5c606206d1bb391c09f5f28e6fc09765ec93e6310e3b9229b",
  hosts: &["nodejs.org"] }
RuntimeAsset { arch: X86_64, libc: Gnu, format: TarXz,
  url: "https://nodejs.org/dist/v26.15.0/node-v26.15.0-linux-x64.tar.xz",
  sha256: "8cca2e7a67e8e7d21ba7929638b18c5ad1c77a3229c1105b687dd1522b7c3fc6",
  hosts: &["nodejs.org"] }
RuntimeAsset { arch: Aarch64, libc: Gnu, format: TarXz,
  url: "https://nodejs.org/dist/v26.15.0/node-v26.15.0-linux-arm64.tar.xz",
  sha256: "9e5b85bcf94d014fa1790a3215f9d72974ad5832fa9f9b9459fa01d415fd30af",
  hosts: &["nodejs.org"] }

// uv 0.13.15 — id "uv", version "0.13.15", launchers ["uv","uvx","python","python3"]
RuntimeAsset { arch: X86_64, libc: Musl, format: TarGz,
  url: "https://github.com/astral-sh/uv/releases/download/0.13.15/uv-x86_64-unknown-linux-musl.tar.gz",
  sha256: "9312d81a64fc84137f4dadcd7159dbe5d646abb5d1d409a7f3c5a3ba2f6eed3b",
  hosts: &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"] }
RuntimeAsset { arch: Aarch64, libc: Musl, format: TarGz,
  url: "https://github.com/astral-sh/uv/releases/download/0.13.15/uv-aarch64-unknown-linux-musl.tar.gz",
  sha256: "eab6756903bfbaf27015064efa62cf673666824af90cae099f5ba309005fd133",
  hosts: &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"] }

// bun 1.4.5 — id "bun", version "1.4.5", launchers ["bun","bunx"]
RuntimeAsset { arch: X86_64, libc: Musl, format: Zip,
  url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-x64-musl.zip",
  sha256: "9b6bdba1fa0914b6adfe48e4438212e2c106d9199b77ba642a9b8a3968a49a59",
  hosts: &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"] }
RuntimeAsset { arch: Aarch64, libc: Musl, format: Zip,
  url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-aarch64-musl.zip",
  sha256: "d655765d3a0c0fdf707e27c7aa1a4f2c84f1bbc1f759db7e6e3d3c5be414396c",
  hosts: &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"] }
```

Deno is deliberately absent: upstream publishes no musl build, so it is host-resolved only (spec §1, Q4). Also add `#[cfg(test)] pub fn for_test(root: &Path, enabled: bool, arch: Arch, libc: Libc) -> Self` so tests pin arch/libc instead of the host's.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn catalog_entries_are_pinned_to_official_https_assets() {
    for rt in catalog() {
        assert_ne!(rt.version, "latest", "{}", rt.id);
        for a in rt.assets {
            assert_eq!(a.sha256.len(), 64, "{}", a.url);
            assert!(a.sha256.chars().all(|c| c.is_ascii_hexdigit()), "{}", a.url);
            assert!(a.url.starts_with("https://"), "{}", a.url);
            assert!(!a.hosts.is_empty(), "{}", a.url);
            assert!(a.url.contains(rt.version), "{} not pinned to {}", a.url, rt.version);
        }
    }
}

#[test]
fn node_has_no_arm64_musl_asset() {
    let node = catalog().iter().find(|r| r.id == "node").unwrap();
    assert!(node.assets.iter().all(|a| !(a.arch == Arch::Aarch64 && a.libc == Libc::Musl)),
        "a fabricated arm64-musl entry would 404 at fetch time");
}

#[test]
fn launcher_names_map_to_runtimes_and_paths_never_do() {
    assert_eq!(runtime_for_command("npx").map(|r| r.id), Some("node"));
    assert_eq!(runtime_for_command("uvx").map(|r| r.id), Some("uv"));
    assert_eq!(runtime_for_command("python3").map(|r| r.id), Some("uv"));
    assert_eq!(runtime_for_command("/opt/bin/npx"), None);
    assert_eq!(runtime_for_command("my-server"), None);
}

#[test]
fn probe_reports_missing_arch_asset_without_fetching() {
    let dir = tempfile::tempdir().unwrap();
    let svc = RuntimeService::for_test(dir.path(), true, Arch::Aarch64, Libc::Musl);
    let st = svc.check_command("npx");
    assert_eq!(st.status, CommandAvailability::Missing);
    assert!(st.detail.contains("aarch64") && st.detail.contains("node"), "{}", st.detail);
}
```

- [ ] **Step 2: Run to verify it fails** — `mise exec -- cargo test -p fmcp-mcp connect::runtime` → FAIL (module missing).
- [ ] **Step 3: Implement** `runtime.rs`: catalog consts; `runtime_for_command`; `host_arch`/`host_libc`; `RuntimeService::check_command` (order: command contains `/` → stat the path; host `PATH` scan via `std::env::split_paths`; managed cache `<root>/<arch>-<libc>/<id>/<version>/.ok` + launcher stat; else `Missing` with a curated reason naming the command, runtime, version, and — when the entry has no asset for `(arch, libc)` — that gap explicitly). Curated strings only; never raw OS errors.
- [ ] **Step 4: Run to verify it passes** — same command → PASS.
- [ ] **Step 5: Commit** — `feat(mcp): managed runtime catalog and resolvability probe`.

---

### Task 3: Download, verify, extract, install atomically

**Files:**
- Modify: `Cargo.toml` (workspace deps), `crates/fmcp-mcp/Cargo.toml`
- Create: `crates/fmcp-mcp/src/connect/runtime/fetch.rs` (with `runtime.rs` converted to `runtime/mod.rs`)
- Convert `runtime.rs` to `runtime/mod.rs`, which declares `mod fetch; pub use fetch::{Fetcher, HttpFetcher, extract_archive};`. `Fetcher`/`HttpFetcher`/`extract_archive` live in `runtime/fetch.rs`; `ensure_runtime`/`install_dir`/`with_fetcher` are inherent methods on `RuntimeService` defined in `mod.rs`.

**Interfaces:**
- Produces:
  - `#[async_trait::async_trait] pub trait Fetcher: Send + Sync { async fn fetch(&self, url: &str, hosts: &[&str], max_bytes: u64, timeout: Duration) -> Result<Vec<u8>, String>; }` (in `fetch.rs`)
  - `pub struct HttpFetcher` implementing `Fetcher` via a rustls `reqwest::Client` whose redirect policy follows only hosts already seen + `hosts`; enforces `max_bytes` on both `Content-Length` and streamed bytes. (in `fetch.rs`)
  - `impl RuntimeService { pub async fn ensure_runtime(&self, rt: &'static ManagedRuntime, arch: Arch, libc: Libc) -> Result<PathBuf, String>; pub fn install_dir(&self, rt: &'static ManagedRuntime, arch: Arch, libc: Libc) -> PathBuf; pub fn with_fetcher(self, f: Arc<dyn Fetcher>) -> Self }` (in `runtime/mod.rs`)
  - `install_dir` = `<root>/<arch>-<libc>/<id>/<version>`; the returned path contains `bin/`.
  - `pub fn extract_archive(archive: &[u8], format: ArchiveFormat, dest: &Path) -> Result<(), String>` — strip one leading component, reject absolute/`..` entries and symlinks escaping `dest`, cap total extracted bytes at 1 GiB.
  - `RuntimeService` gains `fetcher: Arc<dyn Fetcher>` and one process-wide `tokio::sync::Mutex<()>` around installs.
- Dependency versions: resolve the current crates.io releases in Step 3 and pin them exact in `Cargo.toml`; `cargo deny check` decides if `zip` is acceptable (license) — if not, drop Bun from the catalog rather than weakening `deny.toml`.

- [ ] **Step 1: Write the failing tests** (fake fetcher serving in-test-built archives)

```rust
#[tokio::test]
async fn concurrent_first_connects_download_once() {
    let svc = fake_service_serving_tiny_uv_tarball(); // counts fetch calls
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    let (a, b) = tokio::join!(
        svc.ensure_runtime(rt, Arch::X86_64, Libc::Musl),
        svc.ensure_runtime(rt, Arch::X86_64, Libc::Musl)
    );
    assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
    assert_eq!(svc.fetcher_calls(), 1, "N servers must not mean N downloads");
    assert!(a.unwrap().join(".ok").exists());
}

#[tokio::test]
async fn checksum_mismatch_leaves_nothing_usable() {
    let svc = fake_service_serving(b"not the pinned archive");
    let rt = catalog().iter().find(|r| r.id == "uv").unwrap();
    assert!(svc.ensure_runtime(rt, Arch::X86_64, Libc::Musl).await.is_err());
    let dir = svc.install_dir(rt, Arch::X86_64, Libc::Musl);
    assert!(!dir.join(".ok").exists(), "a failed install must never look installed");
    assert_eq!(svc.check_command("uvx").status, CommandAvailability::Missing);
}

#[test]
fn extract_rejects_traversal_and_absolute_entries() {
    let archive = tar_gz_with_entries(&["../escape", "/etc/passwd", "ok/file"]);
    let dir = tempfile::tempdir().unwrap();
    assert!(extract_archive(&archive, ArchiveFormat::TarGz, dir.path()).is_err());
    assert!(!dir.path().join("escape").exists(), "nothing written before validation");
}
```

- [ ] **Step 2: Run to verify it fails** — `mise exec -- cargo test -p fmcp-mcp connect::runtime::fetch` → FAIL.
- [ ] **Step 3: Implement** `.tmp-<pid>` staging dir → fetch → SHA-256 compare (hex via `sha2`, already a workspace dep) → `extract_archive` → write `.ok` → rename into place; add the pinned deps. **Spike, recorded in the commit message:** confirm `uv python install` plus a `bin/python3` shim (`#!/bin/sh`, `exec "$bindir/uv" run --no-project python3 "$@"`) completes a real STDIO `initialize` handshake on musl x64. If it does not, stop and report before continuing (spec Q2 fallback: standalone CPython catalog entry).
- [ ] **Step 4: Run to verify it passes** — same command → PASS; `mise exec -- cargo deny check`.
- [ ] **Step 5: Commit** — `feat(mcp): atomic managed-runtime download and install`.

---

### Task 4: Resolve before spawn; managed child environment

**Files:**
- Modify: `crates/fmcp-mcp/src/connect/stdio.rs:19-78`, `crates/fmcp-mcp/src/connect.rs:1003-1021`, `crates/fmcp-mcp/src/manager.rs:167-187` (`new`), `:591-700` (`session`, `call_probe`), `:711-774` (`connect_with_oauth`), `:370-420` (supervisor spawn), `benches/proxy_overhead.rs`, `tests/connect.rs`
- Test: `crates/fmcp-mcp/src/connect/stdio.rs` (`mod tests`), `crates/fmcp-mcp/tests/connect.rs`

**Interfaces:**
- Signature changes (the service must be reachable from every connect path):
  - `Connector::connect_with(..., allow_cidrs: &[(IpAddr, u8)], runtime: Option<&RuntimeService>)`
  - `pub async fn connect_wrapped(rec: &McpServerRecord, ct: CancellationToken, relay: RelayClient, runtime: Option<&RuntimeService>)`
  - `manager::connect_with_oauth(..., ct: CancellationToken, runtime: Option<&RuntimeService>)`; manager call sites pass `Some(&self.runtime)`.
  - `UpstreamManager` gains `runtime: RuntimeService` (default `RuntimeService::host_only()` in `new()`), `pub fn with_runtime(mut self, rt: RuntimeService) -> Self`, `pub fn runtime(&self) -> &RuntimeService`.
- Produces `pub fn child_env_for(managed_bin: Option<&Path>, per_server_home: Option<&Path>, parent: &[(String, String)], rec_env: &BTreeMap<String, String>) -> Vec<(String, String)>`; the existing `child_env` keeps its signature and delegates with `(None, None)` so its tests stay valid.
- Produces `impl RuntimeService { pub async fn resolve_command(&self, command: &str) -> Result<ResolvedCommand, UpstreamError> }` with `pub enum ResolvedCommand { HostPath(PathBuf), Managed { program: PathBuf, bin_dir: PathBuf } }`. With `runtime: None` the connector resolves host/PATH only and still maps a miss to `Config`.
- Spawn-error mapping: `UpstreamError::Config(...)` instead of `Unavailable(...)`.
- `child_env_for`: managed spawn prepends `managed_bin` to `PATH` and sets `HOME`/`TMPDIR` under `per_server_home`; record env wins last; whitelist unchanged.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn host_hit_keeps_todays_environment_exactly() {
    let parent = vec![("PATH".into(), "/usr/bin".into()), ("HOME".into(), "/home/op".into())];
    let env = child_env_for(None, None, &parent, &std::collections::BTreeMap::new());
    let get = |k: &str| env.iter().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str());
    assert_eq!(get("HOME"), Some("/home/op"));
    assert_eq!(get("PATH"), Some("/usr/bin"));
}

#[test]
fn managed_spawn_prepends_bin_and_isolates_home() {
    let parent = vec![("PATH".into(), "/usr/bin".into()), ("HOME".into(), "/data".into())];
    let env = child_env_for(
        Some(std::path::Path::new("/data/runtimes/x86_64-musl/node/26.15.0/bin")),
        Some(std::path::Path::new("/data/stdio-homes/srv-1")),
        &parent,
        &std::collections::BTreeMap::new(),
    );
    let get = |k: &str| env.iter().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str());
    assert_eq!(get("PATH"), Some("/data/runtimes/x86_64-musl/node/26.15.0/bin:/usr/bin"));
    assert_eq!(get("HOME"), Some("/data/stdio-homes/srv-1"));
    assert_eq!(get("TMPDIR"), Some("/data/stdio-homes/srv-1/tmp"));
}

#[test]
fn record_env_still_wins_over_managed_defaults() {
    let rec_env = std::collections::BTreeMap::from([("HOME".to_string(), "/custom".to_string())]);
    let env = child_env_for(
        Some(std::path::Path::new("/rt/bin")),
        Some(std::path::Path::new("/h")),
        &[],
        &rec_env,
    );
    assert!(env.iter().any(|(k, v)| k == "HOME" && v == "/custom"));
    assert!(!env.iter().any(|(k, _)| k == "FMCP_SECRET_KEY"));
}

#[tokio::test]
async fn unresolvable_command_maps_to_config_not_unavailable() {
    let svc = RuntimeService::host_only();
    let err = svc.resolve_command("definitely-not-a-binary-xyz").await.unwrap_err();
    assert_eq!(err.client_code(), "upstream_config_error", "must park, not retry");
    assert!(err.detail().contains("definitely-not-a-binary-xyz"), "detail names the command");
}
```

- [ ] **Step 2: Run to verify it fails** — `mise exec -- cargo test -p fmcp-mcp connect::stdio` → FAIL.
- [ ] **Step 3: Implement** resolution order (path → host PATH → managed cache → fetch when `enabled` → `Config`), `child_env_for`, per-server home creation (`<data_dir>/stdio-homes/<server_id>/` and its `tmp/`) **only** for managed spawns, and `Command::new(resolved program)`. Never fall through to the bare record `command`. Thread the new parameter through `connect.rs`, `manager.rs`, the bench (`None`), and `tests/connect.rs` (`None`).
- [ ] **Step 4: Run to verify it passes** — same command → PASS; `mise exec -- cargo test -p fmcp-mcp`.
- [ ] **Step 5: Commit** — `feat(mcp): resolve stdio commands through managed runtimes`.

---

### Task 5: Park `Config` failures; detail to tracing only

**Files:**
- Modify: `crates/fmcp-mcp/src/manager.rs:856-1010` (supervisor arms)
- Test: `crates/fmcp-mcp/tests/manager.rs`

**Interfaces:**
- Consumes: `UpstreamError::Config` (from Task 4), `ServerStatus::Failed`, `park()`/`Park`.
- Produces supervisor behavior:
  - `Err(UpstreamError::Config(d))` ⇒ `status_tx.send_replace(ServerStatus::Failed { last_error: e.client_code().into() })`; `emit(&event_sink, Warn, &rec.id, "connect failed, configuration error", Some(e.client_code().to_string()))`; `tracing::warn!(server_id = %rec.id, code = %e.client_code(), detail = %d, "connect failed, parking as config error")`; then `park(&mut cmd_rx, &ct)` exactly like the `NeedsReauth` arm.
  - `Unavailable`/`Protocol` keep the existing backoff arm, gaining `detail = %e.detail()` in its `tracing::warn!`.
  - Tool-discovery failure log gains `detail = %e.detail()`; it still retries.
  - Event `detail` stays the stable `client_code`.

- [ ] **Step 1: Write the failing tests** (repo harness style: `MemRepo` + `wait_for` polling `mgr.status(&rec.id)`)

```rust
#[tokio::test]
async fn config_failure_parks_as_failed_and_wakes_on_command() {
    let rec = stdio_record("definitely-not-a-binary-xyz");
    let mgr = UpstreamManager::new(MemRepo::with(rec.clone()), crypto(), oauth());
    mgr.start_all(mgr.root_token()).await;
    wait_for(|| matches!(mgr.status(&rec.id), Some(ServerStatus::Failed { .. }))).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(matches!(mgr.status(&rec.id), Some(ServerStatus::Failed { .. })),
        "a config error must not keep retrying");
    mgr.reconnect_now(&rec.id).await.expect("parked supervisor must be woken by a command");
}

#[tokio::test]
async fn transient_failure_still_backs_off_and_retries() {
    let (rec, _url) = spawn_echo_after_delay().await;
    let mgr = UpstreamManager::new(MemRepo::with(rec.clone()), crypto(), oauth());
    mgr.start_all(mgr.root_token()).await;
    wait_for(|| matches!(mgr.status(&rec.id), Some(ServerStatus::Reconnecting { .. }))).await;
    wait_for(|| matches!(mgr.status(&rec.id), Some(ServerStatus::Connected { .. }))).await;
}

#[tokio::test]
async fn connect_failure_event_carries_stable_code_only() {
    let sink = Arc::new(RecordingSink::default());
    let rec = stdio_record("definitely-not-a-binary-xyz");
    let mgr = UpstreamManager::new(MemRepo::with(rec.clone()), crypto(), oauth())
        .with_event_sink(sink.clone());
    mgr.start_all(mgr.root_token()).await;
    wait_for(|| sink.last().is_some()).await;
    assert_eq!(sink.last().unwrap().detail.as_deref(), Some("upstream_config_error"));
}
```

- [ ] **Step 2: Run to verify it fails** — `mise exec -- cargo test -p fmcp-mcp --test manager config_failure` → FAIL (status stays `Reconnecting`).
- [ ] **Step 3: Implement** the `Config` arm plus the two `detail` log additions.
- [ ] **Step 4: Run to verify it passes** — `mise exec -- cargo test -p fmcp-mcp --test manager` → PASS.
- [ ] **Step 5: Commit** — `fix(mcp): park config failures and log connect detail`.

---

### Task 6: Wire the runtime service; probe fields + preview endpoint

**Files:**
- Modify: `crates/fmcp-server/src/state.rs:174-184` (build the `RuntimeService` from `Config`)
- Modify: `crates/fmcp-server/src/handlers/mcp_servers.rs:116-122` (`ServerView`) and every `ServerView {` construction
- Modify: `crates/fmcp-server/src/lib.rs:20-33` (route), `crates/fmcp-server/src/handlers.rs` (module export if needed)
- Test: `crates/fmcp-server/tests/mcp_servers_routes.rs`

**Interfaces:**
- `AppStateBuilder::build`'s default branch builds `RuntimeService::new(RuntimeConfig { root: cfg.stdio_runtime_dir.clone().unwrap_or_else(|| cfg.data_dir.join("runtimes")), enabled: cfg.stdio_runtimes_enabled, fetch_timeout: Duration::from_secs(cfg.stdio_fetch_timeout_secs) })` and passes `.with_runtime(runtime)`.
- `ServerView` gains `pub command_status: Option<CommandAvailability>` and `pub command_detail: Option<String>`, both `#[serde(skip_serializing_if = "Option::is_none")]`, filled for `Transport::Stdio` from `state.upstreams.runtime().check_command(command)`; `None` for HTTP/SSE.
- New handler `pub async fn command_status(State(state): State<AppState>, Json(body): Json<CommandStatusInput>) -> Result<Json<CommandStatus>, ApiError>`; `CommandStatusInput { transport: Option<Transport>, command: Option<String> }`; a `transport=stdio` request with an empty/absent command is a `validation_error` 400, mirroring `validate_wiring`.
- Route `POST /api/mcp-servers/command-status` registered inside the first `Router::new()` chain, before the layer block.
- `validate_wiring` stays permissive (no hard reject).

- [ ] **Step 1: Write the failing tests** (existing harness: `test_state()` + `login()` + `req_json()`)

```rust
#[tokio::test]
async fn stdio_view_reports_command_status_and_http_view_does_not() {
    let (_dir, router) = test_state().await;
    let cookie = login(&router).await;

    let (_, stdio) = req_json(&router, &cookie, "POST", "/api/mcp-servers",
        Some(json!({"slug":"s","name":"S","transport":"stdio","command":"npx","auth_mode":"none"}))).await;
    let id = stdio["id"].as_str().unwrap();
    let (_, body) = req_json(&router, &cookie, "GET", &format!("/api/mcp-servers/{id}"), None).await;
    assert_eq!(body["command_status"], "missing");
    assert!(body["command_detail"].as_str().unwrap().contains("npx"));

    let (_, http) = req_json(&router, &cookie, "POST", "/api/mcp-servers",
        Some(json!({"slug":"h","name":"H","transport":"streamable_http","url":"https://example.com/mcp","auth_mode":"none"}))).await;
    let id = http["id"].as_str().unwrap();
    let (_, body) = req_json(&router, &cookie, "GET", &format!("/api/mcp-servers/{id}"), None).await;
    assert!(body.get("command_status").is_none(), "http records carry no command status");
}

#[tokio::test]
async fn preview_probe_answers_without_downloading() {
    let counter = Arc::new(CountingFetcher::default());
    let (_dir, router) = test_state_with_runtime(
        RuntimeService::for_test_enabled("/nonexistent-root").with_fetcher(counter.clone())).await;
    let cookie = login(&router).await;
    let (status, body) = req_json(&router, &cookie, "POST", "/api/mcp-servers/command-status",
        Some(json!({"transport":"stdio","command":"npx"}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "missing");
    assert_eq!(counter.calls(), 0, "a probe must never spend bandwidth");
}

#[tokio::test]
async fn create_stdio_without_command_is_still_400() { /* existing test, unchanged */ }
```

- [ ] **Step 2: Run to verify it fails** — `mise exec -- cargo test -p fmcp-server --test mcp_servers_routes` → FAIL.
- [ ] **Step 3: Implement** the wiring, the fields, the handler, and the route. Add the test helpers `test_state_with_runtime` and `CountingFetcher` beside the existing harness.
- [ ] **Step 4: Run to verify it passes** — same command → PASS; `mise exec -- cargo test --workspace`.
- [ ] **Step 5: Commit** — `feat(server): expose stdio command status and probe endpoint`.

---

### Task 7: UI status line and parked-row reason

**Files:**
- Modify: `ui/src/api/servers.ts` (types + `probeCommandStatus()`)
- Modify: `ui/src/pages/views/ServerForm.tsx:236-254`
- Modify: `ui/src/pages/views/Servers.tsx` (parked row detail)
- Test: `ui/src/api/servers.test.ts`

**Interfaces:**
- `export type CommandAvailability = "host" | "managed" | "missing";`
- `export function commandStatusMessage(status: CommandAvailability, detail: string): { tone: "ok" | "info" | "warn"; text: string }` — pure, mapped per availability (`host`/`managed` → `ok`, `missing` → `warn`), text = the curated `detail` verbatim.
- `export async function probeCommandStatus(input: { transport: string; command: string }): Promise<{ status: CommandAvailability; detail: string }>` posting to `/api/mcp-servers/command-status`.
- `data-testid="server-form-command-status"`, `data-testid="server-row-status-detail"`.

- [ ] **Step 1: Write the failing test**

```ts
test("commandStatusMessage tones follow availability", () => {
  assert.deepEqual(commandStatusMessage("host", "npx found on PATH"), { tone: "ok", text: "npx found on PATH" });
  assert.equal(commandStatusMessage("managed", "Node 26.15.0 cached").tone, "ok");
  assert.equal(commandStatusMessage("missing", "npx not found").tone, "warn");
});
```

- [ ] **Step 2: Run to verify it fails** — `cd ui && npm test` → FAIL.
- [ ] **Step 3: Implement** the mapper, the debounced probe in the form (only for `transport === "stdio"`), and the parked-row detail line.
- [ ] **Step 4: Run to verify it passes** — `cd ui && npm test && npm run build`.
- [ ] **Step 5: Commit** — `feat(ui): show stdio command availability`.

---

### Task 8: Documentation and changelog

**Files:**
- Modify: `README.md`, `docs/release.md`, `SPEC.md`, `CHANGELOG.md`

- [ ] **Step 1: README** — STDIO subsection under Deployment: first-connect download, `FMCP_STDIO_RUNTIMES_ENABLED=false`, pre-seed recipe (`cp -a /data/runtimes <volume>/runtimes`), Node arm64-musl gap (parked with reason; arm64+musl Docker uses only uv/Bun-managed or host runtimes), Deno host-only on Alpine.
- [ ] **Step 2: `docs/release.md`** — `runtimes/` and `stdio-homes/` are regenerable cache, excluded from the backup unit; catalog bump runbook (one commit: version + per-arch checksums + `cargo deny check`).
- [ ] **Step 3: `SPEC.md`** — capability line states the runtime mechanism honestly.
- [ ] **Step 4: `CHANGELOG.md`** — the bug, the fix, the three new config keys, and the visible behavior change (spawn-missing parks as `failed` instead of reconnecting forever).
- [ ] **Step 5: Commit** — `docs: describe managed stdio runtimes`.

---

### Task 9: End-to-end proof and gates

**Files:** none (verification only; record the recipe in the commit message)

- [ ] **Step 1:** `mise exec -- cargo fmt --all -- --check && mise exec -- cargo clippy --workspace --all-targets -- -D warnings` → clean.
- [ ] **Step 2:** `npm run check:fast` → clean (semgrep + gitleaks included).
- [ ] **Step 3:** `mise exec -- cargo test --workspace` → all pass.
- [ ] **Step 4:** `cd ui && npm test && npm run build` → pass.
- [ ] **Step 5: Docker smoke — the reported bug's regression proof**

```bash
docker build -t fmcp:stdio-fix .
docker run -d --name fmcp-stdio -v fmcp-stdio-data:/data -p 127.0.0.1:8080:8080 fmcp:stdio-fix
# Register via the admin API: transport=stdio, command=npx, args=["-y","@modelcontextprotocol/server-everything"]
# Expect: events "stdio runtime download started/installed", status connected, tools listed.
# Negative: FMCP_STDIO_RUNTIMES_ENABLED=false + empty cache -> status failed with a reason, and NO 60 s WARN loop.
```

- [ ] **Step 6: Commit** — `test: docker smoke for managed stdio runtimes` (or fold the recipe into Task 5's commit if no file changed).
