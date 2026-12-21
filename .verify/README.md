# Verification harness

Scripted proof that FMCP works as a user experiences it: one real
`fmcp serve` process, driven through its HTTP API, its MCP endpoint,
its CLI and its embedded admin UI, with evidence captured on disk.

Entry point: `bash scripts/verify.sh` (bar-guard → typecheck → lint →
test → smoke). The smoke stage runs `bash .verify/lib/smoke.sh`, which
launches, doctors, drives and cleans up exactly as described here.
Nothing in `scripts/verify.sh` takes an argument that changes what it
checks; the only knobs are `SKIP_SEMGREP=1` / `SKIP_GITLEAKS=1` for a
machine without those scanners, and they are reported, never silent.

This directory is written to be read cold: every command below is the
real one, not an example.

## What a user touches

- **Admin UI** (`/workspace`, React SPA embedded in the binary) — the
  primary surface: Servers, Virtual MCP, Virtual Keys, Logs.
- **Admin REST API** (`/api/*`, session cookie `fmcp_session`).
- **MCP inbound endpoint** (`/mcp`, `/mcp/<slug>`, `/mcp/sse`) for key
  holders, plus `fmcp stdio` as the STDIO bridge.
- **CLI**: `fmcp serve | admin create | health | stdio`.

The harness' browser drives are the UI; `api.sh` drives the REST API,
the MCP endpoint, the bridge and the CLI.

## Launch

```bash
mise exec -- cargo build -p fmcp                 # without UI
(cd ui && npm run build)                         # ui/dist for embed-ui
mise exec -- cargo build -p fmcp --features embed-ui   # UI in the binary
mise exec -- cargo build -p fmcp-mcp --features test-fixtures --bin fmcp-test-echo-mcp
bash .verify/lib/launch.sh
```

`launch.sh` wipes and recreates `target/verify-scratch/data` (an empty
data dir), writes `target/verify-scratch/fmcp.toml` with
`http_listen = "127.0.0.1:0"` (an ephemeral port, so parallel checkouts
never collide), starts `target/debug/fmcp serve --config …` with the
fixture admin env (`FMCP_ADMIN_EMAIL` / `FMCP_ADMIN_PASSWORD`, the
documented dev fallback) and records pid, address and base URL under
`target/verify-scratch/`.

**Ready** means: the startup banner `listening on <addr>` appeared on
stdout *and* `GET /health` answers `{"status":"ok"}`. Migrations, catalog
seeding and the first admin all happen inside `serve` before it binds,
so a bound port is already a usable instance; the health probe confirms
it answers.

Teardown: `bash .verify/lib/cleanup.sh` (SIGTERM to the recorded pid,
bounded wait, SIGKILL only that pid; removes the data dir; keeps
evidence).

One instance is driven serially. Two instances could run side by side
(ephemeral ports, separate data dirs), but the drives mutate shared
fixtures (the `echo` server, the `Disc` server) so the harness runs
them in order on one instance.

## Doctor

```bash
bash .verify/lib/doctor.sh
```

Read-only. Checks the recorded pid is alive *and* is our fmcp
(`/proc/<pid>/cmdline`), that `ss -ltnp` shows that pid owning the
port, that `/health` is ok and that `/api/me` without a cookie is 401.
Run it before the first drive and after any failed drive.

## Drive

| Feature | Drive | Command |
|---|---|---|
| [servers](features/servers.md) | `.verify/drive/servers.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… ECHO_BIN=… bun .verify/drive/servers.mjs` |
| [virtual-keys](features/virtual-keys.md) | `.verify/drive/keys-and-mcp.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/keys-and-mcp.mjs` |
| [mcp-inbound](features/mcp-inbound.md) | `.verify/drive/api.sh` | `bash .verify/drive/api.sh` |
| [cli-and-bridge](features/cli-and-bridge.md) | `.verify/drive/api.sh` | `bash .verify/drive/api.sh` |

`smoke.sh` exports `VERIFY_CHROME`, `VERIFY_PUPPETEER`, `BASE` and
`ECHO_BIN` itself; `common.sh` discovers Chrome and puppeteer-core
(see Helpers).

