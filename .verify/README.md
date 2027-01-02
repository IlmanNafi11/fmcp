# Verification harness

Scripted proof that FMCP works as a user experiences it: one real
`fmcp serve` process, driven through its HTTP API, its MCP endpoint,
its CLI, its embedded admin UI, and (against a Canva-shaped mock OAuth
provider) its OAuth authorize flow, with evidence captured on disk.

Entry point: `bash scripts/verify.sh` (bar-guard → typecheck → lint →
test → smoke-feature-map → smoke-oauth-redirect). The last two stages
run `bash .verify/lib/smoke.sh` and `bash .verify/helpers/smoke.sh`,
which launch, doctor, drive and clean up exactly as described here.
Nothing in `scripts/verify.sh` takes an argument that changes what it
checks; the only knobs are `SKIP_SEMGREP=1` / `SKIP_GITLEAKS=1` for a
machine without those scanners, and they are reported, never silent.

This directory is written to be read cold: every command below is the
real one, not an example.

## What a user touches

- **Admin UI** (`/workspace`, React SPA embedded in the binary) — the
  primary surface: Dashboard, Servers, Virtual MCP, Virtual Keys, Logs.
- **Admin REST API** (`/api/*`, session cookie `fmcp_session`).
- **MCP inbound endpoint** (`/mcp`, `/mcp/<slug>`, `/mcp/sse`) for key
  holders, plus `fmcp stdio` as the STDIO bridge.
- **CLI**: `fmcp serve | admin create | health | stdio`.

The harness' browser drives are the UI; `api.sh` drives the REST API,
the MCP endpoint, the bridge and the CLI.

## Two harnesses

- `lib/` + `drive/` (feature map): one instance on an **ephemeral
  port** (parallel checkouts never collide), scratch under
  `target/verify-scratch/`; drives servers, virtual keys, MCP inbound,
  CLI and the STDIO bridge (see `features/`). The upstream is a real
  MCP server — the in-repo echo fixture binary over real STDIO.
- `helpers/` (redirect policy): fixed ports 18790/18791 (refuses to
  double-drive), a **mock OAuth provider** shaped like Canva that
  refuses every non-loopback redirect at authorize, and an instance
  with the non-loopback `public_base_url` that makes the redirect
  probe take the fallback path. Drives the OAuth code flow end to end
  (see [features/oauth-authorization.md](features/oauth-authorization.md)).

## Launch

Feature-map harness:

```bash
mise exec -- cargo build -p fmcp                 # without UI
(cd ui && npm run build)                         # ui/dist for embed-ui
mise exec -- cargo build -p fmcp --features embed-ui,test-fixtures   # UI + /api/debug/upstreams seam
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
stdout *and* `GET /health` answers `{"status":"ok"}`. Migrations and the
first admin happen inside `serve` before it binds, so a bound port is
already a usable instance; the health probe confirms it answers. No
servers are seeded (a fresh install registers zero; the catalog is a
picker, `GET /api/catalog` returns its static list).

Teardown: `bash .verify/lib/cleanup.sh` (SIGTERM to the recorded pid,
bounded wait, SIGKILL only that pid; removes the data dir; keeps
evidence).

One instance is driven serially. Two instances could run side by side
(ephemeral ports, separate data dirs), but the drives mutate shared
fixtures (the `echo` server, the `Disc` server) so the harness runs
them in order on one instance.

Redirect-policy harness:

```bash
.verify/helpers/launch.sh          # stdout: line 1 = BASE, line 2 = MOCK
```

- Builds `target/debug/fmcp` with `--features embed-ui` (no-op when warm),
  starts a **mock OAuth provider** (`.verify/helpers/mock_oauth_provider.py`,
  port 18791) and one `fmcp serve` instance (port 18790, overridable via
  `FMCP_VERIFY_PORT` / `FMCP_VERIFY_MOCK_PORT`).
- Instance config: temp data dir (fresh DB + migrations on every launch;
  no servers are seeded — `GET /api/catalog` is the static picker list),
  `public_base_url =
  http://fmcp-verify.example.com` (non-loopback on purpose: it is what
  makes the redirect probe take the fallback path), `cookie_secure = false`
  (curl, the browser stand-in, refuses Secure cookies over plain HTTP).
