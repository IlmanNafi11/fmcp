#!/usr/bin/env bash
# One command that proves the working tree clears the bar in CONSTRAINTS.md
# AND the app actually works: floor guard, checks, tests, then a live
# launch-and-drive smoke of the real binary against a mock OAuth provider.
# Stops at the first failing stage and names it.
set -euo pipefail
cd "$(dirname "$0")/.."

stage() { echo "== verify: $1" >&2; }

stage "floor guard (CONSTRAINTS.md)"
node scripts/floor-guard.mjs "$@"

stage "type check (rust + ui)"
mise exec -- cargo check --workspace --all-targets --quiet
(cd ui && npm run typecheck --silent && npm run typecheck:test --silent)

stage "lint (fmt, clippy, semgrep, gitleaks)"
npm run check:fast --silent

stage "test suite (workspace + ui)"
npm run check:task --silent
(cd ui && npm test --silent && npm run test:components --silent)

stage "smoke (launch real binary, drive mapped features, capture evidence)"
bash .verify/helpers/smoke.sh

stage "done"
