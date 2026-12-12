import assert from "node:assert/strict";
import { describe, test } from "node:test";

import { togglePasswordType } from "./password.ts";

describe("togglePasswordType", () => {
  test("hidden password becomes visible text", () => {
    assert.equal(togglePasswordType("password"), "text");
  });

  test("visible text becomes hidden password", () => {
    assert.equal(togglePasswordType("text"), "password");
  });

  test("double toggle round-trips to the original state", () => {
    assert.equal(togglePasswordType(togglePasswordType("password")), "password");
    assert.equal(togglePasswordType(togglePasswordType("text")), "text");
  });
});
