#!/usr/bin/env node
/**
 * Changed-line coverage gate (CONSTRAINTS.md: >= 80% of changed Rust lines).
 *
 * Reads an lcov report (default: target/coverage.lcov) and the diff between
 * BASE_REF and HEAD_REF (defaults: github.event.before / github.event.after
 * in CI, falling back to HEAD~1..HEAD locally). Computes the share of
 * changed, coverable Rust lines that were executed at least once and exits 1
 * below the threshold (COV_THRESHOLD, default 80).
 *
 * Coverable lines are those present in the lcov DA records for the file;
 * branch lines (BRDA), non-Rust files, and files absent from the report are
 * ignored. When there are no changed coverable lines the gate passes.
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";

const LCOV_PATH = process.env.LCOV_PATH ?? "target/coverage.lcov";
const THRESHOLD = Number(process.env.COV_THRESHOLD ?? "80");
const baseRef =
  process.env.BASE_REF ??
  process.env.GITHUB_EVENT_BEFORE ??
  (process.env.GITHUB_EVENT_NAME === "pull_request" ? "origin/${{ github.base_ref }}" : undefined) ??
  "HEAD~1";
const headRef = process.env.HEAD_REF ?? process.env.GITHUB_SHA ?? "HEAD";

function fail(message) {
  console.error(`coverage-gate: ${message}`);
  process.exit(1);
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
for (const [file, lineNumbers] of changed) {
  const fileCoverage = coverage.get(file);
  for (const lineNumber of lineNumbers) {
    const hits = fileCoverage?.get(lineNumber);
    if (hits === undefined) {
      unresolved.push(`${file}:${lineNumber}`);
      continue;
    }
    total += 1;
    if (hits > 0) covered += 1;
  }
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
    `coverage-gate: ${unresolved.length} changed line(s) absent from the lcov report (ignored):`,
  );
  for (const entry of unresolved.slice(0, 20)) console.log(`  ${entry}`);
}
if (pct < THRESHOLD) {
  fail(`changed-line coverage ${pct.toFixed(1)}% is below the ${THRESHOLD}% threshold (CONSTRAINTS.md)`);
}
