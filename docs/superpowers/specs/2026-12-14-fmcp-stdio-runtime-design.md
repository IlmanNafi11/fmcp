# FMCP — STDIO Runtime: Managed On-Demand Runtimes, Honest Diagnostics, No Blind Retry

**Date:** 2026-12-14
**Status:** Draft — pending owner approval before planning.
**Branch:** `fix-runtime` (based on `dev`)

## Intent

In the `fmcp:beta` Docker image, every STDIO upstream fails permanently:

```text
WARN fmcp_mcp::manager: connect failed, backing off server_id=… delay_ms=60000 code=upstream_unavailable
```

Root cause (verified in code, not guessed):

- The final image stage is `alpine:3` + `ca-certificates` only (`Dockerfile:41-42`). There is no
  `node`/`npx`/`npm`, `python3`, `uv`/`uvx`, `git`, `bash`, `deno`, or `bun`. Alpine ships BusyBox
  `/bin/sh` only, so even `command=bash` and `#!/usr/bin/env bash` scripts fail.
- The STDIO connector spawns the operator's `command`+`args` as a subprocess inside the same
  container (`crates/fmcp-mcp/src/connect/stdio.rs:59-66`, `Command::new` + `env_clear()` +
  whitelisted parent env `PATH/HOME/TMPDIR/LANG/LC_ALL/TERM` at `:13`). A missing binary maps to
  `UpstreamError::Unavailable("spawn {command}: {e}")`.
- The supervisor drops that detail: `crates/fmcp-mcp/src/manager.rs:892-893` logs only
  `code=e.client_code()` (`upstream_unavailable`) and `delay_ms`. The raw `detail` is logged on
  exactly one path (`NeedsReauth`, `manager.rs:874`). An operator cannot distinguish "binary
  missing" from "binary crashed" from "timeout" from the log line they actually see.
- The supervisor retries forever on the same error (backoff capped at 60s). A missing binary can
  never heal by retrying; the record sits in `Reconnecting{attempt,last_error=upstream_unavailable}`
  indefinitely.
- Registration lies by omission: the API accepts any STDIO record with a non-empty `command`
  (`crates/fmcp-server/src/handlers/mcp_servers.rs:139-150`) and the UI placeholder even promises
  `npx` (`ui/src/pages/views/ServerForm.tsx:241`). Nothing probes whether the command can run in
  this deployment. `SPEC.md:215` promises "Single binary and `docker run` work" without
  distinguishing STDIO capability per deployment.

Two compounding facts make a partial fix dishonest:

1. **Binary mode already works** when the host provides the runtimes. Any fix must not regress it.
2. **Docker mode is the broken one**, and the image is deliberately slim, non-root (`USER fmcp`,
   `Dockerfile:51`), and multi-arch (one Dockerfile, `TARGETARCH` → musl target, native per-arch
   CI runners, `imagetools create`, no QEMU — `docs/release.md:15-31`).

## Goals

- **G1 — Just works in Docker, one command.** `docker run` + "fill `command` in the UI" runs
  STDIO upstreams whose command is a known runtime launcher (`npx`, `node`, `uvx`, `python3`,
  `deno`, `bun`, `bash`, `git`) **without** a sidecar per upstream and **without** requiring the
  operator to build a custom image. This is the user-friendly core the owner chose.
- **G2 — Image stays slim and non-root.** No runtime toolchain is baked into the `:beta`/`:stable`
  image. The `USER fmcp` model, the root-entrypoint ownership migration
  (`docker/entrypoint.sh:23-37`), and the multi-arch single-Dockerfile pipeline are preserved.
- **G3 — Single-binary spirit preserved.** The `fmcp` binary remains the only artifact; runtimes
  are *data* fetched into the data dir, not a second distributed binary and not a system package
  dependency. Binary-mode deployments keep working exactly as today when the host already
  provides the command.
- **G4 — Honest failure.** Every connect failure is diagnosable from logs/events without reading
  source: `detail` is always logged, and a permanently-unrunnable STDIO command (binary missing
  after resolution, unresolvable command, offline with no cache) parks as a visible configuration
  failure instead of retrying blindly forever.
- **G5 — Registration tells the truth.** The API/UI surface reports whether a STDIO command is
  resolvable in this deployment (`available` / `managed` / `missing` with the concrete reason),
  so saving a record is informed consent, not a silent trap.
- **G6 — Security does not regress.** Managed runtimes are checksum-verified before first use;
  STDIO children keep the existing env-clear + whitelist discipline, gain no new access to
  `secret.key`/DB beyond what they already have as the `fmcp` user, and managed downloads never
  execute unverified bytes. `CONSTRAINTS.md` floor is not weakened.

## Non-goals

- **No per-upstream sidecars.** Explicitly rejected by the owner (too complex for the operator).
- **No slim-image removal.** `:beta`/`:stable` stay the Alpine slim image; no `:full` variant is
  introduced by this cycle (revisitable later; see Approaches).
