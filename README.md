# FMCP

FMCP is an MCP gateway bridge in one Rust binary: MCP clients (Claude Code, Cursor, Copilot, Codex,
VS Code) connect to a single FMCP endpoint, and FMCP forwards to registered upstream MCP servers.
It adds a **virtual MCP** layer (named tool subsets across upstreams) and **virtual keys**
(per-holder grants deciding exactly which servers and tools are visible and callable).

Status: under active development; see `SPEC.md` for the V1 contract and `tasks/plan.md` for the
task plan.

## Development

Toolchain is pinned via [mise](https://mise.jdx.dev/) (`mise.toml`; Rust stable, MSRV 1.88).
All Rust commands run through `mise exec --`; the npm scripts mirror the quality gates defined in
`CONSTRAINTS.md`.

```bash
mise exec -- cargo build --workspace
npm run check:fast   # fmt + clippy -D warnings + semgrep + gitleaks
npm run check:task   # check:fast + cargo test --workspace
npm run check:full   # check:task + cargo deny check + osv-scanner
```

Architecture rule: `rmcp` usage is confined to the `fmcp-mcp` crate (enforced by
`scripts/check-arch.sh` and `deny.toml` at review time).

## Benchmarks

All four benchmarks are measured-only (`CONSTRAINTS.md`): they run manually
(locally or via `.github/workflows/bench.yml`, `workflow_dispatch`) and never
gate a build, because criterion numbers are runner-noise-sensitive. Every
table quotes measured values verbatim from its run — re-runs replace the
rows, they do not get rounded toward expectations. Since 2026-12-21 every
listener (production `main.rs`, fixtures, benches) sets `TCP_NODELAY`
(`axum::serve` on a raw `TcpListener` never did — see `PERF.md`), so rows
from that date measure the forwarding path directly. Rows recorded before
then carry a common-mode ~40 ms Nagle/delayed-ACK stall (rmcp SSE
transport): read those rows' deltas and flat-across-levels shapes, not
their absolute loopback milliseconds, as the forwarding cost.

### `proxy_overhead` — layer-2 forwarding overhead (fmcp-mcp)

`crates/fmcp-mcp/benches/proxy_overhead.rs` measures layer-2 forwarding
(`UpstreamManager::session()` + `call_tool`) against a direct connector
connection to the same in-process echo upstream, with matched session
lifecycles. Overhead = mean(layer2) − mean(direct) per pair; criterion
defaults per plan 03 (sample 100, warmup 1 s, measurement 10 s).

| Date | Commit | Pair | Mean (layer-2 − direct) | Median (layer-2 − direct) |
|------|--------|------|--------------------------|----------------------------|
| 2026-12-14 | `7760e99` | reused session, `call_tool` only | +0.14 ms | +0.23 ms |
| 2026-12-14 | `7760e99` | fresh session + `call_tool` + close | −4.26 ms | −10.89 ms |
| 2026-12-21 | `42366717` | reused session, `call_tool` only | +5.24 µs | +412 ns |
| 2026-12-21 | `42366717` | fresh session + `call_tool` + close | +37.83 µs | +7.70 µs |

Accepted: overhead mean < 2 ms (margin under the < 5 ms p99 spec target).
2026-12-14 rows carry the listener Nagle stall described above; from
2026-12-21 (TCP_NODELAY on every listener) the pairs measure the
forwarding path itself: criterion means 2026-12-21 (direct_reused
246.2 µs, layer2_reused 251.6 µs, direct_fresh 879.4 µs,
layer2_fresh 917.3 µs). Paired pass (n=100, reused pair,
back-to-back), four alternating rounds 2026-12-21: p50 −0.004…+0.002 ms,
p95 0.031…0.140 ms, p99 0.107…2.200 ms — two orders of magnitude under
the 5 ms line. Pre-2026-12-21 paired passes (p50 −40.609 ms, p95
−39.804 ms, p99 −39.488 ms) show the same stall on both sides (the
negative sign means layer-2 ran fractionally faster, not that the proxy
was free); quote current numbers, not expectations, on re-runs.
Reproduce: `mise exec -- cargo bench -p fmcp-mcp --bench proxy_overhead`.

### `visible_tools` — grant matcher, pure (fmcp-core)

`crates/fmcp-core/benches/visible_tools.rs` times the pure grant matcher at
three production-shaped scales, glob compilation inside the timed region and
inputs prebuilt outside it. Per-scale exposed-count assertions run before
timing, so a broken fixture cannot report a vacuously fast number (small
1×5 direct `All`; medium 6×40 with scoped `get_*` and VMCP `admin_*`
exclude; large 12×100 across 3 VMCPs). Criterion: sample 100, measurement
3 s.

| Date | Commit | Scale | Exposed | Mean |
|------|--------|-------|---------|------|
| 2026-12-14 | `a63f623` | small (1×5) | 5 | 2.38 µs |
| 2026-12-14 | `a63f623` | medium (6×40) | 120 | 92.3 µs |
| 2026-12-14 | `a63f623` | large (12×100) | 1105 | 801.6 µs |

Reproduce: `mise exec -- cargo bench -p fmcp-core --bench visible_tools`.

### `inbound_e2e` — full inbound path (fmcp-mcp)

`crates/fmcp-mcp/benches/inbound_e2e.rs` drives the real inbound Streamable
HTTP path over a real SQLite store with virtual-key auth: mode (a)
per-request union scope resolution (mount.rs shape) vs mode (b)
initialize-time static scope, union route only. The medium seed mirrors the
`visible_tools` medium shape exactly (6×40). `list_cache_miss` pays a fresh
handshake per iteration (setup, outside the timed region); the medium
`call_denied` asserts JSON-RPC `-32601` per iteration (the small pair's
probe is the `call_unknown` upstream-miss path — see the correction note
below). Criterion: sample 20, warmup 1 s, measurement 5 s (criterion
extends measurement where 20 samples of ~43 ms iterations do not fit).
The bench middleware omits production's Host allowlist and
session-owner binding layers (named in the bench source header), so
these numbers exclude that cost and must not be quoted as full inbound
auth overhead.

| Date | Commit | Group | Mean |
|------|--------|-------|------|
| 2026-12-14 | `c54376a` | mode_a/small/list_cache_hit | 42.852 ms |
| 2026-12-14 | `c54376a` | mode_a/small/list_cache_miss | 42.428 ms |
| 2026-12-14 | `c54376a` | mode_a/small/call_allowed | 42.870 ms |
| 2026-12-14 | `c54376a` | mode_a/small/call_denied | 42.823 ms |
| 2026-12-14 | `c54376a` | mode_a/small/scope_resolution | 49.551 µs |
| 2026-12-14 | `c54376a` | mode_a/medium/list_cache_hit | 44.084 ms |
| 2026-12-14 | `c54376a` | mode_a/medium/list_cache_miss | 43.356 ms |
| 2026-12-14 | `c54376a` | mode_a/medium/call_allowed | 43.949 ms |
| 2026-12-14 | `c54376a` | mode_a/medium/call_denied | 43.554 ms |
| 2026-12-14 | `c54376a` | mode_a/medium/scope_resolution | 142.55 µs |
| 2026-12-14 | `c54376a` | mode_b/medium/list_cache_hit | 42.516 ms |
| 2026-12-14 | `c54376a` | mode_b/medium/call_allowed | 42.828 ms |
| 2026-12-21 | `42366717` | mode_a/small/list_cache_hit | 319.3 µs |
| 2026-12-21 | `42366717` | mode_a/small/list_cache_miss | 460.1 µs |
| 2026-12-21 | `42366717` | mode_a/small/call_allowed | 636.5 µs |
| 2026-12-21 | `42366717` | mode_a/small/call_unknown | 345.4 µs |
| 2026-12-21 | `42366717` | mode_a/small/scope_resolution | 92.7 µs |
| 2026-12-21 | `42366717` | mode_a/medium/list_cache_hit | 1.143 ms |
| 2026-12-21 | `42366717` | mode_a/medium/list_cache_miss | 2.422 ms |
| 2026-12-21 | `42366717` | mode_a/medium/call_allowed | 874.3 µs |
| 2026-12-21 | `42366717` | mode_a/medium/call_denied | 560.8 µs |
| 2026-12-21 | `42366717` | mode_a/medium/scope_resolution | 238.4 µs |
| 2026-12-21 | `42366717` | mode_b/medium/list_cache_hit | 683.1 µs |
| 2026-12-21 | `42366717` | mode_b/medium/call_allowed | 502.4 µs |

Recorded-label correction (2026-12-14 ship review): the small pair's
`mode_a/small/call_denied` row above measures the upstream-miss `-32601`
path, not a grant denial — the small upstream serves only `echo` under an
`All` grant, so no existing-but-denied tool exists at that scale. The
bench source renames that group to `call_unknown`; the medium
`call_denied` pair is the grant-denied probe (the tool exists upstream
on an ungranted server). Recorded values are unchanged.

Manual pass (informational, printed after the groups):
`mode_a/medium list_cache_hit=45.549ms list_cache_miss=43.285ms
scope_resolution=0.620ms`. Both loops time only the `tools/list` round trip —
each iteration's clock stops before the 120-name assert parses the
response, and the miss loop's fresh handshake is untimed setup, mirroring
the criterion `list_cache_miss` `iter_batched` setup. (The recorded line
above predates that timing fix; the hit value included the assert parse.)

Re-measured after the 2026-12-14 ship review fixed that asymmetry and added
the mode_b/small view pins: `mode_a/medium list_cache_hit=43.903ms
list_cache_miss=42.737ms scope_resolution=0.495ms`, criterion groups within
`−1.9%…+0.4%` of the table above — except `mode_a/medium/scope_resolution`,
which measured 352–376 µs here and 353–388 µs on unmodified `fcf270a`
(the recorded 142.55 µs did not reproduce at either revision, so the row is
a recording from the original run, not a regression signal). The hit/miss ordering is **noise**,
not a result: the difference is far below the ~40 ms loopback stall, so it
inverts across runs (the criterion pair shows the same inversion, 44.084 vs
43.356 ms). No wall-clock ordering assertion is made; the asserted tripwire
is structural — both paths must expose the full 120-name medium view, so a
degenerate fresh-session view fails instead of timing green.
Reproduce: `mise exec -- cargo bench -p fmcp-mcp --bench inbound_e2e`.

### `concurrency` — closed-loop clients (fmcp-mcp)

`crates/fmcp-mcp/benches/concurrency.rs` is a hand-rolled `main` bench (no
criterion groups): 10/50/100 concurrent closed-loop clients against the
mode-(a) inbound stack (medium seed). Each task handshakes, warms up
untimed (one list + one call), then runs timed 1:1 list/call to a shared
deadline; errors are counted, never unwrapped. `FMCP_BENCH_SECS` overrides
the default 10 s per level (accepted range 1–300). Percentiles use the same
formula as the `proxy_overhead` paired pass; an empty sample set prints
`n/a` rather than `0.000ms`, and warm-up outcomes never enter the timed
error rate. Every timed list must expose the full 120-name medium view, so a
degenerate view counts as an error instead of timing green. Flat latencies
across levels = the numbers are loopback-stall dominated, not forwarding
bound.

| Date | Commit | Level | ops | errors | list p50/p95/p99 | call p50/p95/p99 |
|------|--------|-------|-----|--------|------------------|------------------|
| 2026-12-14 | `7c86371` | 10 | 2235 | 0 | 44.187/46.703/47.583 ms | 44.405/47.086/47.978 ms |
| 2026-12-14 | `7c86371` | 50 | 11658 | 0 | 42.084/43.702/44.885 ms | 42.397/44.240/45.625 ms |
| 2026-12-14 | `7c86371` | 100 | 22464 | 0 | 42.596/49.497/52.836 ms | 42.887/50.039/53.113 ms |
| 2026-12-21 | `42366717` | 10 | 28690 | 0 | 3.134/5.490/7.357 ms | 3.022/5.647/7.813 ms |
| 2026-12-21 | `42366717` | 50 | 24172 | 0 | 19.487/29.822/36.138 ms | 19.462/29.817/36.140 ms |
| 2026-12-21 | `42366717` | 100 | 32930 | 0 | 29.209/34.065/39.184 ms | 29.319/34.147/39.439 ms |

Verbatim run lines (2026-12-14 rows predate TCP_NODELAY; 2026-12-21 rows
measure the forwarding path — latencies now scale with load because the
10-client level is throughput-bound, not stall-bound):
`level=10 secs=10 ops=2235 errors=0 list_p50=44.187ms list_p95=46.703ms list_p99=47.583ms call_p50=44.405ms call_p95=47.086ms call_p99=47.978ms`;
`level=50 secs=10 ops=11658 errors=0 list_p50=42.084ms list_p95=43.702ms list_p99=44.885ms call_p50=42.397ms call_p95=44.240ms call_p99=45.625ms`;
`level=100 secs=10 ops=22464 errors=0 list_p50=42.596ms list_p95=49.497ms list_p99=52.836ms call_p50=42.887ms call_p95=50.039ms call_p99=53.113ms`;
`level=10 secs=10 ops=28690 errors=0 list_p50=3.134ms list_p95=5.490ms list_p99=7.357ms call_p50=3.022ms call_p95=5.647ms call_p99=7.813ms`;
`level=50 secs=10 ops=24172 errors=0 list_p50=19.487ms list_p95=29.822ms list_p99=36.138ms call_p50=19.462ms call_p95=29.817ms call_p99=36.140ms`;
`level=100 secs=10 ops=32930 errors=0 list_p50=29.209ms list_p95=34.065ms list_p99=39.184ms call_p50=29.319ms call_p95=34.147ms call_p99=39.439ms`.
2026-12-14 ship-review re-run (`FMCP_BENCH_SECS=1`, proves the harness still
runs after the view-pin and warm-up fixes; not comparable to the 10 s rows):
`level=10 secs=1 ops=216 errors=0 list_p50=42.973ms list_p95=44.736ms
list_p99=45.324ms call_p50=42.916ms call_p95=44.468ms call_p99=46.177ms`;
`level=50 secs=1 ops=978 errors=0 ...`; `level=100 secs=1 ops=1570
errors=0 ...`.

Reproduce: `mise exec -- cargo bench -p fmcp-mcp --bench concurrency`
(`FMCP_BENCH_SECS=<n>` for a shorter run).

## Deployment

### Docker quickstart

```bash
docker run -d --name fmcp \
  -v fmcp-data:/data -p 127.0.0.1:8080:8080 \
  ghcr.io/ilmannafi11/fmcp:stable
```

On first run the entrypoint writes a default `/data/fmcp.toml` (listening on
`0.0.0.0:8080` inside the container) and `fmcp serve` creates `fmcp.db` and
`secret.key` in the volume. The container runs as the unprivileged `fmcp`
user, which owns `/data`.

### Bind loopback by default; TLS termination is mandatory off-loopback

FMCP serves **plaintext HTTP**. It binds loopback by default — keep the host
port published on loopback only (`-p 127.0.0.1:8080:8080`), as above.

For any non-loopback access you **MUST** front FMCP with a TLS-terminating,
validating reverse proxy (e.g. Caddy, nginx, Traefik) that terminates HTTPS
and forwards to the loopback port. Exposing the plaintext port directly on a
public interface leaks admin credentials, virtual-key tokens, and stored
upstream secrets in cleartext.

Behind TLS, set `public_base_url` to the `https://` URL in `fmcp.toml` (or
`FMCP_COOKIE_SECURE=true`): a public `https://` base URL (or the env override)
enables the `Secure` flag on the session cookie, so credentials are never
sent over plaintext.

The admin API and the MCP mount also guard the `Host` header (DNS-rebinding
defense): only loopback names/IPs, the listen IP, IP literals, the
`public_base_url` host, and names in `trusted_hosts` (file) /
`FMCP_TRUSTED_HOSTS` (comma-separated env) are accepted; anything else gets
403. Behind the proxy above, the public hostname is normally the
`public_base_url` host and is therefore accepted automatically — list any
additional public names in `trusted_hosts`.

Upstream URLs are guarded at connect time (SSRF): a host must resolve only to
global addresses, except that **loopback is always allowed implicitly** —
`FMCP_UPSTREAM_ALLOW_CIDRS` never needs a `127.0.0.0/8` entry, and loopback
cannot be removed from the allowlist. List the additional non-global CIDRs
(e.g. `10.0.0.0/8`) that legitimate upstreams live on.

When the listener is **unspecified** (`0.0.0.0`/`::`, as in the container
default above), the Host guard necessarily accepts any IP-literal `Host`
(the listen IP is every interface) and logs a warning per admission — the
operator is responsible for keeping that listener behind a proxy or on a
trusted network; DNS names are still rejected unless trusted.

**Docker note (session cookie):** the container default listens on
`0.0.0.0`, which is *not* a loopback-only listener, so the session cookie
defaults to `Secure` — browsers will not send it over the published
plaintext port, and admin login appears stuck until you front the container
with the TLS proxy above (the expected setup). `FMCP_COOKIE_SECURE=false`
disables that for throwaway local dev only; never on a shared host.

### Back up `/data` as a unit

The data directory holds `fmcp.db`, `secret.key`, and `fmcp.toml`. **Back up
all three together: the DB without `secret.key` is useless (its encrypted
credentials cannot be decrypted), and `secret.key` without the DB protects
nothing.** Snapshot before every upgrade — see the backup/restore and
rollback procedures in [`docs/release.md`](docs/release.md).

### STDIO upstreams: managed on-demand runtimes

The slim Docker image ships no Node, Python, uv, Git, or Bash for STDIO
upstreams to spawn. Instead of baking them into the image, FMCP resolves
each STDIO `command` at connect time: explicit path → host `PATH` → managed
cache → download. Known launchers map to pinned, checksum-verified
runtimes downloaded from the official upstream release into the data
directory: `node`/`npm`/`npx` → Node, `uv`/`uvx`/`python`/`python3` → uv,
`bun`/`bunx` → Bun. The first connect therefore downloads (seconds to
minutes, bounded by `stdio_fetch_timeout_secs`, default 300); later
connects reuse the cache under `runtimes/` (default `<data_dir>/runtimes`,
override with `FMCP_STDIO_RUNTIME_DIR`). One caveat: the `python`/
`python3` shims delegate to the pinned `uv` binary with interpreter
downloads disabled (`UV_PYTHON_DOWNLOADS=never`), so they use only an
already-provisioned interpreter (host or pre-seeded uv cache) and fail
closed otherwise - no unpinned interpreter is ever fetched at spawn
time (see "Defaults and residual trust" in
[`docs/release.md`](docs/release.md)). Host-resolved commands keep
today's environment unchanged; only managed spawns get a prepended
runtime `bin/` on `PATH` and a per-server `HOME`/`TMPDIR` under
`stdio-homes/<server_id>/`. Unknown bare names and commands containing
`/` never trigger a download — they resolve only via path/host `PATH`.
Empty `PATH` components (`::`, leading/trailing `:`) are dropped
before resolution so a cwd-planted binary cannot win over the
verified managed cache; relative (non-empty) `PATH` components such
as `.` are the operator's responsibility, exactly as with `execvp`.

Config keys (file in `fmcp.toml`, env overrides): `stdio_runtimes_enabled`
/ `FMCP_STDIO_RUNTIMES_ENABLED` (default `true`), `stdio_runtime_dir` /
`FMCP_STDIO_RUNTIME_DIR` (default unset → `<data_dir>/runtimes`),
`stdio_fetch_timeout_secs` / `FMCP_STDIO_FETCH_TIMEOUT_SECS` (default
`300`; `0` is a config error). Set `FMCP_STDIO_RUNTIMES_ENABLED=false` to
disable downloads entirely — cached runtimes are still honored — for
offline/air-gapped deployments and tests.

**Pre-seed (offline):** copy a populated cache into the volume before
first start, e.g. `cp -a runtimes/ <volume>/` (preserving the
`<arch>-<libc>/<runtime>/<version>/` layout and its `.ok` markers), then
run with downloads disabled if desired. The `.ok` marker carries the
archive SHA-256 that produced the install; a marker naming a different
digest — including legacy `ok`/empty markers from older builds — is
ignored and the runtime re-downloads (or parks when downloads are
disabled). Keep the runtime dir private
(`0700`): anything that can write the cache can substitute binaries,
and the per-server `HOME`/`TMPDIR` isolation does not protect against
a malicious stdio child running as the same user. Without network and
without a pre-seeded cache, resolution failures are deterministic
(`failed` park with a curated reason); transient download failures
(network/timeout/5xx) back off and retry instead of parking forever.

**Known asset gaps:** upstream publishes no Node `linux-arm64-musl` build,
so `npx`/`node` on arm64-musl (the slim arm64 image) cannot be managed —
the probe reports `missing` naming the `(arch, libc)` gap rather than
fetching a 404. Node, uv, and Bun all publish glibc (`gnu`) builds for
x86_64/aarch64, and those are catalogued alongside the musl builds.
Deno is host-only (no musl catalog entry): provide it on
`PATH` or via an explicit path. The admin form/API probe
(`command_status`: `host` / `managed` / `missing`) never downloads; only
connect does.

## License

MIT — see [LICENSE](LICENSE).
