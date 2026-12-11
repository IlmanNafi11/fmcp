import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { captureFocus, focusTrapDecision, nextFocusIndex, restoreFocus } from "./modalFocus.ts";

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

describe("captureFocus / restoreFocus (Modal mount contract)", () => {
  function spy() {
    const el = {
      calls: 0,
      focus() {
        el.calls += 1;
      },
    };
    return el;
  }

  test("mount focuses the dialog initial control and remembers the opener", () => {
    const opener = spy();
    const initial = spy();
    const remembered = captureFocus(opener, initial);
    assert.equal(initial.calls, 1, "initial control must receive focus on mount");
    assert.equal(opener.calls, 0, "opener must not be refocused at mount");
    assert.equal(remembered, opener, "remembered handle must be the opener itself");
  });

  test("unmount restores focus to the remembered opener exactly once", () => {
    const opener = spy();
    const remembered = captureFocus(opener, spy());
    restoreFocus(remembered);
    assert.equal(opener.calls, 1, "opener must be refocused on unmount");
  });

  test("null opener (programmatic open) restores as a safe no-op", () => {
    const initial = spy();
    const remembered = captureFocus(null, initial);
    assert.equal(remembered, null);
    assert.equal(initial.calls, 1);
    restoreFocus(remembered); // must not throw
  });

  test("missing initial control still remembers the opener", () => {
    const opener = spy();
    const remembered = captureFocus(opener, null);
    assert.equal(remembered, opener);
    restoreFocus(remembered);
    assert.equal(opener.calls, 1);
  });
});
