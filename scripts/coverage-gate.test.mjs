#!/usr/bin/env node
/**
 * Integration tests for coverage-gate.mjs.
 *
 * Each test builds a throwaway git repo (base commit, then a head commit
 * that adds Rust lines) plus a synthetic lcov report, then runs the gate
 * as a subprocess with a controlled env. Assertions are on exit code and
 * the gate's own messages — the same contract CI relies on.
 *
 * Run: node --test scripts/coverage-gate.test.mjs
 */
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { test } from "node:test";

const gate = join(dirname(fileURLToPath(import.meta.url)), "coverage-gate.mjs");

function git(cwd, args) {
  return execFileSync("git", args, { cwd, encoding: "utf8" });
}

/**
 * Build a repo whose head commit appends `addedLines` to src/lib.rs.
 * Returns { dir, base, head, newLineNumbers } where newLineNumbers are the
 * 1-based line numbers the head commit added.
 */
function fixture(addedLines) {
  const dir = mkdtempSync(join(tmpdir(), "coverage-gate-test-"));
  git(dir, ["init", "-q", "-b", "main"]);
  git(dir, ["config", "user.email", "test@example.com"]);
  git(dir, ["config", "user.name", "Gate Test"]);
  const srcDir = join(dir, "src");
  execFileSync("mkdir", ["-p", srcDir]);
  const baseContent = "// base\npub fn a() {}\n";
  writeFileSync(join(srcDir, "lib.rs"), baseContent);
  git(dir, ["add", "."]);
  git(dir, ["commit", "-q", "-m", "base"]);
  const base = git(dir, ["rev-parse", "HEAD"]).trim();
  const added = addedLines.join("\n") + "\n";
  writeFileSync(join(srcDir, "lib.rs"), baseContent + added);
  git(dir, ["add", "."]);
  git(dir, ["commit", "-q", "-m", "head"]);
  const head = git(dir, ["rev-parse", "HEAD"]).trim();
  const baseCount = baseContent.split("\n").length - 1;
  const newLineNumbers = addedLines.map((_, i) => baseCount + 1 + i);
  return { dir, base, head, newLineNumbers };
}

function writeLcov(dir, entries) {
  // entries: [{ file, da: Map<line, hits> }]
  const path = join(dir, "coverage.lcov");
  const blocks = entries.map(({ file, da }) => {
    const das = [...da.entries()].map(([n, h]) => `DA:${n},${h}`).join("\n");
    return `TN:\nSF:${file}\n${das}\nend_of_record\n`;
  });
  writeFileSync(path, blocks.join(""));
  return path;
}

function runGate({ dir, lcov, env = {} }) {
  const result = spawnSync(process.execPath, [gate], {
    cwd: dir,
    encoding: "utf8",
    env: {
      ...process.env,
      LCOV_PATH: lcov,
      BASE_REF: env.BASE_REF ?? "",
      HEAD_REF: env.HEAD_REF ?? "HEAD",
      COV_THRESHOLD: env.COV_THRESHOLD ?? "80",
    },
  });
  return { status: result.status, out: `${result.stdout ?? ""}${result.stderr ?? ""}` };
}

test("passes when changed lines are covered above threshold", () => {
  const fx = fixture(["pub fn b() {}", "pub fn c() {}"]);
  const da = new Map(fx.newLineNumbers.map((n) => [n, 1]));
  const lcov = writeLcov(fx.dir, [{ file: "src/lib.rs", da }]);
  const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
  assert.equal(status, 0, out);
  assert.match(out, /2\/2 changed Rust lines covered \(100\.0%/);
});

test("fails when coverage is below threshold", () => {
  const fx = fixture(["pub fn b() {}", "pub fn c() {}"]);
  const da = new Map([
    [fx.newLineNumbers[0], 1],
    [fx.newLineNumbers[1], 0],
  ]);
  const lcov = writeLcov(fx.dir, [{ file: "src/lib.rs", da }]);
  const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
  assert.equal(status, 1, out);
  assert.match(out, /below the 80% threshold/);
});

test("fails when a changed Rust file is absent from the lcov report", () => {
  const fx = fixture(["pub fn b() {}"]);
  const lcov = writeLcov(fx.dir, [
    { file: "src/other.rs", da: new Map([[1, 1]]) },
  ]);
  const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
  assert.equal(status, 1, out);
  assert.match(out, /absent from the lcov report/);
  assert.match(out, /src\/lib\.rs/);
});

test("non-coverable added lines (no DA) do not fail the gate", () => {
  const fx = fixture(["// just a comment", "pub fn b() {}"]);
  // Only the code line has a DA record; the comment line does not.
  const da = new Map([[fx.newLineNumbers[1], 3]]);
  const lcov = writeLcov(fx.dir, [{ file: "src/lib.rs", da }]);
  const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
  assert.equal(status, 0, out);
  assert.match(out, /1\/1 changed Rust lines covered/);
  assert.match(out, /without DA records/);
});

test("missing BASE_REF fails loudly (no silent fallback diff)", () => {
  const fx = fixture(["pub fn b() {}"]);
  const da = new Map(fx.newLineNumbers.map((n) => [n, 1]));
  const lcov = writeLcov(fx.dir, [{ file: "src/lib.rs", da }]);
  const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: "" } });
  assert.equal(status, 1, out);
  assert.match(out, /BASE_REF env var is required/);
});

test("missing lcov report fails", () => {
  const fx = fixture(["pub fn b() {}"]);
  const { status, out } = runGate({
    dir: fx.dir,
    lcov: join(fx.dir, "does-not-exist.lcov"),
    env: { BASE_REF: fx.base },
  });
  assert.equal(status, 1, out);
  assert.match(out, /lcov report not found/);
});
