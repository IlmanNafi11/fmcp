#!/usr/bin/env bash
# Harness smoke: launch a fresh real instance, doctor it, seed the fixture,
# drive the mapped features, copy the run logs into the evidence
# directory, then clean up. Evidence survives; the instance does not.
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

cleanup # a previous run's instance must not linger
bash "$HERE/launch.sh"
bash "$HERE/doctor.sh"

# Seed what the drives need beyond an empty install: an echo upstream
# and an api_key server (both through the real admin API).
source "$HERE/api.sh"
login
api POST /api/mcp-servers \
  "{\"slug\":\"echo\",\"name\":\"Echo\",\"transport\":\"stdio\",\"command\":\"$ROOT/target/debug/fmcp-test-echo-mcp\",\"enabled\":true,\"auth_mode\":\"none\"}" > /dev/null
api POST /api/mcp-servers \
  '{"slug":"disc-key","name":"Disc","transport":"streamable_http","url":"http://127.0.0.1:9/mcp","enabled":false,"auth_mode":"api_key","auth":{"api_key":{"location":"header","name":"X-Custom-Key","value":"sk-live"},"headers":{"X-Tenant":"t1"}}}' > /dev/null

STATUS=0
bash "$ROOT/.verify/drive/api.sh" || STATUS=$?
if [[ $STATUS -eq 0 ]]; then
  VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" ECHO_BIN="$ROOT/target/debug/fmcp-test-echo-mcp" \
    bun "$ROOT/.verify/drive/servers.mjs" || STATUS=$?
else
  bash "$HERE/doctor.sh" || true
fi
if [[ $STATUS -eq 0 ]]; then
  VERIFY_CHROME="$CHROME_BIN" VERIFY_PUPPETEER="$PUPPETEER_CORE" \
  BASE="$(cat "$SCRATCH/base")" \
    bun "$ROOT/.verify/drive/keys-and-mcp.mjs" || STATUS=$?
else
  bash "$HERE/doctor.sh" || true
fi

# Keep the run logs as evidence: they name the port, the pid and any
# server-side errors from the drive, which the screenshots cannot show.
RUN_EVIDENCE="$EVIDENCE_DIR/smoke-$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p "$RUN_EVIDENCE"
cp "$LOG_DIR"/serve.* "$RUN_EVIDENCE"/ 2>/dev/null || true
{
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "commit: $(git -C "$ROOT" rev-parse --short HEAD)"
  echo "status: $STATUS"
} > "$RUN_EVIDENCE/run.txt"
echo "smoke: evidence in ${RUN_EVIDENCE#"$ROOT"/}"

if [[ $STATUS -ne 0 ]]; then
  echo "smoke: FAILED (a drive exited $STATUS; see the output above)" >&2
  exit "$STATUS"
fi
echo "smoke: ok"
