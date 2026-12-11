import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { nextFocusIndex } from "./modalFocus.ts";

describe("nextFocusIndex", () => {
  test("empty list never traps", () => {
    assert.equal(nextFocusIndex(-1, 0, false), -1);
    assert.equal(nextFocusIndex(0, 0, true), -1);
  });

  test("focus outside the list enters at the nearest end", () => {
    assert.equal(nextFocusIndex(-1, 3, false), 0);
    assert.equal(nextFocusIndex(-1, 3, true), 2);
  });

  test("tabs wrap from last to first and shift+tab from first to last", () => {
    assert.equal(nextFocusIndex(2, 3, false), 0);
    assert.equal(nextFocusIndex(0, 3, true), 2);
  });

  test("middle positions defer to the browser default", () => {
    assert.equal(nextFocusIndex(1, 3, false), -1);
    assert.equal(nextFocusIndex(1, 3, true), -1);
    assert.equal(nextFocusIndex(0, 3, false), -1);
    assert.equal(nextFocusIndex(2, 3, true), -1);
  });

  test("single element traps to itself both ways", () => {
    assert.equal(nextFocusIndex(0, 1, false), 0);
    assert.equal(nextFocusIndex(0, 1, true), 0);
  });
});
