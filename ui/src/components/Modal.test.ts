/**
 * DOM wiring test for `Modal` (happy-dom + react-dom/client).
 *
 * `modalFocus.test.ts` covers the pure trap math; this file proves the
 * component actually wires it to a real DOM: initial focus lands in the
 * dialog on mount (layout effect, synchronously after render), Tab is
 * trapped at the boundaries but left alone in the middle, Escape closes,
 * backdrop click closes while panel click does not, and focus returns
 * to the opener on unmount.
 */
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, test } from "node:test";
import { GlobalWindow } from "happy-dom";
import React from "react";
import { createRoot, type Root } from "react-dom/client";

// React DOM + happy-dom expect browser globals; install them before
// importing the component so its module-level refs resolve correctly.
const win = new GlobalWindow({ url: "http://localhost/" });
// `Object.defineProperty`: Node's `navigator` global is getter-only, so a
// plain assignment throws. happy-dom supplies the rest.
for (const key of [
  "window",
  "document",
  "HTMLElement",
  "HTMLDivElement",
  "HTMLButtonElement",
  "Element",
  "Node",
  "SVGElement",
  "MutationObserver",
  "getComputedStyle",
] as const) {
  Object.defineProperty(globalThis, key, {
    value: (win as unknown as Record<string, unknown>)[key],
    configurable: true,
    enumerable: true,
  });
}
Object.defineProperty(globalThis, "navigator", {
  value: win.navigator,
  configurable: true,
  enumerable: true,
});
(globalThis as unknown as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const { Modal } = await import("./Modal.ts");
const { act } = React as unknown as {
  act: (cb: () => void) => void;
};

let container: HTMLElement;
let root: Root;

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function renderModal(onClose: () => void) {
  act(() => {
    root.render(
      React.createElement(
        Modal,
        { title: "T", testId: "m", onClose, children: null },
        React.createElement("button", { "data-testid": "inside" }, "Inside"),
        React.createElement("button", { "data-testid": "last" }, "Last"),
      ),
    );
  });
  const overlay = container.querySelector<HTMLElement>('[data-testid="m"]');
  assert.ok(overlay, "overlay must render");
  return overlay;
}

function keydown(target: Element, key: string, shiftKey = false) {
  const ev = new (win.KeyboardEvent)("keydown", {
    key,
    shiftKey,
    bubbles: true,
    cancelable: true,
  });
  act(() => target.dispatchEvent(ev as unknown as Event));
  return ev as unknown as { defaultPrevented: boolean };
}

describe("Modal DOM wiring", () => {
  test("mount moves focus into the dialog synchronously (layout effect)", () => {
    const opener = document.createElement("button");
    opener.textContent = "Opener";
    document.body.appendChild(opener);
    opener.focus();
    assert.equal(document.activeElement, opener);

    renderModal(() => {});
    const active = document.activeElement as HTMLElement;
    assert.ok(
      container.contains(active),
      `focus must land inside the dialog on mount, got ${active?.tagName}`,
    );
    opener.remove();
  });

  test("Escape closes exactly once and stops propagation default", () => {
    let closes = 0;
    renderModal(() => {
      closes += 1;
    });
    const ev = keydown(document.activeElement as Element, "Escape");
    assert.equal(closes, 1);
    assert.equal(ev.defaultPrevented, true);
  });

  test("backdrop click closes; panel click does not", () => {
    let closes = 0;
    const overlay = renderModal(() => {
      closes += 1;
    });
    const panel = overlay.firstElementChild as HTMLElement;

    act(() => {
      panel.dispatchEvent(new win.MouseEvent("click", { bubbles: true }) as unknown as Event);
    });
    assert.equal(closes, 0, "panel click must not close");

    act(() => {
      overlay.dispatchEvent(new win.MouseEvent("click", { bubbles: true }) as unknown as Event);
    });
    assert.equal(closes, 1, "backdrop click must close");
  });

  test("Tab wraps at the last focusable and Shift+Tab wraps at the first", () => {
    renderModal(() => {});
    const inside = container.querySelector<HTMLElement>('[data-testid="inside"]')!;
    const last = container.querySelector<HTMLElement>('[data-testid="last"]')!;
    const close = container.querySelector<HTMLElement>('[data-testid="m-close"]')!;
    const focusables = [close, inside, last];

    // Forward Tab from the last element wraps to the first (close btn).
    act(() => last.focus());
    const fwd = keydown(last, "Tab");
    assert.equal(fwd.defaultPrevented, true);
    assert.equal(document.activeElement, close);

    // Shift+Tab from the first element wraps to the last.
    const back = keydown(document.activeElement as Element, "Tab", true);
    assert.equal(back.defaultPrevented, true);
    assert.equal(document.activeElement, last);
    assert.ok(focusables.length >= 3);
  });

  test("middle Tab is left to the browser default (not trapped)", () => {
    renderModal(() => {});
    const inside = container.querySelector<HTMLElement>('[data-testid="inside"]')!;
    act(() => inside.focus());
    const ev = keydown(inside, "Tab");
    assert.equal(
      ev.defaultPrevented,
      false,
      "middle positions must not preventDefault — that strands keyboard users",
    );
  });

  test("unmount restores focus to the opener", () => {
    const opener = document.createElement("button");
    opener.textContent = "Opener";
    document.body.appendChild(opener);
    opener.focus();

    renderModal(() => {});
    assert.notEqual(document.activeElement, opener);

    act(() => root.unmount());
    assert.equal(
      document.activeElement,
      opener,
      "focus must return to the element focused before the dialog opened",
    );
    opener.remove();
    // root already unmounted; create a fresh one for afterEach parity.
    root = createRoot(container);
  });
});
