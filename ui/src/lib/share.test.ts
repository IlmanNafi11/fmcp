import assert from "node:assert/strict";
import { describe, test } from "node:test";

import { safeNextTarget } from "./share.ts";

describe("safeNextTarget", () => {
  test("null/undefined fall back home", () => {
    assert.equal(safeNextTarget(null), "/");
    assert.equal(safeNextTarget(undefined), "/");
    assert.equal(safeNextTarget(""), "/");
  });

  test("same-app absolute paths pass through", () => {
    assert.equal(safeNextTarget("/servers"), "/servers");
    assert.equal(safeNextTarget("/virtual-keys?tab=all"), "/virtual-keys?tab=all");
    assert.equal(safeNextTarget("/"), "/");
  });

  test("router basename is stripped (exact segment only)", () => {
    assert.equal(safeNextTarget("/workspace"), "/");
    assert.equal(safeNextTarget("/workspace/servers"), "/servers");
    assert.equal(
      safeNextTarget("/workspacefoo"),
      "/workspacefoo",
      "a lookalike prefix must NOT be treated as the basename",
    );
  });

  test("protocol-relative and backslash-relative URLs fall home", () => {
    assert.equal(safeNextTarget("//evil.com/phish"), "/");
    assert.equal(safeNextTarget("/\\evil.com"), "/");
    assert.equal(safeNextTarget("\\\\evil.com"), "/");
  });

  test("protocol-relative AFTER the basename strip falls home", () => {
    // /ship Low: the raw pre-check sees "/workspace//evil.com" (passes),
    // the strip then yields "//evil.com" — re-validation must catch it.
    assert.equal(safeNextTarget("/workspace//evil.com"), "/");
    assert.equal(safeNextTarget("/workspace/\\evil.com"), "/");
    assert.equal(safeNextTarget("/workspace/servers"), "/servers");
  });

  test("scheme and relative values fall home", () => {
    assert.equal(safeNextTarget("javascript:alert(1)"), "/");
    assert.equal(safeNextTarget("https://evil.com"), "/");
    assert.equal(safeNextTarget("servers"), "/");
    assert.equal(safeNextTarget("../login"), "/");
  });

  test("whitespace/control-prefixed values fall home", () => {
    assert.equal(safeNextTarget(" //evil.com"), "/");
    assert.equal(safeNextTarget("\t/servers"), "/");
    assert.equal(safeNextTarget("\u0001/servers"), "/");
  });

  test("login targets normalize home (no re-entry loop)", () => {
    assert.equal(safeNextTarget("/login"), "/");
    assert.equal(safeNextTarget("/login?next=%2Fservers"), "/");
    assert.equal(safeNextTarget("/login#frag"), "/");
    assert.equal(safeNextTarget("/login/"), "/");
    assert.equal(safeNextTarget("/workspace/login"), "/");
    assert.equal(safeNextTarget("/login-help"), "/login-help", "lookalikes stay");
  });
});
