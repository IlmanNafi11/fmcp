#!/usr/bin/env bash
# Launch one FMCP instance for verification. Prints BASE and MOCK URLs on
# stdout; writes PID files into .verify/run/. Idempotent guard: refuses to
# start when a previous harness instance is still recorded.
set -euo pipefail
cd "$(dirname "$0")/../.."

RUN_DIR=.verify/run
EVIDENCE_DIR=.verify/evidence
mkdir -p "$RUN_DIR" "$EVIDENCE_DIR"

if [[ -f "$RUN_DIR/fmcp.pid" ]] && kill -0 "$(cat "$RUN_DIR/fmcp.pid")" 2>/dev/null; then
  echo "verify instance already running (pid $(cat "$RUN_DIR/fmcp.pid")); run .verify/helpers/cleanup.sh first" >&2
  exit 1
fi

BASE_PORT=${FMCP_VERIFY_PORT:-18790}
MOCK_PORT=${FMCP_VERIFY_MOCK_PORT:-18791}
BASE="http://127.0.0.1:${BASE_PORT}"
MOCK="http://127.0.0.1:${MOCK_PORT}"
# Non-loopback public origin: exercises the redirect probe (a loopback
# public_base_url short-circuits it). The Host guard accepts this host
# because it is the public_base_url host.
PUB_ORIGIN="http://fmcp-verify.example.com"
DATA_DIR="$(mktemp -d "${TMPDIR:-/tmp}/fmcp-verify.XXXXXX")"

for port in "$BASE_PORT" "$MOCK_PORT"; do
  if lsof -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1; then
    echo "port $port already in use; refusing to double-drive" >&2
    exit 1
  fi
done

# FMCP_COOKIE_SECURE=false: curl (the harness's browser stand-in) refuses
# to store Secure cookies over plain HTTP. The real UI over TLS keeps the
# flag on; this only affects harness drives.
cat > "$DATA_DIR/fmcp.toml" <<EOF
http_listen = "127.0.0.1:${BASE_PORT}"
data_dir = "$DATA_DIR"
public_base_url = "$PUB_ORIGIN"
cookie_secure = false
EOF

# Binary with the embedded UI; fast no-op when already built.
mise exec -- cargo build -q -p fmcp --features embed-ui
BIN=target/debug/fmcp

# Mock OAuth provider (Canva-shaped: refuses non-loopback redirects).
python3 .verify/helpers/mock_oauth_provider.py "$MOCK_PORT" "$RUN_DIR/mock.log" \
  > /dev/null 2>&1 &
echo $! > "$RUN_DIR/mock.pid"

"$BIN" serve --config "$DATA_DIR/fmcp.toml" \
  > "$RUN_DIR/fmcp.log" 2>&1 &
echo $! > "$RUN_DIR/fmcp.pid"

# Ready = the actual bound address is printed AND /health answers.
for _ in $(seq 1 60); do
  if curl -fsS "$BASE/health" >/dev/null 2>&1; then break; fi
  if ! kill -0 "$(cat "$RUN_DIR/fmcp.pid")" 2>/dev/null; then
    echo "fmcp exited during startup:" >&2; tail -20 "$RUN_DIR/fmcp.log" >&2
    .verify/helpers/cleanup.sh; exit 1
  fi
  sleep 0.5
done
curl -fsS "$BASE/health" >/dev/null || { echo "fmcp not healthy" >&2; .verify/helpers/cleanup.sh; exit 1; }

# Admin account in the same temp data dir. `fmcp admin` loads ./fmcp.toml
# then FMCP_* env overrides, and the harness cwd is the repo (no fmcp.toml
# there), so point data_dir at the instance dir via env.
FMCP_DATA_DIR="$DATA_DIR" "$BIN" admin create \
  --email verify-admin@fmcp.test --password-stdin <<< 'verify-pass-horse' \
  >> "$RUN_DIR/fmcp.log" 2>&1

cat > "$RUN_DIR/env" <<EOF
BASE=$BASE
MOCK=$MOCK
PUB_ORIGIN=$PUB_ORIGIN
DATA_DIR=$DATA_DIR
EOF

echo "$BASE"
echo "$MOCK"
