#!/usr/bin/env bash
# One entry point: every check this repository trusts, in order, stopping
# at the first failure. Same on a laptop and in CI; no arguments change
# what it checks. The harness behind the two smoke stages lives in .verify/.
#
#   bash scripts/verify.sh
#
# Stages: bar-guard -> typecheck -> lint -> test -> smoke (feature map)
#         -> smoke (OAuth redirect policy).
# Environment knobs (bar): SKIP_SEMGREP=1 / SKIP_GITLEAKS=1 for a machine
# without those scanners; they are reported, never silently skipped.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

STAGE=""
on_exit() {
  local code=$?
  if [[ $code -ne 0 && -n "$STAGE" ]]; then
    echo "" >&2
    echo "verify: FAILED in stage '$STAGE' (exit $code)" >&2
  fi
}
trap on_exit EXIT

stage() {
  STAGE="$1"
  echo ""
  echo "=== verify stage: $1 ==="
}

stage bar-guard
if [[ -f CONSTRAINTS.md ]]; then
  # Diff-scoped guard, so it needs the branch this change builds on:
  # the PR base in CI, else the branch's upstream, else the remote's
  # default branch, else HEAD (no merge base left to diff against).
  # The diff is held in memory by floor-guard (1 MiB default buffer), so
  # a wrong base (a long-diverged branch) can kill it: pick the real base.
  if [[ -n "${GITHUB_BASE_REF:-}" ]]; then BASE="origin/$GITHUB_BASE_REF"
  elif UP="$(git rev-parse --abbrev-ref '@{u}' 2>/dev/null)"; then BASE="$UP"
  elif DEF="$(git symbolic-ref --short refs/remotes/origin/HEAD 2>/dev/null)"; then BASE="$DEF"
  else BASE=HEAD; fi
  echo "verify: floor-guard base $BASE"
  node scripts/floor-guard.mjs --base "$BASE"
fi

stage typecheck
mise exec -- cargo fmt --all -- --check
(cd ui && npm run typecheck && npm run typecheck:test)

stage lint
mise exec -- cargo clippy --workspace --all-targets -- -D warnings
if [[ "${SKIP_SEMGREP:-0}" != "1" ]]; then
  mise exec -- semgrep scan --config p/rust --error --quiet
else
  echo "verify: SKIPPED semgrep (SKIP_SEMGREP=1)"
fi
if [[ "${SKIP_GITLEAKS:-0}" != "1" ]]; then
  mise exec -- gitleaks dir . --redact --no-banner
else
  echo "verify: SKIPPED gitleaks (SKIP_GITLEAKS=1)"
fi

stage test
mise exec -- cargo test --workspace
(cd ui && npm test && npm run test:components)

stage smoke-feature-map
# Both smokes drive the real binary through the real UI and API; see
# .verify/README.md for launch/doctor/drive/evidence/cleanup.
# The UI is rebuilt unconditionally: embed-ui bakes ui/dist into the
# binary, and a stale dist would drive old UI code against new tests.
(cd ui && npm run build)
# test-fixtures adds the admin-only GET /api/debug/upstreams seam the
# leak drives assert on; release builds never enable it (K3).
mise exec -- cargo build -p fmcp --features embed-ui,test-fixtures
# The feature-map drives need the echo upstream fixture binary as well.
mise exec -- cargo build -p fmcp-mcp --features test-fixtures --bin fmcp-test-echo-mcp
# Ephemeral port; drives servers, virtual keys, MCP inbound, CLI and the
# STDIO bridge per .verify/features/.
bash .verify/lib/smoke.sh

stage smoke-oauth-redirect
# Fixed ports 18790/18791 (refuses to double-drive); drives the OAuth
# authorize flow against a Canva-shaped mock provider per
# .verify/features/oauth-authorization.md.
bash .verify/helpers/smoke.sh

STAGE=""
echo ""
echo "verify: all stages passed"
