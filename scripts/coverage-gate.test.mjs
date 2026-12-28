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

/** Like fixture(), but the head commit appends to an arbitrary path. */
function fixtureFile(relPath, addedLines) {
  const dir = mkdtempSync(join(tmpdir(), "coverage-gate-test-"));
  git(dir, ["init", "-q", "-b", "main"]);
  git(dir, ["config", "user.email", "test@example.com"]);
  git(dir, ["config", "user.name", "Gate Test"]);
  const target = join(dir, relPath);
  execFileSync("mkdir", ["-p", join(dir, relPath.split("/").slice(0, -1).join("/"))]);
  const baseContent = "// base\npub fn a() {}\n";
  writeFileSync(target, baseContent);
  git(dir, ["add", "."]);
  git(dir, ["commit", "-q", "-m", "base"]);
  const base = git(dir, ["rev-parse", "HEAD"]).trim();
  writeFileSync(target, baseContent + addedLines.join("\n") + "\n");
  git(dir, ["add", "."]);
  git(dir, ["commit", "-q", "-m", "head"]);
  return { dir, base };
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

test("invalid COV_THRESHOLD fails loudly (gate cannot be neutered via env)", () => {
  const fx = fixture(["pub fn b() {}"]);
  const da = new Map(fx.newLineNumbers.map((n) => [n, 0]));
  const lcov = writeLcov(fx.dir, [{ file: "src/lib.rs", da }]);
  for (const bad of ["0", "-1", "101", "bogus", "NaN"]) {
    const { status, out } = runGate({
      dir: fx.dir,
      lcov,
      env: { BASE_REF: fx.base, COV_THRESHOLD: bad },
    });
    assert.equal(status, 1, `threshold ${bad}: ${out}`);
    assert.match(out, /COV_THRESHOLD must be a number in \(0, 100\]/);
  }
});

test("all-zeros BASE_REF (new branch push) falls back to HEAD~1 instead of failing", () => {
  const fx = fixture(["pub fn b() {}"]);
  const da = new Map(fx.newLineNumbers.map((n) => [n, 9]));
  const lcov = writeLcov(fx.dir, [{ file: "src/lib.rs", da }]);
  const { status, out } = runGate({
    dir: fx.dir,
    lcov,
    env: { BASE_REF: "0".repeat(40) },
  });
  assert.equal(status, 0, out);
  assert.match(out, /all-zeros SHA/);
});

test("empty diff (docs-only change) passes with no coverable lines", () => {
  const dir = mkdtempSync(join(tmpdir(), "coverage-gate-test-"));
  git(dir, ["init", "-q", "-b", "main"]);
  git(dir, ["config", "user.email", "test@example.com"]);
  git(dir, ["config", "user.name", "Gate Test"]);
  writeFileSync(join(dir, "README.md"), "one\n");
  git(dir, ["add", "."]);
  git(dir, ["commit", "-q", "-m", "base"]);
  const base = git(dir, ["rev-parse", "HEAD"]).trim();
  writeFileSync(join(dir, "README.md"), "one\ntwo\n");
  git(dir, ["add", "."]);
  git(dir, ["commit", "-q", "-m", "docs"]);
  const lcov = writeLcov(dir, []);
  const { status, out } = runGate({ dir, lcov, env: { BASE_REF: base } });
  assert.equal(status, 0, out);
  assert.match(out, /no changed coverable Rust lines/);
});

test("absolute SF path inside the repo matches the repo-relative diff path", () => {
  // cargo-llvm-cov emits absolute SF paths; git diff emits repo-relative
  // ones. The gate must normalize or every changed file looks absent.
  const fx = fixture(["pub fn b() {}", "pub fn c() {}"]);
  const da = new Map(fx.newLineNumbers.map((n) => [n, 1]));
  const lcov = writeLcov(fx.dir, [{ file: join(fx.dir, "src/lib.rs"), da }]);
  const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
  assert.equal(status, 0, out);
  assert.match(out, /2\/2 changed Rust lines covered \(100\.0%/);
});

test("absent file with only declaration lines added is reported, not failed", () => {
  // lib.rs gaining a `pub mod`: the file has no DA records at all, but
  // nothing executable was added, so there is nothing to cover.
  const fx = fixtureFile("src/lib.rs", ["pub mod datetime;"]);
  const lcov = writeLcov(fx.dir, [
    { file: "src/other.rs", da: new Map([[1, 1]]) },
  ]);
  const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
  assert.equal(status, 0, out);
  assert.match(out, /no changed coverable Rust lines|without DA records/);
});

test("absent file with only struct-field declarations added is reported, not failed", () => {
  // A clap-derived enum in its own file (e.g. cli.rs) gaining one field:
  // the whole file has no DA records, but the added lines are
  // declarations (comments, an attribute, the field) with no statement
  // to cover.
  const fx = fixtureFile("src/cli.rs", [
    "/// Comma-separated CIDRs for a non-loopback FMCP.",
    "#[arg(long)]",
    "allow_cidrs: Option<String>,",
  ]);
  const lcov = writeLcov(fx.dir, [
    { file: "src/other.rs", da: new Map([[1, 1]]) },
  ]);
  const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
  assert.equal(status, 0, out);
  assert.match(out, /no changed coverable Rust lines|without DA records/);
});

test("changes under tests/ are excluded, not treated as absent", () => {
  // Test sources are never instrumented themselves; a changed test file
  // absent from the report must not fail the gate.
  const fx = fixtureFile("tests/it.rs", ["pub fn helper() {}"]);
  const lcov = writeLcov(fx.dir, [
    { file: "src/lib.rs", da: new Map([[2, 1]]) },
  ]);
  const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
  assert.equal(status, 0, out);
  assert.match(out, /no changed coverable Rust lines/);
});

test("standalone Rust test-module files are excluded, not treated as absent", () => {
  // cargo-llvm-cov's default ignore drops `tests.rs` and `*_tests.rs`
  // modules wherever they live (including inline test modules split into
  // their own files), so an absent report entry there is expected.
  for (const relPath of [
    "src/connect/runtime/tests.rs",
    "src/virtual/foo_tests.rs",
    "src/module/foo-tests.rs",
    "src/tests/helper.rs",
  ]) {
    const fx = fixtureFile(relPath, ["pub fn helper() {}"]);
    const lcov = writeLcov(fx.dir, [
      { file: "src/other.rs", da: new Map([[1, 1]]) },
    ]);
    const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
    assert.equal(status, 0, `${relPath}: ${out}`);
    assert.match(out, /no changed coverable Rust lines/, relPath);
  }
});

test("similarly named non-test files still fail when absent", () => {
  // `foo_test.rs` and `foo_tests_helper.rs` are not cargo-llvm-cov test
  // module patterns and stay in the changed-line denominator.
  for (const relPath of ["src/foo_test.rs", "src/foo_tests_helper.rs"]) {
    const fx = fixtureFile(relPath, ["pub fn helper() {}"]);
    const lcov = writeLcov(fx.dir, [
      { file: "src/other.rs", da: new Map([[1, 1]]) },
    ]);
    const { status, out } = runGate({ dir: fx.dir, lcov, env: { BASE_REF: fx.base } });
    assert.equal(status, 1, `${relPath}: ${out}`);
    assert.match(out, /absent from the lcov report/, relPath);
    assert.match(out, new RegExp(relPath.replace(/[.]/g, "\\.")), relPath);
  }
});
