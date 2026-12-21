#!/usr/bin/env bash
# Tear down exactly what launch.sh started. Never kills by name; reads
# the PID files it wrote. Evidence in .verify/evidence/ is NOT touched.
set -uo pipefail
cd "$(dirname "$0")/../.."

RUN_DIR=.verify/run
for f in fmcp.pid mock.pid; do
  if [[ -f "$RUN_DIR/$f" ]]; then
    PID=$(cat "$RUN_DIR/$f")
    kill "$PID" 2>/dev/null || true
    # Wait briefly for a graceful stop, then escalate.
    for _ in $(seq 1 20); do
      kill -0 "$PID" 2>/dev/null || break
      sleep 0.25
    done
    kill -9 "$PID" 2>/dev/null || true
    rm -f "$RUN_DIR/$f"
  fi
done
if [[ -f "$RUN_DIR/env" ]] && grep -q '^DATA_DIR=' "$RUN_DIR/env"; then
  # shellcheck disable=SC1091
  source "$RUN_DIR/env"
  rm -rf "${DATA_DIR:?}"   # scratch instance state, never evidence
  rm -f "$RUN_DIR/env" "$RUN_DIR/cookies.txt" "$RUN_DIR/fmcp.log" "$RUN_DIR/mock.log"
fi
exit 0