Selectors are stable handles only: `data-testid` attributes from the UI
source, accessible roles for Radix menus/dialogs, route paths, and MCP
protocol methods. No coordinates, no tab order.

## Evidence

Every drive writes to `.verify/evidence/` (git-ignored, kept forever):

- `servers/*.png`, `keys/*.png` — screenshots of the action and the
  resulting state (form filled, confirm dialog, post-action page).
- `smoke-<UTC timestamp>/` per smoke run: `serve.out`, `serve.err`
  (server log from the run) and `run.txt` (date, commit, exit status).

Proofs are taken on the real user path, never through test-only
endpoints: the UI drives click real controls; the API drive uses the
same routes the SPA calls. Side effects invisible in a screenshot
(the API key value cleared, grants enforced on the wire) are asserted
over the API or the MCP endpoint in the same drive. No external system
is mocked — the upstream is a real MCP server (the in-repo echo
fixture binary) spoken to over real STDIO.

After cleanup, evidence must still exist:
`ls .verify/evidence/smoke-*/run.txt`.

## Cleanup

`bash .verify/lib/cleanup.sh`, also run by `smoke.sh`'s trap on every
exit path (success or failure). It stops only the pid it started
(never by process name), removes the instance's data dir and scratch
logs, and never touches `.verify/evidence/`.

## Helpers

- `lib/common.sh` — paths, fixture credentials, binary and scratch
  locations; resolves Chrome for Testing from `~/.omp/puppeteer/chrome/`
  (override `VERIFY_CHROME`) and puppeteer-core from the global bun
  install (override `VERIFY_PUPPETEER`).
- `lib/launch.sh` / `lib/doctor.sh` / `lib/cleanup.sh` — the instance
  lifecycle above.
- `lib/api.sh` — `login`, `api <METHOD> <path> [body]` (curl + cookie
  jar), `api_status`.
- `lib/mcp_rpc.mjs` — one-shot MCP Streamable-HTTP client:
  `node lib/mcp_rpc.mjs <base> <token> list|call <name> [argsJson]`.
- `lib/browser.mjs` — puppeteer plumbing (launch, error collection,
  `clickTestId` that waits for the element to be the actual hit target,
  Radix `selectOption`, `login`).
- `lib/smoke.sh` — the orchestrated run: launch → doctor → seed →
  drives → evidence → cleanup.

## Mutation proof

A harness that never fails is a rubber stamp. Record:

- Date: 2026-12-21 (local date of the run; `%cs` compares against it)
- Feature: servers (Disconnect account confirm dialog)
- Command: `bash scripts/verify.sh`
- Mutation: `data-testid="server-disconnect-confirm"` renamed to
  `server-disconnect-confirm-broken` in `ui/src/pages/Servers.tsx`
- Result: exit 1, first failing stage and lines:

```
=== verify stage: test ===
(fail) disconnect action confirms, calls the endpoint, and closes [5008.41ms]
  ^ this test timed out after 5000ms.
...
verify: FAILED in stage 'test' (exit 1)
```

The smoke stage fails the same mutation independently (rebuilt UI +
binary, `bash .verify/lib/smoke.sh`):

```
servers: DRIVE FAILED: Waiting for selector `[data-testid="server-disconnect-confirm"]` failed
smoke: FAILED (a drive exited 1; see the output above)
```

After restoring the file, `bash scripts/verify.sh` exits 0
("verify: all stages passed", same day).

The record expires when the harness changes: if
`git log -1 --format=%cs -- scripts/verify.sh .verify/` is later than
the date above, re-prove before trusting it.

## Known limits

- The UI drives run against the embedded UI, so the smoke stage
  rebuilds `ui/dist` unconditionally (a stale dist once let a broken UI
  pass the drive).
- OAuth authorize against a real provider is not driven: it needs an
  external account and a browser round trip to the provider. The
  authorize URL construction is covered by the Rust route tests; the
  harness drives the local half only (dialog opens, copy/paste paths).
- Docker image build/run is not part of the smoke (minutes + network);
  `scripts/docker-smoke.sh` and `crates/fmcp/tests/docker.rs` cover it.
