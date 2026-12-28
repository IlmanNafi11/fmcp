#!/usr/bin/env node
/**
 * Changed-line coverage gate (CONSTRAINTS.md: >= 80% of changed Rust lines).
 *
 * Reads an lcov report (LCOV_PATH, default: target/coverage.lcov) and the
 * diff between BASE_REF and HEAD_REF (both REQUIRED env vars; CI sets
 * BASE_REF from the push/PR base and HEAD_REF from the head SHA). Computes
 * the share of changed, coverable Rust lines that were executed at least
 * once and exits 1 below the threshold (COV_THRESHOLD, default 80).
 *
 * Coverable lines are those present in the lcov DA records for the file;
 * branch lines (BRDA), non-Rust files, and test/bench/example sources are
 * ignored (test files are never instrumented themselves — they are validated
 * by running, and benches are measured by perf runs, not coverage). A changed
 * production Rust file ABSENT from the lcov report is a hard failure when
 * it adds executable lines: it means the new code was never instrumented
 * (missing tests, wrong build), not merely uncovered. An absent file whose
 * added lines are all declarations/comments/attributes (e.g. `lib.rs`
 * gaining a `pub mod`) has nothing executable to cover and is only
 * reported. Individual changed lines without DA records inside a reported
 * file are non-coverable (comments, blanks) and are only reported. When
 * there are no changed coverable lines the gate passes.
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { relative, resolve, sep } from "node:path";

function fail(message) {
  console.error(`coverage-gate: ${message}`);
  process.exit(1);
}

const LCOV_PATH = process.env.LCOV_PATH ?? "target/coverage.lcov";
// Validate the threshold before anything else: `COV_THRESHOLD=0` (or a
// non-numeric value -> NaN, where `pct < NaN` is always false) would make
// the gate pass unconditionally. CI never sets it; a local run must not
// be able to neuter the gate by accident or intent.
const THRESHOLD = Number(process.env.COV_THRESHOLD ?? "80");
if (!Number.isFinite(THRESHOLD) || THRESHOLD <= 0 || THRESHOLD > 100) {
  fail(`COV_THRESHOLD must be a number in (0, 100], got ${JSON.stringify(process.env.COV_THRESHOLD)}`);
}
// No dead fallbacks: historical `origin/${{ github.base_ref }}` and HEAD~1
// silently diffed the wrong range (or nothing). CI always sets both refs;
// local runs must set BASE_REF explicitly (e.g. BASE_REF=origin/main).
// One exception: a NEW branch/ref push carries the all-zeros SHA as
// `github.event.before`. That is not a resolvable ref; fall back to the
// parent of HEAD (the branch point for a first push) instead of failing
// on `git diff 000...0..HEAD`. Only the zeros-SHA triggers this — any
// other unresolvable BASE_REF still fails loudly in `changedRustLines`.
let baseRef = process.env.BASE_REF;
const headRef = process.env.HEAD_REF ?? "HEAD";
if (baseRef && /^0+$/.test(baseRef)) {
  console.error("coverage-gate: BASE_REF is the all-zeros SHA (new branch push); falling back to HEAD~1");
  baseRef = "HEAD~1";
}

if (!baseRef) {
  fail("BASE_REF env var is required (e.g. BASE_REF=origin/main; CI sets it from the push/PR base)");
}

if (!existsSync(LCOV_PATH)) {
  fail(`lcov report not found at ${LCOV_PATH} (run cargo llvm-cov first)`);
}

/** Parse DA records: Map<file, Map<line, hitCount>>. */
function parseLcov(text) {
  const files = new Map();
  let current = null;
  let lines = null;
  const flush = () => {
    if (current !== null && lines !== null) files.set(current, lines);
    current = null;
    lines = null;
  };
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (line.startsWith("SF:")) {
      flush();
      current = line.slice(3).trim();
      lines = new Map();
    } else if (line.startsWith("DA:") && lines !== null) {
      const [number, hits] = line.slice(3).split(",");
      lines.set(Number(number), Number(hits ?? "0"));
    } else if (line === "end_of_record") {
      flush();
    }
  }
  flush();
  return files;
}

/**
 * cargo-llvm-cov writes absolute `SF:` paths (in CI and locally), while
 * `git diff` paths are repo-relative. Normalize an absolute SF path that
 * sits inside the repo root down to its repo-relative form; keep anything
 * else (relative paths from hand-written fixtures, out-of-tree paths)
 * verbatim so a lookup mismatch still fails loudly instead of silently
 * dropping the file from the denominator.
 */
function toRepoRelative(sfPath, repoRoot) {
  if (!repoRoot || !sfPath.startsWith("/")) return sfPath;
  const rel = relative(repoRoot, resolve(sfPath));
  if (rel.startsWith("..") || rel.startsWith(sep)) return sfPath;
  return rel.split(sep).join("/");
}

function repoTopLevel() {
  try {
    return execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim();
  } catch {
    return null;
  }
}