- **Ready** = `/health` answers AND the `fmcp admin create` in the launch
  script succeeded; launch prints the base URLs only after both. The
  startup banner `listening on <addr>` in `.verify/run/fmcp.log` is the
  bind marker.
- Refuses to start when a recorded instance is alive or a port is taken:
  double-driving a shared instance corrupts sessions. If launch fails, it
  tears down what it started before exiting.
- Teardown: `.verify/helpers/cleanup.sh` (also runs on smoke exit, trap).

Environment after launch: `.verify/run/env` (`BASE`, `MOCK`,
`PUB_ORIGIN`, `DATA_DIR`), PIDs in `.verify/run/*.pid`, logs in
`.verify/run/*.log`. `BASE` answers only with
`-H 'Host: fmcp-verify.example.com'` (Host guard) and the instance only
accepts loopback connections.

## Doctor

```bash
bash .verify/lib/doctor.sh         # feature-map instance
.verify/helpers/doctor.sh          # redirect-policy instance (reads .verify/run/)
```

Both are read-only and run before the first drive and after any failed
drive. The feature-map doctor checks the recorded pid is alive *and* is
our fmcp (`/proc/<pid>/cmdline`), that `ss -ltnp` shows that pid owning
the port, that `/health` is ok and that `/api/me` without a cookie is
401. The redirect-policy doctor additionally proves the port is owned
by the guarded FMCP router: the Host guard rejects a foreign host (403)
and accepts ours (401 unauthenticated on `/api/catalog`).

## Drive

Feature map (drives and the features they prove):

| Feature | Drive | Command |
|---|---|---|
| [servers](features/servers.md) | `.verify/drive/servers.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… ECHO_BIN=… bun .verify/drive/servers.mjs` |
| [servers geometry](features/servers.md) | `.verify/drive/servers-geometry.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/servers-geometry.mjs` |
| [virtual-mcp](features/virtual-mcp.md) | `.verify/drive/virtual-mcp.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… ECHO_BIN=… bun .verify/drive/virtual-mcp.mjs` |
| [virtual-mcp geometry](features/virtual-mcp.md) | `.verify/drive/virtual-mcp-geometry.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… ECHO_BIN=… bun .verify/drive/virtual-mcp-geometry.mjs` |
| [virtual-keys](features/virtual-keys.md) | `.verify/drive/keys-and-mcp.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/keys-and-mcp.mjs` |
| [virtual-keys geometry](features/virtual-keys.md) | `.verify/drive/virtual-keys-geometry.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/virtual-keys-geometry.mjs` |
| [dashboard](features/dashboard.md) | `.verify/drive/dashboard.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/dashboard.mjs` (bare install, before any seed) |
| [logs](features/logs.md) | `.verify/drive/logs.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/logs.mjs` (empty state: add `LOGS_EMPTY=1` and run before any seed) |
| [logs + dashboard geometry](features/logs.md) | `.verify/drive/logs-dashboard-geometry.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/logs-dashboard-geometry.mjs` (after the populated logs drive) |
| [mcp-inbound](features/mcp-inbound.md) | `.verify/drive/api.sh` | `bash .verify/drive/api.sh` |
| [cli-and-bridge](features/cli-and-bridge.md) | `.verify/drive/api.sh` | `bash .verify/drive/api.sh` |
| [admin-auth](features/admin-auth.md) | `.verify/drive/auth.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… bun .verify/drive/auth.mjs` (Google path: add `EXPECT_GOOGLE=1` and launch with the three Google keys) |
| [console defects](features/servers.md) | `.verify/drive/console-defects.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… ECHO_BIN=… bun .verify/drive/console-defects.mjs` (runs last in `smoke.sh`, after the page drives seed their rows) |
| [console round 2](features/servers.md) | `.verify/drive/console-round2.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… ECHO_BIN=… bun .verify/drive/console-round2.mjs` (a 50-tool Tools dialog and the vmcp picker with every server attached) |
| [multi-account](features/multi-account.md) | `.verify/drive/multi-account.mjs` | `VERIFY_CHROME=… VERIFY_PUPPETEER=… BASE=… ECHO_BIN=… bun .verify/drive/multi-account.mjs` (last in `smoke.sh`: two accounts on one server, per-account grants/rules/VMCP/logs at 1440×900 and 390×844) |

