#!/usr/bin/env bash
# Doctor: is the harness instance up, ours, and trusted? Read-only.
set -euo pipefail
cd "$(dirname "$0")/../.."

RUN_DIR=.verify/run
if [[ ! -f "$RUN_DIR/fmcp.pid" ]]; then
  echo "doctor: no harness instance recorded" >&2; exit 1
fi
PID=$(cat "$RUN_DIR/fmcp.pid")
kill -0 "$PID" 2>/dev/null || { echo "doctor: fmcp pid $PID is dead" >&2; exit 1; }
source "$RUN_DIR/env"
curl -fsS "$BASE/health" >/dev/null || { echo "doctor: /health failing" >&2; exit 1; }
# The Host guard must accept the public origin and reject a foreign one —
# proves we are talking to the guarded router, not any HTTP server. The
# guard skips /health, so probe an /api path: foreign Host → 403 (guard
# runs before auth), our origin without a session → 401.
CODE=$(curl -sS -o /dev/null -w '%{http_code}' -H 'Host: not-our-host.example.net' "$BASE/api/catalog" || true)
[[ $CODE == 403 ]] || { echo "doctor: foreign Host not rejected (got $CODE) — wrong instance on the port?" >&2; exit 1; }
CODE=$(curl -sS -o /dev/null -w '%{http_code}' -H 'Host: fmcp-verify.example.com' "$BASE/api/catalog" || true)
[[ $CODE == 401 ]] || { echo "doctor: guarded router not answering /api (got $CODE)" >&2; exit 1; }
echo "doctor: ok (fmcp pid $PID at $BASE)"
