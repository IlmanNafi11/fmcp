# FMCP verification harness

Drives the real `fmcp` binary — the shipped single-binary admin gateway —
through the admin API surface the UI calls, against a mock OAuth provider
shaped like Canva (refuses every non-loopback redirect at authorize). One
entry point: `scripts/verify.sh`. The harness directory is `.verify/`.

## Launch

```bash
.verify/helpers/launch.sh          # stdout: line 1 = BASE, line 2 = MOCK
```

- Builds `target/debug/fmcp` with `--features embed-ui` (no-op when warm),
  starts a **mock OAuth provider** (`.verify/helpers/mock_oauth_provider.py`,
  port 18791) and one `fmcp serve` instance (port 18790, overridable via
  `FMCP_VERIFY_PORT` / `FMCP_VERIFY_MOCK_PORT`).
- Instance config: temp data dir (fresh DB + migrations + catalog seed on
  every launch — `seed_catalog` runs in boot), `public_base_url =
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
.verify/helpers/doctor.sh          # reads .verify/run/; no args
```

Read-only, runs before the first drive and after any failed drive: process
alive, `/health` OK, the Host guard rejects a foreign host (403) and
accepts ours (401 unauthenticated on `/api/catalog`) — proving the port is
owned by the guarded FMCP router, not any HTTP server.

## Drive

All drives ride the same admin API the React UI calls (`ui/src/api/*`),
authenticated with the session cookie from `POST /api/login`. The smoke
(`.verify/helpers/smoke.sh`) is the reference sequence:

```bash
# login (stores fmcp_session cookie)
curl -H 'Host: fmcp-verify.example.com' -c jar.txt -d '{"email":"verify-admin@fmcp.test","password":"verify-pass-horse"}' "$BASE/api/login"
# read catalog + servers (canva row seeded by boot)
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

Stable handles are the route paths and `data-testid` ids of the UI
(`servers-authorize-paste-url`, `virtual-key-create-name`, …); no
coordinates, no tab order. UI-level drives: `cd ui && npm run
test:components` (bun + happy-dom) drives the React components with the
same testids.

## Evidence

Captured by the smoke into `.verify/evidence/` (gitignored: it contains
throwaway instance tokens):

- `login.json`, `me.json` — auth + identity (`/api/me` echoes the email).
- `catalog.json`, `servers.json`, `server-create.json` — seeded catalog
  and the record the drive created.
- `authorize.json` — the provider authorize URL (asserted to carry the
  loopback redirect).
- `consent.headers`, `consent.txt` — provider 302 with code+state.
- `complete.json` — completion response.
- `servers-after.json` — the row the drive flipped to `connected`.
- `vk-create.json`, `vk-list.json` — virtual key created (token) and
  listed.
- `smoke.log` — PASS/FAIL lines per assertion.

Side effects are verified, not just final screens: the mock provider's
request log (`.verify/run/mock.log`, transcribed assertions) proves the
token exchange carried the SAME loopback `redirect_uri` as authorize
(RFC 6749), and the servers list proves the supervisor actually connected
(tools discovered) after completion.

## Cleanup

```bash
.verify/helpers/cleanup.sh
```

Kills only the PIDs recorded in `.verify/run/*.pid` (never by name), waits
for graceful stop, deletes the temp data dir and the run scratch. Evidence
in `.verify/evidence/` survives — proofs must outlive teardown.

## Helpers

| Script | Invocation | Purpose |
|---|---|---|
| `launch.sh` | `.verify/helpers/launch.sh` | Build + start mock + instance + admin; prints BASE, MOCK |
| `doctor.sh` | `.verify/helpers/doctor.sh` | Read-only instance sanity (see above) |
| `smoke.sh` | `bash .verify/helpers/smoke.sh` | Full drive: login → catalog → server → OAuth loopback flow → completion → connected → virtual key |
| `cleanup.sh` | `.verify/helpers/cleanup.sh` | Teardown by recorded PID; removes scratch, keeps evidence |
| `mock_oauth_provider.py` | `python3 … <port> <log-path>` | Canva-shaped IdP: discovery, DCR, authorize (loopback-only, 400 on public, 500 on unregistered loopback), token, minimal MCP upstream (initialize/tools-list) |

## Mutation proof (harness can fail)

- Date: 2026-12-20
- Feature broken: OAuth authorization redirect fallback (the smoke stage's
  drive: `authorize carries loopback redirect`).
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
