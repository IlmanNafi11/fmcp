#!/usr/bin/env bash
# Shared helpers for the .verify harness (see .verify/README.md).
# Sourced, never executed directly.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

# Scratch state for one run (instance, logs, inputs). Evidence never lives
# here: it goes under .verify/evidence and survives cleanup.
SCRATCH="${VERIFY_SCRATCH:-$ROOT/target/verify-scratch}"
EVIDENCE_DIR="$ROOT/.verify/evidence"
# The data dir the real instance uses. Evidence is copied out of it
# BEFORE cleanup deletes it.
DATA_DIR="$SCRATCH/data"
LOG_DIR="$SCRATCH/logs"

# Deterministic fixture admin, seeded through FMCP_ADMIN_EMAIL/PASSWORD
# (the documented dev fallback, see boot.rs). Throwaway values for a
# loopback-only instance; never a real credential.
FIXTURE_EMAIL="verify-admin@example.invalid"
FIXTURE_PASSWORD="verify-password-1234"

fail() {
  printf 'verify: %s\n' "$*" >&2
  exit 1
}

stage() {
  printf '\n=== verify stage: %s ===\n' "$1"
}

# Path to the built binary (cargo puts it at target/debug/fmcp).
FMCP_BIN="$ROOT/target/debug/fmcp"

# Chrome for Testing shipped with omp (see ~/.omp/puppeteer). A user
# override wins; an absent browser fails the drive stage loudly instead of
# silently skipping it.
CHROME_BIN="${VERIFY_CHROME:-}"
if [[ -z "$CHROME_BIN" ]]; then
  CHROME_BIN="$(ls -d "$HOME"/.omp/puppeteer/chrome/linux-*/chrome-linux64/chrome 2>/dev/null | sort -V | tail -1 || true)"
fi
PUPPETEER_CORE="$(ls -d "$HOME"/.bun/install/global/node_modules/puppeteer-core 2>/dev/null | head -1 || true)"
