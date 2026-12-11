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
 * branch lines (BRDA) and non-Rust files are ignored. A changed Rust file
 * ABSENT from the lcov report is a hard failure: it means the new code was
 * never instrumented (missing tests, wrong build), not merely uncovered.
 * Individual changed lines without DA records inside a reported file are
 * non-coverable (comments, blanks) and are only reported. When there are
 * no changed coverable lines the gate passes.
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";

const LCOV_PATH = process.env.LCOV_PATH ?? "target/coverage.lcov";
const THRESHOLD = Number(process.env.COV_THRESHOLD ?? "80");
// No dead fallbacks: historical `origin/${{ github.base_ref }}` and HEAD~1
// silently diffed the wrong range (or nothing). CI always sets both refs;
// local runs must set BASE_REF explicitly (e.g. BASE_REF=origin/main).
const baseRef = process.env.BASE_REF;
const headRef = process.env.HEAD_REF ?? "HEAD";

function fail(message) {
  console.error(`coverage-gate: ${message}`);
  process.exit(1);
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
  const changed = new Map(); // file -> Set<line>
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
        if (!changed.has(file)) changed.set(file, new Set());
        changed.get(file).add(newLine);
      }
      newLine += 1;
      continue;
    }
    if (!raw.startsWith("-")) newLine += 1;
  }
  return changed;
}

const coverage = parseLcov(readFileSync(LCOV_PATH, "utf8"));
const changed = changedRustLines(baseRef, headRef);

let total = 0;
let covered = 0;
const unresolved = [];
const missingFiles = [];
for (const [file, lineNumbers] of changed) {
  const fileCoverage = coverage.get(file);
  if (fileCoverage === undefined) {
    // The whole file is absent from the report: new code that was never
    // instrumented. That is a failure, not "uncovered": the gate must not
    // let untested files slip through the changed-line denominator.
    missingFiles.push(file);
    continue;
  }
  for (const lineNumber of lineNumbers) {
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
