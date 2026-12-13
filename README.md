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

## Proxy overhead benchmark

`crates/fmcp-mcp/benches/proxy_overhead.rs` measures layer-2 forwarding
(`UpstreamManager::session()` + `call_tool`) against a direct connector
connection to the same in-process echo upstream, with matched session
lifecycles. Overhead = mean(layer2) − mean(direct) per pair; criterion
defaults per plan 03 (sample 100, warmup 1 s, measurement 10 s).

| Date | Commit | Pair | Mean (layer-2 − direct) | Median (layer-2 − direct) |
|------|--------|------|--------------------------|----------------------------|
| 2026-12-14 | `7760e99` | reused session, `call_tool` only | +0.14 ms | +0.23 ms |
| 2026-12-14 | `7760e99` | fresh session + `call_tool` + close | −4.26 ms | −10.89 ms |

Accepted: overhead mean < 2 ms (margin under the < 5 ms p99 spec target).
Paired pass (n=100, reused pair, back-to-back): p50 −40.609 ms,
p95 −39.804 ms, p99 −39.488 ms — passes the < 5 ms line, but the
paired direct call shows the ~40 ms stall while layer-2 does not,
so the paired deltas are dominated by loopback transport timing,
not forwarding cost. Criterion raw means (direct_reused 41.775 ms,
layer2_reused 41.918 ms, direct_fresh 13.546 ms, layer2_fresh
9.285 ms) likewise include that loopback stall on the reused pair
(rmcp SSE transport, present on both sides there). Quote these
numbers, not expectations, on re-runs.
Reproduce: `mise exec -- cargo bench -p fmcp-mcp --bench proxy_overhead`.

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

## License

MIT — see [LICENSE](LICENSE).
