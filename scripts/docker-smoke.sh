#!/bin/sh
# Docker smoke for managed STDIO runtimes (checklist item T9).
#
# Proves, against a real slim image built from this repo, through the
# real admin API:
#   1. Positive: a STDIO record with command `uvx` (managed download
#      enabled) resolves through the managed runtime (uv downloaded,
#      checksum-verified, root launchers normalized into `bin/`).
#      Asserted by polling the record view until command_status
#      becomes `managed`; a full MCP tool connect additionally needs
#      the `uvx <pkg>` child to speak MCP, which cargo tests cover
#      with the echo fixture — here command resolution + cache install
#      against the REAL upstream archive is the property under test.
#   2. Negative: with FMCP_STDIO_RUNTIMES_ENABLED=false and an empty
#      cache, the same record parks as
#      failed/upstream_config_error with no retry: asserted via the
#      view status + curated command_detail.
#   3. Node symlink shape: a STDIO record with command `npx` against
#      the REAL Node archive (which ships `bin/npm|npx|corepack` as
#      symlinks into `lib/node_modules/...`) must reach `managed`
#      AND stay `managed` after the container restarts on the warm
#      cache — the regression where fresh installs bricked on the
#      second connect because the trust gate refused the symlinked
#      launchers the archive ships.
#
# The admin is seeded with the image's own CLI (`fmcp admin create`)
# against the throwaway data volume, then the server boots on it.
#
# Usage: sh scripts/docker-smoke.sh [image-tag]
# Requires: docker, curl. Manual/CI-on-demand only — never a merge
# gate (needs network + minutes); CI gates are `cargo test` + coverage.
set -eu

TAG="${1:-fmcp:stdio-smoke}"
PORT="${SMOKE_PORT:-18080}"
BASE="http://127.0.0.1:$PORT"
DATA="$(mktemp -d)"
COOKIE_JAR="$DATA/cookies.txt"
trap 'docker rm -f fmcp-smoke >/dev/null 2>&1 || true; rm -rf "$DATA"' EXIT INT TERM

fail() {
  echo "FAIL: $*" >&2
  docker logs fmcp-smoke >&2 2>/dev/null || true
  exit 1
}

echo "== build $TAG =="
docker build -t "$TAG" .

# Seed the admin on the throwaway volume (entrypoint writes the
# default fmcp.toml on first boot; run as root so it also fixes the
# volume ownership, exactly like a real first deploy would).
# NOTE: smoke-password-123 below is a throwaway fixture for this
# local smoke container only (fresh volume, loopback port) - never
# a real credential; secret scanners: fixture, not a secret.
seed_admin() {
  printf 'smoke-password-123\n' | docker run --rm -i \
    -v "$DATA:/data" "$TAG" \
    /fmcp admin create --email smoke@example.com --password-stdin \
    --config /data/fmcp.toml >/dev/null 2>&1 \
    || fail "admin seed failed"
}

run_case() {
  docker rm -f fmcp-smoke >/dev/null 2>&1 || true
  docker run -d --name fmcp-smoke -p "$PORT:8080" \
    -v "$DATA:/data" "$@" "$TAG" >/dev/null
}

wait_health() {
  i=0
  while [ $i -lt 60 ]; do
    if curl -fsS "$BASE/health" >/dev/null 2>&1; then return 0; fi
    i=$((i + 1)); sleep 2
  done
  fail "/health never came up"
}

login() {
  curl -fsS -c "$COOKIE_JAR" -H 'content-type: application/json' \
    -d '{"email":"smoke@example.com","password":"smoke-password-123"}' \
    "$BASE/api/login" >/dev/null || fail "login failed"
}

create_stdio() {
  slug="$1"; cmd="$2"
  curl -fsS -b "$COOKIE_JAR" -H 'content-type: application/json' -X POST \
    -d "{\"slug\":\"$slug\",\"name\":\"Smoke\",\"transport\":\"stdio\",\"command\":\"$cmd\",\"args\":[\"--version\"],\"auth_mode\":\"none\",\"enabled\":true}" \
    "$BASE/api/mcp-servers" >/dev/null || fail "create $slug failed"
  curl -fsS -b "$COOKIE_JAR" "$BASE/api/mcp-servers" \
    | python3 -c "import json,sys; rows=json.load(sys.stdin); print([r['id'] for r in rows if r.get('slug')=='$slug'][0])"
}