`smoke.sh` exports `VERIFY_CHROME`, `VERIFY_PUPPETEER`, `BASE` and
`ECHO_BIN` itself; `common.sh` discovers Chrome and puppeteer-core
(see Helpers).

The redirect-policy smoke (`.verify/helpers/smoke.sh`) rides the same
admin API, authenticated with the session cookie from `POST /api/login`;
its reference sequence:

```bash
# login (stores fmcp_session cookie)
curl -H 'Host: fmcp-verify.example.com' -c jar.txt -d '{"email":"verify-admin@fmcp.test","password":"verify-pass-horse"}' "$BASE/api/login"
# read catalog + servers (fresh install: catalog has canva, servers is empty)
curl -H 'Host: ...' -b jar.txt "$BASE/api/catalog"
# create the mock-pointed oauth2_code server the drive authorizes
curl -H 'Host: ...' -b jar.txt -d '{"slug":"canva-mock","transport":"streamable_http","url":"'"$MOCK"'/mcp","auth_mode":"oauth2_code","enabled":true}' "$BASE/api/mcp-servers"
# begin the OAuth flow; the provider refuses the public callback, so the
# authorize_url MUST carry redirect_uri=http://127.0.0.1/api/oauth/callback
curl -H 'Host: ...' -b jar.txt -X POST "$BASE/api/mcp-servers/$ID/oauth/authorize"
# consent (browser stand-in): follow the returned authorize_url; the mock
# 302s to the loopback callback with code+state
# paste completion (the dialog's POST /api/oauth/complete)
curl -H 'Host: ...' -b jar.txt -d '{"url":"http://127.0.0.1/api/oauth/callback?code=mock-code-1&state=<STATE>"}' "$BASE/api/oauth/complete"
```

Selectors are stable handles only: `data-testid` attributes from the UI
source, accessible roles for Radix menus/dialogs, route paths, and MCP
protocol methods. No coordinates, no tab order.

## Evidence

Every drive writes to `.verify/evidence/` (git-ignored, kept forever):

- `servers/*.png`, `keys/*.png`, `virtual-mcp/*.png`, `logs/*.png`,
  `dashboard/*.png`, `logs-dashboard/*.png`, `multi-account/*.png`,
  `auth/*.png` —
  screenshots of the action and the resulting state (form filled,
  confirm dialog, post-action page).
- `smoke-<UTC timestamp>/` per feature-map smoke run: `serve.out`,
  `serve.err` (server log from the run) and `run.txt` (date, commit,
  exit status).
- Redirect-policy smoke: `login.json`, `me.json`, `catalog.json`,
  `servers.json`, `server-create.json`, `authorize.json`,
  `consent.headers`, `consent.txt`, `complete.json`,
  `servers-after.json`, `vk-create.json`, `vk-list.json`, `smoke.log`.

Proofs are taken on the real user path, never through test-only
endpoints: the UI drives click real controls; the API drive uses the
same routes the SPA calls. Side effects invisible in a screenshot
(the API key value cleared, grants enforced on the wire) are asserted
over the API or the MCP endpoint in the same drive. The feature-map
upstream is a real MCP server (the in-repo echo fixture binary) spoken
to over real STDIO; the redirect-policy drive's provider is mocked, and
its request log (`.verify/run/mock.log`) proves the token exchange
carried the SAME loopback `redirect_uri` as authorize (RFC 6749) while
the servers list proves the supervisor actually connected (tools
discovered) after completion.

