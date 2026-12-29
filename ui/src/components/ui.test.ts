import assert from "node:assert/strict";
import { describe, test } from "node:test";

import { cn } from "../lib/utils.ts";
import { copyLabel } from "../lib/clipboard.ts";

describe("cn", () => {
  test("joins plain classes", () => {
    assert.equal(cn("a", "b"), "a b");
  });

  test("later conflicting utilities win (tailwind-merge)", () => {
    assert.equal(cn("px-2", "px-4"), "px-4");
    assert.equal(cn("text-red-700", false, "text-ink"), "text-ink");
  });

  test("drops falsy inputs like clsx", () => {
    assert.equal(cn(false, null, undefined, "x"), "x");
    assert.equal(cn(), "");
  });
});

describe("copyLabel", () => {
  test("only claims Copied after a successful clipboard write", () => {
    assert.equal(copyLabel(true), "Copied");
    assert.equal(copyLabel(false), "Copy");
  });
});