- **No Docker-socket spawning.** No container-per-upstream, no root-equivalent socket mount.
- **No arbitrary-URL runtime installs.** Managed runtimes come only from a pinned allowlist
  catalog compiled into FMCP (name + version + per-arch checksum + official URL). Operators do not
  paste tarball URLs into the UI.
- **No sandboxing beyond today's discipline.** No seccomp/AppArmor profiles, no per-child uid,
  no network namespaces. `npx -y <pkg>` remains arbitrary code by design (as it is in every MCP
  gateway); this cycle reduces its blast radius (no toolchain in the image, verified runtimes,
  isolated per-server home) but does not claim to sandbox it.
- **No schema migration for servers.** `McpServerRecord` (`crates/fmcp-mcp/src/types.rs:98-116`)
  gains no new persisted field; resolution is derived at connect/probe time from `command`.
- **No change to the pinned `rmcp` version, release channels, or `deny.toml`.** Those need owner
  confirmation per `SPEC.md` "Ask first" and are untouched here.

## Anti-goals (failure looks like)

- A `docker run` deployment where filling `command=npx` in the UI silently retries forever —
  the exact reported bug, relabeled.
- A fresh deploy that cannot fetch a managed runtime because the environment is offline, hanging
  in `Connecting` with no event explaining why.
- `npx` resolving to host `/usr/bin/npx` on one deploy and a managed copy on another, with
  different versions and no visible record of which.
- A design that "fixes" Docker by bloating the image and reintroducing npm/pip/git next to
  `secret.key` — rejected approach A.
- Spending the cycle building a general package manager. The catalog is a pinned, boring list.

## Constraints

- Stack unchanged: Rust workspace (already-pinned deps only; **no new crate** — download + tar/zip
 extraction must use what `Cargo.toml` already resolves, or stop and ask per `SPEC.md` "Ask first").
  Specifically: `reqwest` (rustls) is already a workspace dep for downloading; archive handling is
  the open dependency question (see §Open questions Q1). No allow-attributes, no stubs, no skipped tests
  (CONSTRAINTS floor).
- Architecture rule: `rmcp` stays confined to `fmcp-mcp` (`scripts/check-arch.sh`). Runtime
  management lives in `fmcp-mcp` (it is a connect concern) or `fmcp-core` (if pure config/path
  logic) — never in `fmcp-server` handlers doing process work directly.
- Error taxonomy is stable (plan 02): `Unavailable` / `AuthRequired` / `Protocol` / `Config` with
  `client_code()` mapping; raw detail never reaches MCP clients or HTTP responses
  (`crates/fmcp-mcp/src/error.rs:41-56`). New failure modes map onto existing variants; no new
  wire codes without an explicit decision here.
- `ServerStatus` is a tagged wire enum (`crates/fmcp-mcp/src/types.rs:140-149`):
  `Disabled|Connecting|Connected|Reconnecting|NeedsReauth|Failed`. This design reuses `Failed`
  for parked configuration failures (§Design) — no new variant, no wire break.
- Config follows the existing pattern: `fmcp.toml` file first, then `FMCP_*` env overrides
  (`crates/fmcp-core/src/config.rs:84-180`), every new key documented in the same place its
  siblings are (`upstream_allow_cidrs`, `trusted_hosts` are the template).
- UI strings stay English; interactive elements keep/extended `data-testid`
  (`<entity>-<element>-<qualifier>`); no dependency with `^`/`~` in `ui/package.json`.
- Multi-arch: whatever is fetched must exist for `linux/amd64` **and** `linux/arm64` (verified
  below for the catalog sources). The Dockerfile/CI pipeline shape is unchanged.
- Coverage: changed Rust lines ≥80% (`CONSTRAINTS.md`); `cargo test --workspace` green at task end.

## Approaches considered

**A. Fat resident image (rejected).** Bake `nodejs+npm`, `python3+pip`, `uv`, `git`, `bash`,
`deno`/`bun` into the runtime stage via `apk`.
- *For:* zero code change; spawn stays local-fast; `docker run` works offline immediately.
- *Against:* image grows to ~400–800 MB; npm/pip/git toolchain now shares a trust boundary with
  `secret.key` and the DB under the same `fmcp` user; every upstream `npx -y` gains a full
  toolchain for lateral movement. Directly conflicts with the owner's security goal. Alpine
  availability is not the blocker (verified: `nodejs`/`python3`/`git`/`bash` in `main`,
  `uv`/`deno` in `community`, both arches on `v3.22` and `edge`) — the trust boundary is.

**B. Managed on-demand runtimes (chosen).** Slim image unchanged. FMCP itself resolves a STDIO
`command` in this order: (1) absolute/path command as-is; (2) host `PATH` (binary mode, unchanged
behavior); (3) managed cache under `data_dir/runtimes/<arch>/` — downloading the pinned runtime
from its official URL on first use, verifying its per-arch SHA-256, then spawning from there.
- *For:* image stays slim and non-root; one `docker run` just works (first STDIO connect fetches);
  runtimes are version-pinned + checksummed data, removable by deleting a directory; no Docker
  socket, no root; binary mode untouched when the host provides the command.
