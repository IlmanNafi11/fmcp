#!/usr/bin/env node
// T30 (plan 04 final) structure guard: docs/manual/acceptance-final.md must
// cover SPEC success criteria 1-3 (+ docker/channel steps of criterion 7),
// flag owner-credential steps explicitly, and record locally-run evidence
// with date/commit. Pure text checks, following the T29 guard pattern.
// Run: node scripts/check-acceptance-final.mjs
import { readFileSync } from "node:fs";

const failures = [];
const check = (ok, msg) => {
  if (!ok) failures.push(msg);
};
const load = (p) => {
  try {
    return readFileSync(p, "utf8");
  } catch {
    failures.push(`missing file: ${p}`);
    return "";
  }
};

const doc = load("docs/manual/acceptance-final.md");
const low = doc.toLowerCase();

// Every section T30 acceptance names: criteria 1-3 (+ docker/channel pull).
for (const needle of [
  "criterion 1",
  "criterion 2",
  "criterion 3",
  "github",
  "notion",
  "context7",
  "docker run",
  "channel",
  "beta",
  "stable",
]) {
  check(low.includes(needle), `acceptance-final.md: must cover '${needle}'`);
}

// Automated evidence for the locally-runnable half of criteria 1-3.
for (const needle of [
  "acceptance_v1",
  "exclude_never_hidden_by_key_grant",
  "escaped_names_roundtrip",
  "-32601",
]) {
  check(doc.includes(needle), `acceptance-final.md: must cite evidence '${needle}'`);
}

// Owner-credential steps (real GitHub/Notion/Context7 OAuth, real client,
// published channel pull) must be flagged, never silently claimed done.
check(
  low.includes("owner") && (low.includes("credential") || low.includes("not run")),
  "acceptance-final.md: owner-credential steps must be flagged explicitly",
);
check(
  low.includes("not run") || low.includes("flagged"),
  "acceptance-final.md: must distinguish run vs not-run steps (no false-green)",
);

// Evidence stamp: date + commit sha (format follows README bench table).
check(/\d{4}-\d{2}-\d{2}/.test(doc), "acceptance-final.md: must record the run date");
check(/`[0-9a-f]{7,40}`/.test(doc), "acceptance-final.md: must record the commit sha");

if (failures.length > 0) {
  console.error(`acceptance-final check FAILED (${failures.length}):`);
  for (const f of failures) console.error(`  - ${f}`);
  process.exit(1);
}
console.log("acceptance-final check ok: docs/manual/acceptance-final.md");
