#!/usr/bin/env bash
# Smoke: launch, drive the mapped features through the real user surface
# (the admin API the UI calls), capture evidence, tear down. Exit 0 only
# when every drive passed. Evidence lands in .verify/evidence/ and
# SURVIVES this teardown.
set -uo pipefail
cd "$(dirname "$0")/../.."

EVIDENCE=.verify/evidence
mkdir -p "$EVIDENCE"
FAIL=""

OUT=$(.verify/helpers/launch.sh) || { echo "launch failed" >&2; exit 1; }
BASE=$(echo "$OUT" | sed -n 1p)
MOCK=$(echo "$OUT" | sed -n 2p)
source .verify/run/env

# The instance binds loopback only; every request targets BASE with an
# explicit Host header (the public origin, allowlisted by the guard).
JAR="$PWD/.verify/run/cookies.txt"
# Shell function, not a string: avoids word-splitting on the -H value.
PORT=18790
req() {
  # --max-time: a stalled provider surfaces as a failed drive, not a hang.
  curl -fsS --max-time 20 --resolve "fmcp-verify.example.com:${PORT}:127.0.0.1" \
    -b "$JAR" -c "$JAR" -H 'Host: fmcp-verify.example.com' "$@"
}

pass() { echo "PASS $1" | tee -a "$EVIDENCE/smoke.log"; }
fail() { echo "FAIL $1: $2" | tee -a "$EVIDENCE/smoke.log"; FAIL=1; }

cleanup() { .verify/helpers/cleanup.sh; }
trap cleanup EXIT

# Doctor first.
.verify/helpers/doctor.sh "$BASE" || { echo "doctor failed"; exit 1; }

# --- Feature: admin login -------------------------------------------------
CODE=$(req -o "$EVIDENCE/login.json" -w '%{http_code}' -X POST "$BASE/api/login" \
  -H 'Content-Type: application/json' \
  -d '{"email":"verify-admin@fmcp.test","password":"verify-pass-horse"}')
[[ $CODE == 200 ]] && pass login || fail login "status $CODE"
req "$BASE/api/me" -o "$EVIDENCE/me.json" || fail "api/me" "unauthenticated me"
grep -q verify-admin@fmcp.test "$EVIDENCE/me.json" \
  && pass "api/me identity" || fail "api/me identity" "$(cat "$EVIDENCE/me.json")"

# --- Feature: server catalog + registration -------------------------------
req "$BASE/api/catalog" -o "$EVIDENCE/catalog.json"
grep -q '"canva"' "$EVIDENCE/catalog.json" \
  && pass "catalog offers canva" || fail "catalog offers canva" "no canva entry"
# No boot seeding (docs/architecture plan U4, ADR: the catalog is a picker,
# not a default): a fresh data dir registers zero servers, and `canva`
# exists only as a catalog entry until an operator adds it.
req "$BASE/api/mcp-servers" -o "$EVIDENCE/servers.json"
if grep -q '"slug":"canva"' "$EVIDENCE/servers.json"; then
  fail "no boot seeding" "canva appeared in a fresh install: $(head -c 200 "$EVIDENCE/servers.json")"
fi
pass "fresh install has no servers"

# The catalog entry points at the real mcp.canva.com; the harness must not
# touch the real network. Same user path, mock boundary: add the entry from
# the catalog and point it at the mock provider, then enable it.
CREATE_BODY=$(printf '{"slug":"canva-mock","name":"Canva (mock)","transport":"streamable_http","url":"%s/mcp","args":[],"auth_mode":"oauth2_code","enabled":true}' "$MOCK")
CODE=$(req -o "$EVIDENCE/server-create.json" -w '%{http_code}' -X POST \
  "$BASE/api/mcp-servers" -H 'Content-Type: application/json' -d "$CREATE_BODY")
[[ $CODE == 200 || $CODE == 201 ]] \
  && pass "verify server created" || fail "verify server created" "status $CODE $(head -c 200 "$EVIDENCE/server-create.json")"
CANVA_ID=$(python3 -c "import json;print(json.load(open('$EVIDENCE/server-create.json'))['id'])")

# --- Feature: OAuth authorization with redirect-policy fallback -----------
# The provider refuses non-loopback redirects (Canva shape), and the
# deployment callback is the non-loopback public origin, so authorize MUST
# fall back to the loopback redirect and persist the fresh client.
req -X POST "$BASE/api/mcp-servers/$CANVA_ID/oauth/authorize" \
  -o "$EVIDENCE/authorize.json"
