#!/usr/bin/env bash
# Launch one real `fmcp serve` instance from an EMPTY data dir, wait until
# it is usable, and record its pid/address for doctor.sh and cleanup.sh.
#
# Invocation (from .verify/README.md): bash .verify/lib/launch.sh
# Ready = the startup banner "listening on <addr>" on stdout (the address
# contract tests rely on) AND GET /health answering {"status":"ok"}.
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

mkdir -p "$SCRATCH" "$LOG_DIR" "$EVIDENCE_DIR"
rm -rf "$DATA_DIR" "$LOG_DIR"/*
mkdir -p "$DATA_DIR"

[[ -x "$FMCP_BIN" ]] || fail "missing $FMCP_BIN (run: cargo build -p fmcp)"

CONFIG="$SCRATCH/fmcp.toml"
# Ephemeral port (0) so parallel checkouts never collide; the banner
# reports the real one. public_base_url gives OAuth-capable records a
# deployment origin.
cat > "$CONFIG" <<TOML
http_listen = "127.0.0.1:0"
data_dir = "$DATA_DIR"
TOML

FMCP_DATA_DIR="$DATA_DIR" \
FMCP_ADMIN_EMAIL="$FIXTURE_EMAIL" \
FMCP_ADMIN_PASSWORD="$FIXTURE_PASSWORD" \
  "$FMCP_BIN" serve --config "$CONFIG" \
  >"$LOG_DIR/serve.out" 2>"$LOG_DIR/serve.err" &
PID=$!
echo "$PID" > "$SCRATCH/serve.pid"

ADDR=""
for _ in $(seq 1 300); do
  ADDR="$(sed -n 's/^listening on //p' "$LOG_DIR/serve.out" | head -1)"
  [[ -n "$ADDR" ]] && break
  kill -0 "$PID" 2>/dev/null || { cat "$LOG_DIR/serve.err" >&2; fail "serve exited before listening"; }
  sleep 0.1
done
[[ -n "$ADDR" ]] || fail "serve printed no listening banner within 30s"
echo "$ADDR" > "$SCRATCH/addr"
BASE="http://$ADDR"
echo "$BASE" > "$SCRATCH/base"

for _ in $(seq 1 300); do
  if curl -fsS "$BASE/health" 2>/dev/null | grep -q '"status":"ok"'; then
    echo "launch: fmcp serve pid=$PID at $BASE (data dir $DATA_DIR)"
    exit 0
  fi
  kill -0 "$PID" 2>/dev/null || fail "serve died while waiting for /health"
  sleep 0.1
done
fail "GET /health never returned ok at $BASE"
