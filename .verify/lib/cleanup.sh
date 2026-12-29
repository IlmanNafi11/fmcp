#!/usr/bin/env bash
# Tear down the instance launched by launch.sh: SIGTERM (the graceful
# path), wait bounded, SIGKILL the exact pid if it lingers. Never kills by
# process name. Removes the instance data dir and scratch logs; NEVER the
# evidence directory.
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

if [[ -f "$SCRATCH/serve.pid" ]]; then
  PID="$(cat "$SCRATCH/serve.pid")"
  if kill -0 "$PID" 2>/dev/null; then
    kill -TERM "$PID" 2>/dev/null || true
    for _ in $(seq 1 100); do
      kill -0 "$PID" 2>/dev/null || break
      sleep 0.1
    done
    if kill -0 "$PID" 2>/dev/null; then
      kill -KILL "$PID" 2>/dev/null || true
      echo "cleanup: pid $PID did not stop on SIGTERM; killed"
    fi
  fi
  rm -f "$SCRATCH/serve.pid" "$SCRATCH/addr" "$SCRATCH/base"
fi
rm -rf "$DATA_DIR" "$LOG_DIR" "$SCRATCH"/*.txt "$SCRATCH"/*.json 2>/dev/null || true
[[ -d "$EVIDENCE_DIR" ]] || { echo "cleanup: evidence dir missing" >&2; exit 1; }
echo "cleanup: instance stopped; evidence kept in .verify/evidence"