- *Against:* first-use download needs outbound network (offline deploys must pre-seed or use host
  runtimes — handled as an explicit parked/failed state, never a hang); FMCP gains a small
  downloader/extractor/GC surface to maintain; multi-arch asset URLs + checksums must be curated
  per release.

**C. Container-per-upstream via Docker socket (rejected).** FMCP spawns a tiny container per STDIO
server through the host Docker/Podman socket; stdio is bridged to the child's pipes.
- *For:* best isolation — child never sees `/data` or `secret.key`; per-upstream resource/network
  limits are natural.
- *Against:* requires mounting the Docker socket = root-equivalent privilege on the host,
  destroying the non-root model the entrypoint migration exists to protect; needs a container
  runtime present (binary mode has none); per-reconnect spawn latency threatens the <5 ms p99
  forwarding budget story. Rejected on the owner's non-root constraint alone.

**D. Status quo + docs ("STDIO is binary-mode only") (rejected).** Document that Docker deployments
must use HTTP upstreams. *Against:* the owner explicitly rejected this outcome — the UI promises
`npx`, the first-run experience must work, and the reported WARN loop is precisely this silently.

**Decision:** **B, with mandatory honest-diagnostics (G4/G5) shipped in the same cycle.** D's
failure mode (silent eternal retry) is the bug; A and C trade it for unacceptable security
postures; B is the only option satisfying all three owner constraints (user-friendly,
non-root preserved, single-binary spirit preserved) plus performance (local spawn after cache;
no per-call network or container hop).

## Design

### 1. Runtime catalog (compiled-in, pinned, boring)

