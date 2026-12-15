# Constraints

Last reviewed: 2026-12-09 by @user

This file is the contract. Agents must read it before writing code. Do not weaken it to make a change pass. Floor-guard (`node scripts/floor-guard.mjs`) and the check scripts in package.json (`check:fast`, `check:task`, `check:full`) mirror the rules here.

## Floor (always enforced, no setup required)

- No new suppression comments: `#![allow]`, `#[allow]`, `// eslint-disable`, `# noqa`, `# type: ignore`, `nosemgrep:`, `gitleaks:allow`.
- No unimplemented stubs: `todo!()`, `unimplemented!()`, `panic!("Not implemented")`, empty `catch {}` in Rust code (not doc comments).
- No skipped or deleted tests without a reason in the commit message.
- No secrets in source.
- This file does not get weakened to make a change pass.

## Enforced with numbers

Commands are the de facto tools; scope each to the diff (changed files), not the whole repo.

| Dimension | Rule | Checked by | Runs at | Reason |
|-----------|------|-----------|---------|--------|
| Types (Rust) | Zero errors from `cargo clippy --workspace --all-targets -- -D warnings` | clippy | edit loop (seconds) | Plan 01 pins this CI command; `-D warnings` makes any warning fatal |
| Format (Rust) | Zero diffs from `cargo fmt --all -- --check` | rustfmt | edit loop (seconds) | CI command from plan 01; formatting is deterministic |
| Lint (Rust) | Zero errors from existing lint config | clippy | edit loop (seconds) | Same clippy invocation, any error fails |
| Secrets (code) | Zero semgrep findings at high or critical | `semgrep scan <files> --config p/rust --error --quiet` | edit loop (seconds) | semgrep is the de facto code scanner for this repo; `--error` makes any finding fatal |
| Secrets (files) | Zero gitleaks findings | `gitleaks dir . --redact --no-banner` | edit loop (seconds) | `--redact` is required: never print matched secret values |
| Dependencies | Nothing at high or above (cargo-deny) | `cargo deny check` | review/CI | Design bans vulnerable dependencies; threshold from sane defaults |
| Architecture | Zero `rmcp` use outside crate `fmcp-mcp` (production `src/` strictly; test/bench/example files scanned too, guard-test file excluded) | `sh scripts/check-arch.sh` (CI `check` job + `check:full`) | review/CI | Design constraint: "test larangan rmcp:: di luar fmcp-mcp"; the script is the enforcer — `deny.toml` target rules do not cover this boundary |
| Coverage (changed lines) | Changed lines ≥ 80% covered | `cargo llvm-cov --workspace --lcov --output-path target/coverage.lcov` + intersect with `git diff` | task end | Skill default; 80% forces tests on new code without constraining config lines |
| Tests | All tests pass | `cargo test --workspace` | task end | Existing plan 01 command |
| Bench (perf) | Not enforced: spec says forward tool-call overhead < 5 ms p99. Four benchmark targets exist (`proxy_overhead`, `visible_tools`, `inbound_e2e`, `concurrency`); `proxy_overhead` fails loudly above the spec line when run, but all four are **measured-only** — they run via manual `workflow_dispatch` (`.github/workflows/bench.yml`), never as CI gates, because criterion numbers are runner-noise-sensitive. Recorded as measured-only perf metric below. |

Notes:
- Semgrep must stay before `&&` so a failed scan stops the chain.
- `cargo deny check` runs the configured checks (advisories, bans, licenses) plus the deny.toml target rules; a config file must exist (created in Task 1 with the workspace skeleton).

## Measured, not yet enforced (ratchet: must not fall)

| Metric | Today | Direction | Reason |
|--------|-------|-----------|--------|
| Project test coverage (when suite exists) | n/a (no Rust code yet) | must not fall; set from first measured value | No code yet, so no value to hold |
| Forward tool-call p99 overhead | n/a (first measured paired value recorded in README) | not enforced (spec: < 5 ms p99) | Design Goal 8; unverifiable until a bench exists |
| Bundle size (main) | n/a | not enforced (no web build yet) | UI arrives in plan 04 |

## Exceptions

| ID | Rule | Path | Reason | Owner | Expires |
|----|------|------|--------|-------|---------|
| none | none | none | none | none | none |

No exceptions yet.

## Tooling installed (mise.toml)

- rust = "stable"
- gitleaks = "8.30.1"
- uv = "0.13.13" (semgrep install path)
- cargo-deny = "0.22.3"
- osv-scanner = "2.7.1"
- opengrep = binary at ~/.local/bin/opengrep (2.1.0) — aqua backend asset mismatch in mise; installed manually.

## Scripts

Add to package.json (mirroring the `Checked by` column):

```json
{
  "scripts": {
    "check:fast": "cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && semgrep scan --config p/rust --error --quiet && gitleaks dir . --redact --no-banner",
    "check:task": "npm run check:fast && cargo test --workspace",
    "check:full": "npm run check:task && cargo deny check && osv-scanner scan source -r ."
  }
}
```

Placement: check:fast = types/lint/secrets (seconds), check:task = fast + tests (task end, under 180 s warm), check:full = everything incl. dependencies/architecture (review/CI).

## Floor guard

`scripts/floor-guard.mjs` (adapted from the skill reference) checks this file's diff for the five moves: weakened thresholds, skipped/deleted tests, new suppression comments, unfinished work, new exception rows.
