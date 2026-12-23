import assert from "node:assert/strict";
import { describe, test } from "node:test";

import {
  resendLabel,
  togglePasswordType,
  validateNewPassword,
} from "./password.ts";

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

describe("validateNewPassword", () => {
  test("accepts a 12-char password with a number and a symbol", () => {
    assert.equal(validateNewPassword("correct-horse-1!", "correct-horse-1!"), null);
  });

  test("rejects a password shorter than 12 characters", () => {
    const error = validateNewPassword("short-1!", "short-1!");
    assert.equal(error?.field, "password");
    assert.equal(error?.message, "Use at least 12 characters.");
  });

  test("rejects a password without a number", () => {
    const error = validateNewPassword("no-number-here!", "no-number-here!");
    assert.equal(error?.field, "password");
    assert.equal(error?.message, "Add a number.");
  });

  test("rejects a password without a symbol", () => {
    const error = validateNewPassword("nosymbol12345", "nosymbol12345");
    assert.equal(error?.field, "password");
    assert.equal(error?.message, "Add a symbol.");
  });

  test("reports a re-type mismatch on the confirm field", () => {
    const error = validateNewPassword("correct-horse-1!", "correct-horse-2!");
    assert.equal(error?.field, "confirmPassword");
    assert.equal(error?.message, "Passwords do not match.");
  });
});

describe("resendLabel", () => {
  test("counts down while the cooldown is active", () => {
    assert.equal(resendLabel(45), "Resend in 45s");
    assert.equal(resendLabel(1), "Resend in 1s");
  });

  test("re-enables when the cooldown reaches zero", () => {
    assert.equal(resendLabel(0), "Resend link");
  });
});