AUTH_URL=$(python3 -c "import json;print(json.load(open('$EVIDENCE/authorize.json')).get('authorize_url',''))")
[[ $AUTH_URL == *"redirect_uri=http%3A%2F%2F127.0.0.1%2Fapi%2Foauth%2Fcallback"* ]] \
  && pass "authorize carries loopback redirect" || fail "authorize redirect" "$AUTH_URL"

# Open the consent URL the way the browser would: the provider 302s back
# to the loopback redirect with code+state.
CODE=$(req -o "$EVIDENCE/consent.txt" -D "$EVIDENCE/consent.headers" -w '%{http_code}' "$AUTH_URL")
[[ $CODE == 302 ]] && pass "provider consent reached" || fail "consent" "status $CODE headers $(head -c 200 "$EVIDENCE/consent.headers")"
STATE=$(python3 -c "from urllib.parse import urlparse,parse_qs;print(parse_qs(urlparse('$AUTH_URL').query)['state'][0])")
PASTE_URL="http://127.0.0.1/api/oauth/callback?code=mock-code-1&state=$STATE"
# Completion through the paste path (the same one the dialog uses).
CODE=$(req -o "$EVIDENCE/complete.json" -w '%{http_code}' -X POST "$BASE/api/oauth/complete" \
  -H 'Content-Type: application/json' -d "{\"url\":\"$PASTE_URL\"}")
[[ $CODE == 200 ]] && grep -q '"complete"' "$EVIDENCE/complete.json" \
  && pass "paste completion" || fail "paste completion" "status $CODE body $(cat "$EVIDENCE/complete.json")"

# Side effect: the provider actually saw the code exchange carrying the
# SAME loopback redirect_uri (RFC 6749: must match authorize exactly).
grep -q "grant=authorization_code redirect_uri=http://127.0.0.1/api/oauth/callback" .verify/run/mock.log \
  && pass "token exchange used loopback redirect" || fail "token exchange" "$(tail -3 .verify/run/mock.log)"
# Side effect: credentials persisted and the supervisor reconnects. The
# connect races the HTTP response (status passes connecting → connected),
# so poll the row briefly like the UI does.
CONNECTED=""
for _ in $(seq 1 20); do
  req "$BASE/api/mcp-servers" -o "$EVIDENCE/servers-after.json" || true
  ST=$(python3 - "$EVIDENCE/servers-after.json" <<'EOF'
import json, sys
try:
    servers = json.load(open(sys.argv[1]))
    canva = next(s for s in servers if s["slug"] == "canva-mock")
    print(canva["status"]["status"] if canva.get("status") else None)
except Exception as e:
    print("read-error", e)
EOF
)
  echo "canva status: $ST" >> "$EVIDENCE/smoke.log"
  if [[ $ST == connected ]]; then CONNECTED=1; break; fi
  sleep 0.5
done
if [[ -n $CONNECTED ]]; then
  pass "canva connected"
else
  # The reconnecting row carries last_error; surface it for triage.
  DETAIL=$(python3 - "$EVIDENCE/servers-after.json" <<'EOF'
import json, sys
try:
    servers = json.load(open(sys.argv[1]))
    canva = next(s for s in servers if s["slug"] == "canva-mock")
    print(json.dumps(canva.get("status")))
except Exception as e:
    print("read-error", e)
EOF
)
  fail "canva connected" "$DETAIL"
fi

# --- Feature: virtual keys --------------------------------------------------
req -H 'Content-Type: application/json' \
  -d "{\"name\":\"verify-key\",\"expiry_preset\":\"never\",\"grants\":[{\"target_kind\":\"server\",\"target_id\":\"$CANVA_ID\",\"mode\":\"all\"}]}" \
  -X POST "$BASE/api/virtual-keys" \
  | python3 -c 'import json,sys;d=json.load(sys.stdin);d["token"]=d["token"][:4]+"REDACTED";json.dump(d,open(sys.argv[1],"w"))' "$EVIDENCE/vk-create.json"
python3 -c 'import json,sys;d=json.load(open(sys.argv[1]));assert d["token"].startswith("fmk_");assert d["status"]=="active";assert d["grants_summary"]["server_ids"]==["'"$CANVA_ID"'"]' "$EVIDENCE/vk-create.json" \
  && pass "virtual key created" || fail "virtual key" "$(head -c 120 "$EVIDENCE/vk-create.json")"
req "$BASE/api/virtual-keys" -o "$EVIDENCE/vk-list.json"
grep -q '"name":"verify-key"' "$EVIDENCE/vk-list.json" \
  && pass "virtual key listed" || fail "virtual key list" "$(head -c 200 "$EVIDENCE/vk-list.json")"

if [[ -n $FAIL ]]; then
  echo "SMOKE FAILED (see $EVIDENCE/smoke.log)" >&2
  exit 1
fi
echo "SMOKE PASSED"
