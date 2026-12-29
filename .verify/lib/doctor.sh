#!/usr/bin/env bash
# Read-only check: is this instance worth driving?
#   - the recorded pid is alive and is OUR fmcp (cmdline names the binary)
#   - the port in the recorded address is owned by that pid
#   - GET /health answers ok, /api/me without a cookie answers 401
# Exit 0 = healthy; non-zero names the failed check. Never mutates state.
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

[[ -f "$SCRATCH/serve.pid" && -f "$SCRATCH/addr" ]] || fail "doctor: no launched instance (run launch.sh first)"
PID="$(cat "$SCRATCH/serve.pid")"
ADDR="$(cat "$SCRATCH/addr")"
BASE="http://$ADDR"

kill -0 "$PID" 2>/dev/null || fail "doctor: pid $PID is not running"
grep -q "fmcp" "/proc/$PID/cmdline" 2>/dev/null || fail "doctor: pid $PID is not our fmcp process"

# Port ownership: ss must list the pid as the listener on ADDR's port.
PORT="${ADDR##*:}"
if command -v ss >/dev/null 2>&1; then
  ss -ltnp 2>/dev/null | grep -E "[:.]$PORT\b" | grep -q "pid=$PID," \
    || fail "doctor: port $PORT is not owned by pid $PID"
fi

curl -fsS "$BASE/health" 2>/dev/null | grep -q '"status":"ok"' \
  || fail "doctor: GET /health not ok"
CODE="$(curl -s -o /dev/null -w '%{http_code}' "$BASE/api/me")"
[[ "$CODE" == "401" ]] || fail "doctor: /api/me without a cookie returned $CODE, expected 401"

echo "doctor: ok (pid $PID, $BASE)"