A static catalog in `fmcp-mcp` (connect layer owns it; `fmcp-server` only asks "is this command
resolvable?"). One entry per supported launcher name — the *names operators actually type*:

| `command` (basename) | Managed runtime | Provides on PATH inside child |
|---|---|---|
| `npx`, `npm`, `node` | Node.js LTS tarball (official `nodejs.org/dist`) | `node`, `npm`, `npx`, `corepack` |
| `uvx`, `uv` | uv standalone installer tarball (`github.com/astral-sh/uv` releases) | `uv`, `uvx` |
| `python3`, `python` | Python via uv-managed interpreter **or** standalone build — see Q2 | `python3`, `python`, `pip` |
| `deno` | Deno release binary tarball (`github.com/denoland/deno`) | `deno` |
| `bun`, `bunx` | Bun release tarball (`github.com/oven-sh/bun`) | `bun`, `bunx` |
| `git`, `bash`, `sh` | **Not managed.** Host-provided or missing (parked). Alpine has BusyBox `sh` already. | — |

Rules:

- Each entry pins an exact version and a SHA-256 **per arch** (`x86_64`, `aarch64`). No `latest`.
- URLs are the projects' official release origins only. No mirrors, no operator-supplied URLs.
- **Libc flavor is part of the asset key (builder decision, verified 2026-12-14).** The Docker
  image is Alpine/musl — a glibc binary will not exec there, and binary-mode hosts may be either.
  Catalog assets are therefore keyed by (arch, libc) and resolution prefers the flavor matching
  the host libc (detected at runtime), falling back to the other only when it is the sole build:
  Node ships `-musl.tar.xz` per arch; uv ships `*-unknown-linux-musl.tar.gz`; Bun ships
  `bun-linux-{x64,aarch64}-musl.zip`; astral-sh/python-build-standalone ships musl
  `install_only.tar.gz` — all verified present for both arches. **Deno ships no musl build**
  (gnu zip only): `deno` is therefore host-only in Alpine deployments (parks with a precise
  reason there) and managed-fetchable only on glibc hosts. `bun` and static/musl asset
  availability re-verified at plan time per catalog bump (see §Open questions Q4).
- The catalog is data in code: `struct ManagedRuntime { name, version, arch_assets: [(Arch, url, sha256)] }`.
  Bumping a runtime = one reviewed commit touching one entry + its checksums (supply-chain review
  is diff-visible).
- Unknown command names (e.g. `my-custom-mcp-server`, `/opt/bin/server`) are **never** downloaded —
  they resolve only via host `PATH`/absolute path, exactly as today. The catalog only ever
  answers for its own names.
- `bun` on Linux aarch64 and `python` provisioning are the two entries most likely to need a
  fallback shape; §Open questions Q1/Q2 gate them. If an entry cannot be verified for both arches,
  it ships as "not managed" (parked with reason) rather than a partial download.

### 2. Resolution order (connect time, per server)

At STDIO connect (`crates/fmcp-mcp/src/connect/stdio.rs:48-66`), before `Command::new`:

1. **Path command** (`command` contains `/`): use as-is. Missing → parked `Config` failure (§4).
2. **Host PATH hit**: `command` found on the parent `PATH` (binary mode; also a fat host in
   Docker). Use it unchanged — today's behavior, zero regression risk.
3. **Managed cache hit**: `data_dir/runtimes/<arch>/<runtime-id>/<version>/bin/<command>` exists
   and its recorded checksum matches the catalog → spawn that absolute path, with the runtime's
   `bin/` prepended to the child's `PATH` so sibling launchers work (`npx` finds its `node`).
4. **Managed miss → fetch** (once, serialized — see §3), verify, install atomically, then step 3.
5. **Anything else** (unknown name, fetch failed, arch unsupported, offline with empty cache) →
   parked `Config` failure with a precise `detail` (§4). **Never** fall through to spawning a bare
   name and hoping.

Child environment: today's `env_clear()` + whitelist (`PATH/HOME/TMPDIR/LANG/LC_ALL/TERM`) plus
record env stays. Changes, all scoped to the child of *this* server:

- `PATH` = managed `bin/` (when a managed runtime was resolved) + whitelisted parent `PATH`.
- Per-server `HOME`/`TMPDIR` defaults apply **only when the command resolves through a managed
  runtime** (builder decision D8, superseding the earlier universal default): a host-resolved
  command keeps today's environment exactly, so binary-mode behavior and any server state under
  the operator's real `HOME` are unchanged (G3). For managed spawns, `HOME` =
  `data_dir/stdio-homes/<server_id>/` and `TMPDIR` likewise unset-by-record → per-server dir —
  so `npx`/`uv` caches from different upstreams cannot collide or poison each other, and a cache
  can be wiped by deleting a directory. Record `env` still wins on conflict (`stdio.rs:15-16`).

This isolation is filesystem hygiene, **not** a sandbox claim (see Non-goals). It does not stop a
malicious-or-buggy upstream from reading `/data` as the `fmcp` user — that was already true and
remains documented honestly in `docs/release.md`.

### 3. Fetch/install mechanics

- **Location:** `data_dir/runtimes/<arch>-<libc>/<runtime>/<version>/` with a `.ok` marker file
  written only after checksum verification + extraction succeed. A directory without `.ok` is
  treated as absent (torn download from a crash mid-fetch is self-healing: re-fetch overwrites).
- **Atomicity:** download to `…/<runtime>/<version>.tmp-<pid>/`, verify SHA-256 of the archive,
  extract, then rename into place. Two racing supervisors (or a supervisor restart) never observe
  a half-installed runtime.
- **Serialization:** a process-wide `tokio::sync::Mutex` (or per-runtime locks) around fetch —
  ten STDIO servers with `command=npx` starting together trigger **one** Node download, not ten.
  Waiters re-check the cache after acquiring the lock (double-checked pattern). **Single-writer
  assumption (builder decision D11):** the lock + rename protocol is correct within one process;
  `stdio_runtime_dir` is documented *single-writer* — two `fmcp serve` processes must not share
  one runtime dir (they would race renames; worst case is a redundant re-download, never a
  corrupt spawn, because the `.ok` marker + checksum gate every use). No cross-process locking
  this cycle.
- **Download:** a **dedicated download client**, deliberately *not* the SEC-01 guarded builder
  (builder decision D9): that builder uses `Policy::none` and rejects non-global resolutions,
  which would break official release redirects (nodejs.org / GitHub release assets redirect to
  CDNs). The download client instead: follows redirects **only** to an explicit per-entry host
  allowlist (the catalog entry's origin host plus its documented CDN hosts); the final URL host
  must be in that list or the fetch fails as a parked `Config` detail; enforces a size cap per
  archive and the fetch timeout; TLS via the existing rustls configuration. Redirecting outside
  the allowlist is treated as a compromised/misconfigured origin and refused — checksum
  verification is the second line, host pinning is the first. A TLS/proxy failure surfaces as the
  parked `detail`, never a panic.
- **Extraction:** tar.gz/tar.xz/zip depending on the asset (Node musl = tar.xz; uv = tar.gz;
  Bun = zip; Python standalone = tar.gz) — **new pinned direct dependencies required** (no
  archive crate exists in `Cargo.lock` today; see Q1 for the owner decision that gates the plan).
  Extraction must refuse absolute paths and `..` traversal entries and cap total extracted size
  (zip/tar-bomb hygiene) regardless of which crate is chosen.
- **GC:** runtimes are never auto-deleted while any enabled STDIO record may reference them
  (conservative: never auto-delete at all in this cycle). Cache removal is an operator action
  (`rm -rf <data_dir>/runtimes/...`). Disk growth is bounded by the catalog size × arches present.
- **Offline/air-gapped deploys:** pre-seed by copying a prepared `runtimes/` tree into the volume
  (documented). With no cache and no network, resolution lands in the parked state with
  `detail="runtime 'node' not cached and download failed: …"` — diagnosable, not a hang.

### 4. Supervisor behavior: park configuration failures, retry transient ones

`UpstreamError` variants stay as-is. What changes is classification + supervisor policy:

- **Spawn `NotFound` and resolution failures → `UpstreamError::Config(detail)`** (new mapping at
  the spawn site in `stdio.rs`; today it is `Unavailable`). `Config` already exists and maps to
  `upstream_config_error` (`error.rs:23` area). Verified consumer-safe (Q5, closed): the only
  `client_code()` consumers are manager log/event/status paths, inbound `errormap.rs:25`, and
  the test-connect in-band string (`mcp_servers.rs:547`); the test-connect probe already
  terminates on `ServerStatus::Failed` (`:554`).
- **Supervisor parks `Config` — from any transport** (builder decision D12): the supervisor's
  `Config` arm mirrors the `NeedsReauth` arm (`manager.rs:873-888`) — publish
  `ServerStatus::Failed{last_error}`, emit a `Warn` event, `park()` on the command channel until
  an operator action (enable/disable/edit/reconnect via the existing `Command` flow) resumes it.
  Parking is keyed on the **error variant, not the transport**: a misconfigured HTTP/OAuth record
  today retries through the generic backoff arm and would park the same way — that is correct
  (a config error does not heal by waiting) and transport-keying it would be a special case with
  no evidence behind it. `spawn_supervisor`'s pre-loop secret/client preparation failures are
  out of scope for the park arm (they never enter the loop; unchanged, noted as a follow-up
  candidate in the plan, not silently widened here).
- **Who may resolve/fetch (builder decision D13):** resolution lives in the connect layer
  (`stdio::connect_wrapped`), so it is reachable from every caller of `connect_with_oauth` —
  the supervisor, layer-2 `session()`/`call_probe()` (which today bypass the supervisor loop
  with no status gate, `handler.rs:249-252`/`:530-552`), and test-connection. That is intended:
  a tool call against a never-connected STDIO server fetches-and-spawns exactly like a supervisor
  attempt, and a parked server's tool call surfaces `upstream_config_error` to the client (stable
  code only) instead of spawning a bare name. Fetch is serialized by the §3 lock regardless of
  caller. The supervisor remains the only path that *parks*; layer-2/probe paths return the error.
  Park wake semantics are preserved exactly as `NeedsReauth` behaves today (park consumes the
  `ReconnectNow` command and replies nothing extra — test-connection already handles this by
  polling status, `mcp_servers.rs:549-560`).
- **Test-connection vs slow first download (builder decision D13, cont.):** the probe polls
  ~5 s (`mcp_servers.rs:551`, 50×100 ms) — far below a first managed download. Test-connection
  therefore **reports in-progress honestly**: if the supervisor is still `Connecting`/`Reconnecting`
  after the poll window with a fetch in flight, the response carries the existing status plus the
  `reconnect_error` code as today; the plan may surface `command_status` (§5) so the UI can say
  "downloading runtime…". It must never claim `Connected` for a server that has not connected
  (existing invariant, `mcp_servers.rs:537-541`).
- **Transient failures** (timeout, child died mid-handshake, HTTP dial errors) keep today's
  backoff-and-retry (`manager.rs:889-910`) unchanged.
- **`detail` goes to tracing only — never to events or API responses (builder decision D10).**
  Verified contract: `Event.detail` is documented "stable codes only"
  (`crates/fmcp-core/src/events.rs:68`), `SPEC.md:135,172` forbids internal detail to
  clients/key holders, and `crates/fmcp-server/tests/mcp_error_abstraction.rs` scans
  inbound+server for raw-detail leaks. So: every failure path gains
  `tracing::warn!(…, detail = %e.detail())` (the reported bug's log line becomes diagnosable —
  this is the operator surface), while event `detail` stays the stable `client_code`, and
  `command_detail` (§5) carries only a **curated, secret-free** human string built by the runtime
  layer itself (command name, runtime id/version, outcome category — never raw OS/network error
  text, credentialed URLs, or env values). Tool-discovery failure (`manager.rs:932-951`) likewise
  gains tracing `detail`; it keeps retrying (protocol failure, not config).

What wakes a parked server: existing paths only — record edit (`apply_change`), enable toggle,
explicit reconnect. Resolution is re-attempted on wake, so installing a runtime (or fixing `PATH`)
and pressing reconnect heals it with no restart.

### 5. Registration-time honesty (API + UI)

- **API (additive, no shape break):** a probe result rides existing surfaces — the least invasive
  carrier is additive fields on the server view/list responses for STDIO records:
  `command_status: "host" | "managed" | "missing"` plus `command_detail: String` (curated,
  secret-free human reason — see §4/D10, e.g. "`npx` not on PATH; managed Node 22 will download
  on first connect" / "`npx` not found and no cached runtime (downloads disabled)"). HTTP/SSE
  records omit or null these. Additive only — no existing field changes shape.
  *(Alternative if additive fields are unwanted: a dedicated `GET /api/mcp-servers/{id}/command-status`
  — builder picks the less invasive one in the plan, defaulting to additive fields.)*
- **The probe never downloads (builder decision D14).** Status comes from a **non-fetching
  resolvability check** — the same resolution order as §2 but stopping at the cache miss: it
  reports `host` (found on PATH), `managed` (cached and verified), or `missing` (would need a
  fetch / unknown name / unsupported), and it is cheap enough to answer on every list/view read
  (a few `stat`s + one `PATH` scan; no network, no process spawn, no lock contention with a
  running fetch). Fetching stays where §4/D13 says it may happen (connect paths). Rationale:
  a download is slow, network-dependent, and unauthenticated-input-triggered; making a GET
  perform it would give every admin session a way to spend bandwidth/disk and would make list
  reads non-deterministic. The UI therefore says "will download on first connect" — truthful,
  not a promise that the bytes are already there.
- **Pre-record preview (new form, no server id yet):** the form's Command field gets an additive
  `POST /api/mcp-servers/command-status` (body: `{ transport, command }`, same non-fetching
  check, admin-authenticated) so the status line can appear while creating a record. It is
  rate-unbounded but stat-only and admin-only — no cache needed this cycle; the plan may add a
  tiny memo if the form's debounce proves chatty.
- **Validation does not hard-reject.** Saving `command=npx` when npx is currently missing stays
  allowed (the runtime may be fetched later, or the host fixed later) — but the response/UI now
  *says so*. Hard-rejecting would break legitimate "register now, install later" flows and
  existing tests (`fmcp-server/tests/mcp_servers_routes.rs` create-stdio cases).
- **UI:** the STDIO section of `ServerForm.tsx` gains a status line under Command (from the probe):
  "`npx` found on host PATH" / "Managed Node <ver> cached and ready" / "Will download Node <ver>
  on first connect (needs network)" / "`npx` missing — <curated reason>". Test-connection keeps
  its existing contract: stable `reconnect_error` code when the supervisor reports one, status
  honestly `Connecting`/`Reconnecting` while a download is in flight (§4/D13) — it never shows
  raw detail, by contract (D10).
- **Server list:** a parked (`Failed`) STDIO row shows the badge + the stable code/curated line,
  reusing the existing status rendering; no new page.

### 6. Config surface (fmcp-core, existing pattern)

| Key | File (`fmcp.toml`) | Env | Default | Meaning |
|---|---|---|---|---|
| `stdio_runtimes_enabled` | `stdio_runtimes_enabled` | `FMCP_STDIO_RUNTIMES_ENABLED` | `true` | Master switch for managed fetch. `false` = host-PATH-only resolution (today's behavior, but with honest parking). Air-gapped deploys that pre-seed the cache set this `false` and rely on cache hits; cache hits are **still honored** when disabled. |
| `stdio_runtime_dir` | `stdio_runtime_dir` | `FMCP_STDIO_RUNTIME_DIR` | `<data_dir>/runtimes` | Where managed runtimes live. Allows a shared/read-mostly volume across replicas. |
| `stdio_fetch_timeout_secs` | — (env only) | `FMCP_STDIO_FETCH_TIMEOUT_SECS` | `300` | Cap on a single runtime download. Env-only (operational knob, not deployment topology). |

Parsing follows `config.rs:147-168` exactly (bool via `parse_bool`, paths as `PathBuf`). Unknown
keys remain ignored. `Config` gains three fields; `from_parts` tests cover file+env precedence,
matching the existing `trusted_hosts`/`upstream_allow_cidrs` test style.

### 7. Observability

- Fetch lifecycle events (existing event sink, `manager.rs:785-807` `emit` discipline, 5s bound):
  `stdio runtime download started: node@<ver>`, `… installed (<size>)`, `… failed: <detail>`.
  Server-scoped when triggered by a connect, global (no `server_id`) when triggered by a probe.
- `detail` on every connect-failure log/event (§4). The reported bug's log line becomes, e.g.:

```text
WARN fmcp_mcp::manager: connect failed, parking as config error server_id=… code=upstream_config_error detail="command 'npx' not found on PATH and managed runtime 'node@22.x' could not be fetched: <dns/tls error>"
```

- No new metrics system. Tracing + events are the existing observability story; this cycle adds
  content to them, not machinery.

### 8. Dockerfile / CI / docs

- **Dockerfile:** unchanged shape. The slim runtime stage stays slim. One additive courtesy:
  nothing required — do **not** add runtimes to the image (that is approach A).
- **Multi-arch:** catalog assets keyed by `x86_64`/`aarch64` to match the existing
  `TARGETARCH` matrix (`Dockerfile:19-39`). Downloads happen at runtime on the host arch — no CI
  change needed for the fetch path.
- **E2E gate:** a Docker smoke (manual or CI step in the plan's verification) that runs the image,
  registers a real `npx -y <tiny server>` STDIO record, and shows it reach `Connected`. This is
  the regression test for the reported bug; it is run once by the builder and its recipe recorded
  in the plan, not added as a flaky always-on CI job (network-dependent).
- **Docs:** `README.md` Docker section gains a STDIO subsection (managed runtimes, first-connect
  download, offline pre-seed recipe, `FMCP_STDIO_RUNTIMES_ENABLED=false` escape hatch);
  `docs/release.md` backup section notes `runtimes/` + `stdio-homes/` are **regenerable cache —
  excluded from the backup unit** (backing them up is harmless but pointless; restoring without
  them just re-downloads); `SPEC.md` capability note updated so "docker run works" states the
  STDIO runtime mechanism honestly.
- **CHANGELOG:** entry describing the bug fix + new config keys (breaking-change protocol in
  `docs/release.md:53-67` applies to *behavior*: spawn-missing now parks as `Failed` instead of
  eternal `Reconnecting` — called out as a deliberate, visible behavior change).

### 9. Testing strategy (feeds the plan)

- **Unit (Rust):**
  - Catalog: every entry has both-arch assets, non-empty checksums, official-origin URLs.
  - Resolution: path-command passthrough; PATH hit wins over managed; managed cache hit spawns
    absolute path + PATH prepend; managed miss → fetch → install → spawn; unknown name → Config.
  - Fetch: checksum mismatch rejects and leaves no `.ok`; torn dir (no `.ok`) re-fetches; concurrent
    triggers = one download (lock test with a counting fake fetcher); size-cap rejection.
  - `child_env`: per-server `HOME`/`TMPDIR` defaults, record-env override wins, managed `PATH`
    prepend, whitelist unchanged (`FMCP_SECRET_KEY` still absent).
  - Supervisor: `Config` parks as `Failed` and wakes on `Command`; `Unavailable` still backs off;
    `detail` present in log capture + emitted event on both paths.
  - Config: three new keys, file/env precedence, bad bool → config error.
- **Integration (Rust):** STDIO connect against the existing test echo fixture still works via
  host resolution (no managed fetch in tests — tests inject a resolution policy pointing at the
  fixture binary; no live downloads in `cargo test`).
- **API/UI:** probe fields present/absent correctly for stdio vs http records; form status-line
  rendering per `command_status` (existing `node --test` harness patterns); existing
  create-stdio-without-command 400 test unchanged.
- **Manual/E2E (recorded in plan):** `docker build` + run slim image → register
  `command=npx` tiny STDIO server → observe download event → `Connected` → call a tool. Repeat
  with `FMCP_STDIO_RUNTIMES_ENABLED=false` + empty cache → observe parked `Failed` with reason.
- Gates: `npm run check:fast`, `check:task`, `ui` tests + typecheck/build per `CONSTRAINTS.md`.
  No network in unit tests (fetcher is an injected trait; test double serves tiny tarballs).

### 10. File-level impact (expected)

- Create: `crates/fmcp-mcp/src/connect/runtime.rs` (catalog + resolution + fetch/install + cache),
  tests beside it; catalog data may live in the same module.
- Modify: `crates/fmcp-mcp/src/connect/stdio.rs` (resolution before spawn, `NotFound`→`Config`,
  per-server home/env), `connect.rs` (dispatch passes runtime context), `manager.rs` (park on
  `Config`, `detail` logging, wider `SupervisorArgs`), `types.rs` (probe view type if additive
  fields land there), `error.rs` (only if a helper is needed — mapping unchanged),
  `crates/fmcp-core/src/config.rs` (3 keys), `crates/fmcp-server/src/state.rs` + handlers
  (wire runtime context + probe fields), `crates/fmcp/src/main.rs` (build/wire),
  `ui/src/pages/views/ServerForm.tsx` (+ server list status rendering, api types),
  `README.md`, `docs/release.md`, `SPEC.md`, `CHANGELOG.md`.
- Untouched: `Dockerfile` runtime stage, `.github/workflows/*`, `deny.toml`, migrations,
  `scripts/check-arch.sh` (new code respects it: no `rmcp` outside `fmcp-mcp` — trivially true).

## Decisions

- **D1 — Approach B chosen; A and C rejected** on the owner's constraints (user-friendly without
  sidecars; non-root preserved; single-binary spirit). Recorded in §Approaches.
- **D2 — Catalog, not generic installer.** Pinned allowlist only; no operator URLs; unknown
  commands are host-only. Keeps supply-chain review to one diffable list.
- **D3 — Park, don't retry, on `Config`.** Reuses `Failed` status + existing `park()`/`Command`
  wake-up. No new status variant, no new wire code.
- **D4 — Registration stays permissive; honesty is informational.** Probe fields + UI line; no new
  400s. Existing records in the wild keep saving.
- **D5 — Superseded by D8** (per-server `HOME`/`TMPDIR` are managed-spawn-only, not universal;
  host-resolved commands keep today's environment exactly).
- **D6 — Runtimes are regenerable cache.** Lives under `data_dir`, excluded from the backup unit,
  deletable by operators, never auto-GC'd while referenceable (this cycle: never auto-deleted).
- **D7 — Tests never touch the network.** Fetcher injected; integration uses the existing echo
  fixture via host resolution. The live Docker smoke is a recorded manual verification step.
- **D8 — Per-server `HOME`/`TMPDIR` only for managed spawns.** Preserves binary-mode behavior
  (G3) while isolating managed runtime caches per upstream; record env still overrides.
- **D9 — Dedicated download client with a redirect host allowlist.** The SEC-01 guarded builder
  is unusable for release CDNs; host pinning + SHA-256 replace it for this one path.
- **D10 — Raw detail is tracing-only.** Events keep stable codes (`events.rs:68`), API responses
  keep curated secret-free strings, and the abstraction test's scope is untouched.
- **D11 — `stdio_runtime_dir` is single-writer.** Process-local serialization + atomic rename;
  multi-process sharing is documented as unsupported (degrades to redundant downloads at worst).
- **D12 — Park is keyed on the `Config` variant, not on transport.** Any transport's config error
  parks; no special-casing with no evidence behind it.
- **D13 — Any connect path may resolve/fetch; only the supervisor parks.** Layer-2 sessions and
  test-connection surface stable codes; the fetch lock makes concurrent first-connects safe;
  test-connection reports in-progress honestly instead of faking success.
- **D14 — The probe never downloads.** Status is a non-fetching stat/PATH check; a pre-record
  preview endpoint answers for unsaved forms. Downloads happen only on connect paths.

## Open questions (gate the plan; builder-check may add more)

- **Q1 — Archive extraction dependencies (OWNER-APPROVED 2026-12-14).** `Cargo.lock` contains
  **no** `tar`, `flate2`, `xz2`, or `zip` crate at any depth, so extraction cannot be built from
  already-resolved dependencies. **Decision: add pinned direct workspace deps** — `tar` + `flate2`
  (tar.gz), `xz2` (Node's tar.xz assets), and `zip` (Bun's zip assets) — exact versions,
  `cargo deny check` green. Shelling out to system tar/unzip was rejected because the slim Alpine
  image's BusyBox tools cannot be trusted for downloaded archives (xz/zip support, traversal
  safety). Asset formats actually needed (verified 2026-12-14): Node = tar.xz **and** tar.gz
  variants exist upstream (musl x64 ships both; the plan picks per-asset), uv = tar.gz,
  Bun = zip, Deno = zip (glibc only).
- **Q2 — Python provisioning shape (OWNER-APPROVED 2026-12-14).** **Decision: via uv.** The
  catalog gains only the uv runtime. `command=python3`/`python` resolves to the managed uv
  binary, and the python shim mechanism (a `bin/python3` next to managed uv delegating to
  `uv run` semantics, or an FMCP-side pre-spawn `uv python install` + exec of the installed
  interpreter) is pinned by a spike in the plan (Task 3); if no shim shape proves robust on both
  libc flavors, the fallback is the standalone-CPython catalog entry
  (astral-sh/python-build-standalone, musl `install_only.tar.gz` verified both arches).
- **Q3 — Probe carrier (builder decision, plan-pinned).** Additive `command_status` +
  `command_detail` fields on `ServerView` (list/get/create/update responses, STDIO records only;
  HTTP/SSE omit them) **plus** the D14 pre-record preview `POST /api/mcp-servers/command-status`
  for the unsaved form. No dedicated per-id GET: the additive fields answer every saved-record
  question the list page and edit dialog have, with one code path (the non-fetching check).
- **Q4 — `bun`/`bunx` + Node-arm64-musl gap (builder decision, verified 2026-12-14).**
  `bun` **is** in the v1 catalog (musl zips verified both arches, GitHub digest-pinned).
  **Deno is gnu-only** (no musl build exists) — host-only on Alpine, managed only on glibc
  hosts, per the §1 libc rule. **Node has no `linux-arm64-musl` asset** (musl builds exist only
  for x64; arm64 ships glibc tar.xz/tar.gz only), so on `linux/arm64`+musl the Node catalog entry
  is *unavailable* and `npx` parks with a precise reason — the catalog availability rule is
  therefore keyed per (arch, libc) asset, never "entry exists ⇒ fetchable everywhere". uv, Bun,
  and python-build-standalone all ship musl for both arches.
- **Q5 — Spawn-error remapping scope (verified 2026-12-14, closed).** `client_code()` consumers
  are exactly: manager log/event/status paths, inbound `errormap.rs:25`, and the test-connect
  in-band string (`mcp_servers.rs:547`, whose comment already promises "stable client code only").
  Remapping spawn-missing `Unavailable`→`Config` breaks no contract; the test-connect probe
  already terminates on `ServerStatus::Failed` (`mcp_servers.rs:554`), which is the parked state
  this design publishes. No owner decision needed.

## Risks accepted with Approach B

- First-connect latency (tens of seconds to minutes on slow links) for the first STDIO server of
  each runtime kind — visible in events, one-time per volume.
- Catalog curation burden: each runtime bump is a reviewed checksum diff; stale pins eventually
  need bumping (documented in `docs/release.md` runbook additions).
- Managed downloads execute fetched code in-process-adjacent trust (child process, `fmcp` user) —
  mitigated by hostname pinning + SHA-256, not eliminated; same trust class as `npx -y` itself,
  which STDIO registration already implies.
