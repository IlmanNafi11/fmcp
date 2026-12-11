import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { focusTrapDecision, nextFocusIndex } from "./modalFocus.ts";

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

describe("focusTrapDecision", () => {
  test("middle positions defer to the browser default (no preventDefault)", () => {
    // Regression: the Modal caller used to preventDefault on the -1
    // sentinel, stranding Tab mid-dialog. Middle positions must NOT trap.
    assert.deepEqual(focusTrapDecision(1, 3, false), { preventDefault: false, target: -1 });
    assert.deepEqual(focusTrapDecision(1, 3, true), { preventDefault: false, target: -1 });
    assert.deepEqual(focusTrapDecision(0, 3, false), { preventDefault: false, target: -1 });
    assert.deepEqual(focusTrapDecision(2, 3, true), { preventDefault: false, target: -1 });
  });

  test("boundaries wrap and prevent the default", () => {
    assert.deepEqual(focusTrapDecision(2, 3, false), { preventDefault: true, target: 0 });
    assert.deepEqual(focusTrapDecision(0, 3, true), { preventDefault: true, target: 2 });
  });

  test("entering from outside wraps to the nearest end", () => {
    assert.deepEqual(focusTrapDecision(-1, 3, false), { preventDefault: true, target: 0 });
    assert.deepEqual(focusTrapDecision(-1, 3, true), { preventDefault: true, target: 2 });
  });

  test("empty dialog traps without a target", () => {
    assert.deepEqual(focusTrapDecision(-1, 0, false), { preventDefault: true, target: -1 });
    assert.deepEqual(focusTrapDecision(0, 0, true), { preventDefault: true, target: -1 });
  });

  test("single element traps to itself", () => {
    assert.deepEqual(focusTrapDecision(0, 1, false), { preventDefault: true, target: 0 });
    assert.deepEqual(focusTrapDecision(0, 1, true), { preventDefault: true, target: 0 });
  });
});