create_stdio_uvx() { create_stdio "$1" uvx; }

# $1 = id, $2 = grep pattern expected in the view JSON, $3 = timeout s
wait_view_matches() {
  id="$1"; pattern="$2"; timeout_s="$3"
  waited=0
  while [ $waited -lt $timeout_s ]; do
    view="$(curl -fsS -b "$COOKIE_JAR" "$BASE/api/mcp-servers/$id")"
    case "$view" in
      *"$pattern"*) printf '%s\n' "$view"; return 0 ;;
    esac
    waited=$((waited + 5)); sleep 5
  done
  fail "view for $id never matched '$pattern' within ${timeout_s}s; last view: $view"
}

echo "== positive: managed downloads enabled =="
rm -rf "$DATA"; mkdir -p "$DATA"; COOKIE_JAR="$DATA/cookies.txt"
seed_admin
run_case
wait_health
login
ID="$(create_stdio_uvx smoke-pos)"
# First connect downloads uv (~10-30 MB): allow generous time. The
# view's non-fetching probe flips to `managed` once the digest-
# verified install lands; `connecting`/`reconnecting` meanwhile is
# the download in flight.
VIEW="$(wait_view_matches "$ID" '"command_status":"managed"' 600)"
printf 'positive ok: %s\n' "$(printf '%s' "$VIEW" | python3 -c "import json,sys; v=json.load(sys.stdin); print(v['status'], v.get('command_detail',''))")"
test -d "$DATA/runtimes" || fail "runtime cache dir not created under /data"

echo "== negative: downloads disabled, empty cache =="
rm -rf "$DATA"; mkdir -p "$DATA"; COOKIE_JAR="$DATA/cookies.txt"
seed_admin
run_case -e FMCP_STDIO_RUNTIMES_ENABLED=false
wait_health
login
ID="$(create_stdio_uvx smoke-neg)"
VIEW="$(wait_view_matches "$ID" 'upstream_config_error' 120)"
case "$VIEW" in
  *'"status":"failed"'*) ;;
  *) fail "negative case did not park as failed: $VIEW" ;;
esac
case "$VIEW" in
  *'downloads disabled'*) ;;
  *) fail "negative case lacks curated disabled detail: $VIEW" ;;
esac
# Parked means parked: still failed after a further 15 s, no retry loop.
sleep 15
VIEW="$(curl -fsS -b "$COOKIE_JAR" "$BASE/api/mcp-servers/$ID")"
case "$VIEW" in
  *'"status":"failed"'*) ;;
  *) fail "negative case left the parked state: $VIEW" ;;
esac
printf 'negative ok: parked as failed/upstream_config_error\n'

echo "== node symlink: npx first-connect + warm-cache restart =="
rm -rf "$DATA"; mkdir -p "$DATA"; COOKIE_JAR="$DATA/cookies.txt"
seed_admin
run_case
wait_health
login
ID="$(create_stdio smoke-npx npx)"
# Node is a large download (~30-150 MB by flavor): allow 900 s.
VIEW="$(wait_view_matches "$ID" '"command_status":"managed"' 900)"
printf 'node first connect ok: %s\n' "$(printf '%s' "$VIEW" | python3 -c "import json,sys; v=json.load(sys.stdin); print(v['status'], v.get('command_detail',''))")"
# Restart on the warm cache: the second boot must still report
# `managed` (the bricked-cache regression parked it Config here).
docker rm -f fmcp-smoke >/dev/null 2>&1 || true
run_case
wait_health
login
VIEW="$(wait_view_matches "$ID" '"command_status":"managed"' 300)"
case "$VIEW" in
  *upstream_config_error*) fail "npx parked on warm cache after restart (symlink brick regressed)" ;;
esac
printf 'node warm-cache restart ok: %s\n' "$(printf '%s' "$VIEW" | python3 -c "import json,sys; v=json.load(sys.stdin); print(v['status'], v.get('command_detail',''))")"

echo "SMOKE OK"
