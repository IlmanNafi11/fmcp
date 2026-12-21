#!/usr/bin/env bash
# Small curl wrapper around the admin REST API, using the cookie jar the
# drive scripts share ($SCRATCH/cookies.txt).
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

BASE="$(cat "$SCRATCH/base")"
JAR="$SCRATCH/cookies.txt"

login() {
  curl -fsS -c "$JAR" -H 'content-type: application/json' \
    -d "{\"email\":\"$FIXTURE_EMAIL\",\"password\":\"$FIXTURE_PASSWORD\"}" \
    "$BASE/api/login" > /dev/null
}

# api <METHOD> <path> [json-body] -> body on stdout, fails on non-2xx.
api() {
  local method="$1" path="$2" body="${3:-}"
  local args=(-fsS -b "$JAR" -X "$method" "$BASE$path")
  [[ -n "$body" ]] && args+=(-H 'content-type: application/json' -d "$body")
  curl "${args[@]}"
}

# api_status <METHOD> <path> [json-body] -> HTTP status only.
api_status() {
  local method="$1" path="$2" body="${3:-}"
  local args=(-s -o /dev/null -w '%{http_code}' -b "$JAR" -X "$method" "$BASE$path")
  [[ -n "$body" ]] && args+=(-H 'content-type: application/json' -d "$body")
  curl "${args[@]}"
}