After cleanup, evidence must still exist:
`ls .verify/evidence/smoke-*/run.txt`.

## Cleanup

`bash .verify/lib/cleanup.sh` / `.verify/helpers/cleanup.sh` — each is
also run by its smoke's trap on every exit path (success or failure).
Both stop only the pids they started (never by process name), remove
the instance's data dir and scratch logs, and never touch
`.verify/evidence/` — proofs must outlive teardown.

## Helpers

- `lib/common.sh` — paths, fixture credentials, binary and scratch
  locations; resolves Chrome for Testing from `~/.omp/puppeteer/chrome/`
  (override `VERIFY_CHROME`) and puppeteer-core from the global bun
  install (override `VERIFY_PUPPETEER`).
- `lib/launch.sh` / `lib/doctor.sh` / `lib/cleanup.sh` — the
  feature-map instance lifecycle above.
- `lib/api.sh` — `login`, `api <METHOD> <path> [body]` (curl + cookie
  jar), `api_status`.
- `lib/mcp_rpc.mjs` — one-shot MCP Streamable-HTTP client:
  `node lib/mcp_rpc.mjs <base> <token> list|call <name> [argsJson]`.
- `lib/browser.mjs` — puppeteer plumbing (launch, error collection,
  `clickTestId` that waits for the element to be the actual hit target,
  Radix `selectOption`, `login`).
- `lib/smoke.sh` — the orchestrated feature-map run: launch → doctor →
  seed → drives → evidence → cleanup.
- `helpers/launch.sh` / `helpers/doctor.sh` / `helpers/cleanup.sh` —
  the redirect-policy instance lifecycle above (fixed ports, mock
  provider, Host-guarded origin).
- `helpers/mock_oauth_provider.py` — Canva-shaped IdP: discovery, DCR,
  authorize (loopback-only, 400 on public, 500 on unregistered
  loopback), token, minimal MCP upstream (initialize/tools-list).
- `helpers/smoke.sh` — the orchestrated redirect-policy run: login →
  catalog → server → OAuth loopback flow → completion → connected →
  virtual key.

## Mutation proof

A harness that never fails is a rubber stamp. Record:

### Current record (valid for the harness as of 2026-12-26)

- Date: 2026-12-26 (local date of the run; `%cs` compares against it).
  Re-proven because the 2026-12-25 record was expired: `.verify/` was
  committed again on 2026-12-26 (`d9dab67`, `bc79034`) after it.
- Feature: Servers, a 50-tool Tools dialog at 390×844, driven by the
  stage's new last drive `drive/console-round2.mjs`. It also drives the
  Virtual MCP picker and tool-group expansion; three mutations were run
  against it, one per behavior.
- Command: `bash .verify/lib/smoke.sh` (the feature-map stage of
  `bash scripts/verify.sh`; the same mutations fail there, and the run
  that fails rebuilds `ui/dist` + the binary first).

Mutation 1 — `ui/src/pages/views/virtual-mcp/ToolGroup.tsx`, expanded
branch reverted to the pre-fix cap
(`const shown = expanded ? visible.slice(0, 8) : …`):

```
virtual mcp: removed "Wide Tools" and re-attached it; picker back to its placeholder, disabled
console-round2: DRIVE FAILED: expanded group must show all 50 tools, got 8: {"checkboxes":8,"rows":9,"overflowY":"auto","scrollable":true,"toggle":"Show less"}
smoke: FAILED (drive 'console-round2' exited 1; see the output above)
```

Mutation 2 — `ui/src/pages/Servers.tsx`, `min-h-0` dropped from the
Tools dialog body (`className="flex min-h-0 flex-1 flex-col"` →
`className="flex flex-1 flex-col"`):

```
console-round2: DRIVE FAILED: the Tools panel must stay inside the viewport: {"panelH":640,"panelBottom":742,"panelInsideViewport":true,"listBottom":1763,"listBottomInsidePanel":false,"cols":1,…}
```

