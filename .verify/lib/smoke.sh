#!/usr/bin/env bash
# Harness smoke: launch a fresh real instance, doctor it, drive the mapped
# features, copy the run logs into the evidence directory, then clean up.
# Evidence survives; the instance does not.
#
# Invocation: bash .verify/lib/smoke.sh
set -euo pipefail
HERE="$(dirname "${BASH_SOURCE[0]}")"
source "$HERE/common.sh"

cleanup() {
  # Never leave an instance behind, even when a drive failed.
  bash "$HERE/cleanup.sh" || true
}
trap cleanup EXIT

# Keep the run logs as evidence: they name the port, the pid and any
# server-side errors from the drive, which the screenshots cannot show.
# Runs on the failure path too, so an early failure still leaves its log.
keep_evidence() {
  RUN_EVIDENCE="$EVIDENCE_DIR/smoke-$(date -u +%Y%m%dT%H%M%SZ)"
  mkdir -p "$RUN_EVIDENCE"
  cp "$LOG_DIR"/serve.* "$RUN_EVIDENCE"/ 2>/dev/null || true
  {
    echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "commit: $(git -C "$ROOT" rev-parse --short HEAD)"
    echo "status: $1"
  } > "$RUN_EVIDENCE/run.txt"
  echo "smoke: evidence in ${RUN_EVIDENCE#"$ROOT"/}"
}

# Every drive: doctor after a failure, then stop with its exit status.
# `set -e` is off for drives (their status is inspected), so the explicit
# exit is what makes a broken feature fail the stage.
drive() {
  local name="$1"
  shift
  local status=0
  "$@" || status=$?
  if [[ $status -ne 0 ]]; then
    bash "$HERE/doctor.sh" || true
    keep_evidence "$status"
    echo "smoke: FAILED (drive '$name' exited $status; see the output above)" >&2
    exit "$status"
  fi
}

cleanup # a previous run's instance must not linger
bash "$HERE/launch.sh"
bash "$HERE/doctor.sh"

# Auth screens first, on the bare install: they need no seeded upstream,
# and the login screen is the entry point every later drive goes through.
drive auth \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" \
  bun "$ROOT/.verify/drive/auth.mjs"
# Dashboard and the Logs empty state next, still on the bare install:
# their zero-value proofs (four 0 stat cards, `0 of 0` events) need the
# database before anything seeds a server, key or event row.
drive dashboard \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" \
  bun "$ROOT/.verify/drive/dashboard.mjs"
drive logs-empty \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" LOGS_EMPTY=1 \
  bun "$ROOT/.verify/drive/logs.mjs"

# Seed what the drives need beyond an empty install: an echo upstream
# and an api_key server (both through the real admin API).
source "$HERE/api.sh"
login
api POST /api/mcp-servers \
  "{\"slug\":\"echo\",\"name\":\"Echo\",\"transport\":\"stdio\",\"command\":\"$ROOT/target/debug/fmcp-test-echo-mcp\",\"enabled\":true,\"auth_mode\":\"none\"}" > /dev/null
api POST /api/mcp-servers \
  '{"slug":"disc-key","name":"Disc","transport":"streamable_http","url":"http://127.0.0.1:9/mcp","enabled":false,"auth_mode":"api_key","auth":{"api_key":{"location":"header","name":"X-Custom-Key","value":"sk-live"},"headers":{"X-Tenant":"t1"}}}' > /dev/null

# Virtual Keys first on the fresh instance: keys are revoked, never
# deleted, and api.sh creates + revokes its own key, so the empty-state
# proof needs the zero-key database before any other drive writes one.
drive virtual-keys \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" \
  bun "$ROOT/.verify/drive/keys-and-mcp.mjs"
drive api bash "$ROOT/.verify/drive/api.sh"
drive servers \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" ECHO_BIN="$ROOT/target/debug/fmcp-test-echo-mcp" \
  bun "$ROOT/.verify/drive/servers.mjs"
drive servers-geometry \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" \
  bun "$ROOT/.verify/drive/servers-geometry.mjs"
drive virtual-keys-geometry \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" \
  bun "$ROOT/.verify/drive/virtual-keys-geometry.mjs"
drive logs \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" \
  bun "$ROOT/.verify/drive/logs.mjs"
drive logs-dashboard-geometry \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" \
  bun "$ROOT/.verify/drive/logs-dashboard-geometry.mjs"
drive virtual-mcp \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" ECHO_BIN="$ROOT/target/debug/fmcp-test-echo-mcp" \
  bun "$ROOT/.verify/drive/virtual-mcp.mjs"
drive virtual-mcp-geometry \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" ECHO_BIN="$ROOT/target/debug/fmcp-test-echo-mcp" \
  bun "$ROOT/.verify/drive/virtual-mcp-geometry.mjs"
# Last: it reads the pages the drives above have filled (servers, vmcp rows,
# keys) and registers its own echo server, so it runs after they seed.
drive console-defects \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" ECHO_BIN="$ROOT/target/debug/fmcp-test-echo-mcp" \
  bun "$ROOT/.verify/drive/console-defects.mjs"
# Session lifecycle: a streamable MCP session's layer-2 tokens must
# disappear when the session closes (DELETE), proven through
# GET /api/debug/upstreams. Runs after the page drives, on its own
# server and key, before console-round2 so it does not disturb rows
# those drives count.
drive mcp-sessions \
  env BASE="$(cat "$SCRATCH/base")" ROOT="$ROOT" DATA_DIR="$DATA_DIR" \
  bun "$ROOT/.verify/drive/mcp-sessions.mjs"
# The second console pass: a 50-tool Tools dialog and the vmcp picker's
# state once every server is attached. It seeds its own servers, so it
# needs only the echo fixture, and it runs after console-defects so the
# "every server attached" loop sees a populated registry.
drive console-round2 \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" ECHO_BIN="$ROOT/target/debug/fmcp-test-echo-mcp" \
  bun "$ROOT/.verify/drive/console-round2.mjs"
# Multi-account end to end: seeds its own api_key stdio server with two
# accounts, creates an account-scoped VMCP and keys, and cleans them up.
# Last, so console-round2's all-servers-attach loop sees the single-account
# registry and the drive's extra rows cannot disturb earlier counts.
drive multi-account \
  env VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" ECHO_BIN="$ROOT/target/debug/fmcp-test-echo-mcp" \
  bun "$ROOT/.verify/drive/multi-account.mjs"

keep_evidence 0
echo "smoke: ok"