/** New-side line numbers per Rust file from `git diff -U0`, plus added-content lines. */
function changedRustLines(base, head) {
  let diff;
  try {
    diff = execFileSync("git", ["diff", "-U0", "--no-color", base, head], {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
  } catch (error) {
    fail(`git diff ${base}..${head} failed: ${error.stderr?.toString().trim() ?? error.message}`);
  }
  const changed = new Map(); // file -> Map<line, addedText>
  let file = null;
  let newLine = 0;
  for (const raw of diff.split("\n")) {
    if (raw.startsWith("+++ b/")) {
      file = raw.slice(6).trim();
      continue;
    }
    if (raw.startsWith("--- ")) {
      file = null;
      continue;
    }
    if (file === null) continue;
    const hunk = raw.match(/^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
    if (hunk) {
      newLine = Number(hunk[1]);
      continue;
    }
    if (raw.startsWith("+") && !raw.startsWith("+++")) {
      if (file.endsWith(".rs")) {
        if (!changed.has(file)) changed.set(file, new Map());
        changed.get(file).set(newLine, raw.slice(1));
      }
      newLine += 1;
      continue;
    }
    if (!raw.startsWith("-")) newLine += 1;
  }
  return changed;
}

/**
 * Test and bench sources are not production code: `cargo llvm-cov`
 * (default `--tests` run) never instruments the test files themselves
 * or benches, so they are structurally absent from the report. Their
 * correctness is enforced by *running* them, not by measuring them.
 * Exclude them from the denominator entirely, mirroring cargo-llvm-cov's
 * default ignore patterns so an absent entry is expected rather than a
 * failure: directory segments `tests/`, `benches/`, `examples/`, and
 * files named `tests.rs` or `*_tests.rs` / `*-tests.rs` (an inline
 * `#[cfg(test)] mod tests;` extracted to its own file). Production code
 * under `src/` (including `src/fixture.rs`-style test helpers compiled
 * into the lib) stays in scope whenever it has DA records.
 */
function isTestOrBenchFile(file) {
  if (/(^|\/)(tests|benches|examples)\//.test(file)) return true;
  const base = file.slice(file.lastIndexOf("/") + 1);
  return base === "tests.rs" || /^[0-9a-zA-Z_-]+[_-]tests\.rs$/.test(base);
}

/**
 * An added line with no executable content: blank, comment-only, a
 * module/use declaration, an attribute, or a bare struct/enum field
 * declaration (`allow_cidrs: Option<String>,` in a clap-derived enum —
 * such declaration-only files produce no DA records at all, the same
 * situation as `lib.rs` gaining a `pub mod`). In a file that is
 * otherwise fully reported these lines already land in `unresolved`.
 * Conservative by design: anything else counts as code.
 */
const NON_CODE_LINE =
  /^\s*(?:\/\/|$|#\[|(?:pub\s+)?(?:mod|use)\b|[A-Za-z_][A-Za-z0-9_]*\s*(?::[^=;{}]+)?(?:;|,)\s*$)/;

function everyLineNonCode(addedLines) {
  return [...addedLines.values()].every((text) => NON_CODE_LINE.test(text));
}

const repoRoot = repoTopLevel();
const coverage = new Map(
  [...parseLcov(readFileSync(LCOV_PATH, "utf8")).entries()].map(([file, lines]) => [
    toRepoRelative(file, repoRoot),
    lines,
  ]),
);
const changed = changedRustLines(baseRef, headRef);

let total = 0;
let covered = 0;
const unresolved = [];
const missingFiles = [];
for (const [file, addedLines] of changed) {
  if (isTestOrBenchFile(file)) continue;
  const fileCoverage = coverage.get(file);
  if (fileCoverage === undefined) {
    if (everyLineNonCode(addedLines)) {
      // Declaration-only change in a file with no DA records at all
      // (e.g. `lib.rs` gaining a `pub mod`): nothing executable was
      // added, so there is nothing to cover. Report, don't fail.
      for (const lineNumber of addedLines.keys()) {
        unresolved.push(`${file}:${lineNumber}`);
      }
      continue;
    }
    // The whole file is absent from the report: new code that was never
    // instrumented. That is a failure, not "uncovered": the gate must not
    // let untested files slip through the changed-line denominator.
    missingFiles.push(file);
    continue;
  }
  for (const lineNumber of addedLines.keys()) {
    const hits = fileCoverage.get(lineNumber);
    if (hits === undefined) {
      unresolved.push(`${file}:${lineNumber}`);
      continue;
    }
    total += 1;
    if (hits > 0) covered += 1;
  }
}

if (missingFiles.length > 0) {
  fail(
    `changed Rust file(s) absent from the lcov report (never instrumented?): ${missingFiles.join(", ")}`,
  );
}

if (total === 0) {
  console.log("coverage-gate: no changed coverable Rust lines; gate passes.");
  process.exit(0);
}

const pct = (covered / total) * 100;
console.log(
  `coverage-gate: ${covered}/${total} changed Rust lines covered (${pct.toFixed(1)}%, threshold ${THRESHOLD}%)`,
);
if (unresolved.length > 0) {
  console.log(
    `coverage-gate: ${unresolved.length} changed line(s) without DA records (non-coverable, ignored):`,
  );
  for (const entry of unresolved.slice(0, 20)) console.log(`  ${entry}`);
}
if (pct < THRESHOLD) {
  fail(`changed-line coverage ${pct.toFixed(1)}% is below the ${THRESHOLD}% threshold (CONSTRAINTS.md)`);
}