Mutation 3 — `ui/src/pages/views/virtual-mcp/VirtualMcpFormDialog.tsx`,
the picker's `value=""` back to `value={undefined}`:

```
console-round2: DRIVE FAILED: picker committed its pick (Wide Tools) instead of the placeholder: ""
```

After restoring all three files (`sha256sum` matches the originals),
`bash scripts/verify.sh` exits 0: `verify: all stages passed`, evidence
`smoke-20261226T092935Z` (`console-round2: drive ok`).

The 2026-12-25 record below is kept for its own mutations (the Logs row
height at 1440); it is no longer the current record.

### Earlier record (2026-12-25)

- Date: 2026-12-25 (local date of the run; `%cs` compares against it)
- Feature: Logs and Dashboard geometry, filters and the 390px layouts
  (`drive/logs-dashboard-geometry.mjs`). It runs last of the two page
  drives, after the populated `drive/logs.mjs`, in `.verify/lib/smoke.sh`.
- Command: `bash .verify/lib/smoke.sh` (the feature-map stage of
  `bash scripts/verify.sh`; the same mutation fails there)
- Mutation: `h-12` -> `h-11` on the desktop log row in
  `ui/src/pages/views/logs/LogsList.tsx` (the documented 48px row).
  Re-run on `3df12c4` after the pass's final commit (the earlier
  record was `eb2c5ae`).
- Result: exit 1, first failing drive and lines:

```
logs: drive ok
logs-dashboard-geometry: DRIVE FAILED: logs row: h 44 != 48 (box {"x":289,"y":253,"w":1118,"h":44})
doctor: ok (pid 1525150, http://127.0.0.1:44391)
smoke: evidence in .verify/evidence/smoke-20261225T172144Z
smoke: FAILED (drive 'logs-dashboard-geometry' exited 1; see the output above)
cleanup: instance stopped; evidence kept in .verify/evidence
```

After restoring the file (`sha256sum -c` OK), `bash .verify/lib/smoke.sh`
exits 0 (`smoke: ok`, evidence `smoke-20261225T172507Z`). Only the row
height was mutated; the 224px panel, 26px Copy and 65px mobile-row
assertions in the same drive were not individually mutated.

### Earlier records

- Date: 2026-12-25 — Virtual Keys page geometry, dialogs and 390px card
  (`drive/virtual-keys-geometry.mjs`), mutation `h-16` -> `h-14` on the
  key row in `ui/src/pages/views/virtual-keys/VirtualKeysList.tsx`:
  `virtual-keys-geometry: DRIVE FAILED: row: h 56 != 64`, exit 1
  (evidence `smoke-20261224T215511Z`); after restoring, `bash
  .verify/lib/smoke.sh` exited 0 (evidence `smoke-20261224T215311Z`) and
  `bash scripts/verify.sh` exited 0 the same day.
- Date: 2026-12-24 (local date of the run; `%cs` compares against it)
- Feature: Servers page geometry, Catalogs/Create dialogs, 390px cards
  (`drive/servers-geometry.mjs`). It runs before `drive/logs.mjs` in
  `.verify/lib/smoke.sh`, so the failing run stopped at
  servers-geometry; the Logs drive is proven green in the same day's
  passing run (`.verify/evidence/smoke-20261224T063533Z`, `logs: drive ok`).
- Command: `bash scripts/verify.sh`
- Mutation: `w-[240px]` -> `w-[300px]` on the `servers-search` input in
  `ui/src/pages/Servers.tsx` (the documented 240x36 search box).
- Result: exit 1, first failing stage and lines:

```
geometry: top bar 64px, count "3 of 3"
servers-geometry: DRIVE FAILED: search: w 300 != 240 (box {"x":873,"y":78,"w":300,"h":36})
doctor: ok (pid …, http://127.0.0.1:…)
smoke: evidence in .verify/evidence/smoke-20261224T055840Z
smoke: FAILED (drive 'servers-geometry' exited 1; see the output above)
cleanup: instance stopped; evidence kept in .verify/evidence

verify: FAILED in stage 'smoke-feature-map' (exit 1)
```

After restoring the file, `bash scripts/verify.sh` exits 0
("verify: all stages passed", same day).

- Date: 2026-12-23 (local date of the run; `%cs` compares against it)
- Feature: Servers page geometry, Catalogs/Create dialogs, 390px cards
  (`drive/servers-geometry.mjs`).
- Command: `bash scripts/verify.sh`
- Mutation: `w-[240px]` -> `w-[300px]` on the `servers-search` input in
  `ui/src/pages/Servers.tsx` (the documented 240x36 search box).
- Result: exit 1, first failing stage and lines:

```
=== verify stage: smoke-feature-map ===
geometry: top bar 64px, count "3 of 3"
servers-geometry: DRIVE FAILED: search: w 300 != 240 (box {"x":873,"y":78,"w":300,"h":36})
doctor: ok (pid …, http://127.0.0.1:…)
smoke: evidence in .verify/evidence/smoke-20261223T152205Z
smoke: FAILED (drive 'servers-geometry' exited 1; see the output above)
cleanup: instance stopped; evidence kept in .verify/evidence
verify: FAILED in stage 'smoke-feature-map' (exit 1)
```

After restoring the file, `bash scripts/verify.sh` exits 0
("verify: all stages passed", same day).

- Feature: admin auth — the reset pages must be reachable without a
  session (`drive/auth.mjs` step 0).
- Command: `bash scripts/verify.sh`
- Mutation: removed the reset-page exemption from
  `loginBounceUrl` in `ui/src/api/client.ts` (the pre-fix behavior that
  bounced unauthenticated reset visitors to login).
- Result: exit 1, first failing stage and lines:

```
=== verify stage: test ===
✖ never bounces from an unauthenticated reset-password page
...
verify: FAILED in stage 'test' (exit 1)
```

The smoke stage fails the same mutation independently (rebuilt UI +
binary, `bash .verify/lib/smoke.sh`):

```
auth: DRIVE FAILED: unauthenticated reset page bounced to /workspace/login (must stay on /workspace/reset-password)
smoke: FAILED (drive 'auth' exited 1; see the output above)
```

After restoring the file, `bash scripts/verify.sh` exits 0
("verify: all stages passed", same day).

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

- Date: 2026-12-20
- Feature broken: OAuth authorization redirect fallback (the
  redirect-policy smoke's drive: `authorize carries loopback redirect`).
- Breakage: reverted `authorize_target` in
  `crates/fmcp-mcp/src/auth.rs` to always return the deployment callback
  (pre-fix behavior).
- Command: `bash scripts/verify.sh`
- Failing output (first lines):

```
FAIL authorize redirect: https://mcp.canva.com/authorize?...
SMOKE FAILED (see .verify/evidence/smoke.log)
== verify: smoke (launch real binary, drive mapped features, capture evidence)
```

`scripts/verify.sh` exited non-zero naming the failing stage (smoke) and
the assertion (authorize redirect). Restored, `verify.sh` exits zero.

Record validity: re-run the proof after any commit that touches
`scripts/verify.sh` or `.verify/` — check with
`git log -1 --format=%cs -- scripts/verify.sh .verify/`.

## Known limits

- The UI drives run against the embedded UI, so the smoke stages
  rebuild `ui/dist` unconditionally (a stale dist once let a broken UI
  pass the drive).
- OAuth authorize against a real provider is not driven: it needs an
  external account and a browser round trip to the provider. The
  authorize URL construction is covered by the Rust route tests; the
  harness drives the local half only (dialog opens, copy/paste paths),
  plus the full flow against the Canva-shaped mock provider.
- Docker image build/run is not part of the smoke (minutes + network);
  `scripts/docker-smoke.sh` and `crates/fmcp/tests/docker.rs` cover it.
