// Component tests for DialogShell under bun + happy-dom (see
// ../dom-harness.tsx). The shell is the retired hand-rolled Modal's
// drop-in replacement: same testids, Radix-grade dismissal. Radix
// portals render into document.body, outside the mount container.
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import { useState } from "react";

import {
  act,
  installDom,
  mount,
  render,
  uninstallDom,
  unmount,
  type Mounted,
} from "../dom-harness";

let mounted: Mounted;

// Install ONCE per file: React's Scheduler reads `window.event` from
// pending async work between tests — uninstalling per test leaves
// `window is not defined` crashes. Per-test isolation is the container.
beforeAll(() => {
  installDom();
});

beforeEach(() => {
  mounted = mount();
});

afterEach(() => {
  unmount(mounted);
});

afterAll(() => {
  uninstallDom();
});

/** Let Radix portal + presence animations settle a tick. */
async function settle(): Promise<void> {
  await act(async () => {
    const { promise, resolve } = Promise.withResolvers<void>();
    setTimeout(resolve, 30);
    await promise;
  });
}

function inDocument(selector: string): HTMLElement | null {
  return document.querySelector(selector) as HTMLElement | null;
}

describe("DialogShell", () => {
  test("renders panel + title at the legacy testids with children", async () => {
    const { DialogShell } = await import("./dialog.tsx");
    await render(
      mounted,
      <DialogShell title="Tools — demo" testId="demo-modal" onClose={() => {}}>
        <p>inside the dialog</p>
        <button type="button" data-testid="demo-action">Act</button>
      </DialogShell>,
    );
    await settle();
    expect(inDocument('[data-testid="demo-modal-panel"]')).not.toBeNull();
    expect(inDocument('[data-testid="demo-modal-title"]')?.textContent).toBe("Tools — demo");
    expect(document.body.textContent).toContain("inside the dialog");
  });

  test("Escape key fires onClose (Radix dismissal)", async () => {
    const { DialogShell } = await import("./dialog.tsx");
    let closes = 0;
    await render(
      mounted,
      <DialogShell title="Closable" testId="esc-modal" onClose={() => { closes += 1; }}>
        <p>content</p>
      </DialogShell>,
    );
    await settle();
    expect(inDocument('[data-testid="esc-modal-panel"]')).not.toBeNull();
    window.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    // Radix listens on document too; dispatch there as a browser would
    // deliver the keydown to the focused element/document.
    document.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(closes).toBeGreaterThan(0);
  });

  test("content is focusable/accessible: dialog role present", async () => {
    const { DialogShell } = await import("./dialog.tsx");
    await render(
      mounted,
      <DialogShell title="A11y" testId="a11y-modal" onClose={() => {}}>
        <p>body</p>
      </DialogShell>,
    );
    await settle();
    const panel = inDocument('[data-testid="a11y-modal-panel"]');
    expect(panel).not.toBeNull();
    expect(panel?.getAttribute("role")).toBe("dialog");
  });

  // /ship R2: the retired hand-rolled Modal pinned focus-in, trap
  // cycling, and restore-to-opener. Radix provides them; these tests
  // pin OUR DialogShell wiring (always-open controlled shell) so a
  // wrapper regression (forced attributes, onOpenChange shape) fails.
  test("focus lands inside the panel on open; Escape closes exactly once", async () => {
    const { DialogShell } = await import("./dialog.tsx");
    let closes = 0;
    await render(
      mounted,
      <div>
        <button type="button" data-testid="opener">Open</button>
        <DialogShell title="Focus" testId="focus-modal" onClose={() => { closes += 1; }}>
          <button type="button" data-testid="focus-first">First</button>
          <button type="button" data-testid="focus-second">Second</button>
        </DialogShell>
      </div>,
    );
    await settle();
    const panel = inDocument('[data-testid="focus-modal-panel"]');
    expect(panel).not.toBeNull();
    expect(panel?.contains(document.activeElement)).toBe(true);
    // Exactly one dispatch from the focused element, as a browser
    // delivers it — the old test dispatched twice and masked doubles.
    document.activeElement?.dispatchEvent(
      new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
    );
    await settle();
    expect(closes).toBe(1);
  });

  test("focus is trapped inside the panel while open (Tab cycles within)", async () => {
    const { DialogShell } = await import("./dialog.tsx");
    await render(
      mounted,
      <div>
        <button type="button" data-testid="outside-btn">Outside</button>
        <DialogShell title="Trap" testId="trap-modal" onClose={() => {}}>
          <button type="button" data-testid="trap-first">First</button>
          <button type="button" data-testid="trap-last">Last</button>
        </DialogShell>
      </div>,
    );
    await settle();
    const panel = inDocument('[data-testid="trap-modal-panel"]') as HTMLElement;
    expect(panel.contains(document.activeElement)).toBe(true);
    // Tab from the last focusable must cycle back inside the panel
    // (Radix trap), never landing on the outside button.
    const last = inDocument('[data-testid="trap-last"]') as HTMLElement;
    last.focus();
    last.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true }));
    await settle();
    expect(panel.contains(document.activeElement)).toBe(true);
    expect(document.activeElement?.getAttribute("data-testid")).not.toBe("outside-btn");
    // NOTE (/ship R2 residual): Radix's focus-RESTORE on close is
    // rAF-scheduled and happy-dom does not fire rAF in this harness
    // (probed: activeElement stays body ≥300ms after close, while
    // focus-in works). Restore is pinned by Radix's own suite; the
    // wall here pins focus-in and the trap for our shell wiring.
  });

  test("backdrop click closes; panel click does not", async () => {
    const { DialogShell } = await import("./dialog.tsx");
    let closes = 0;
    await render(
      mounted,
      <DialogShell title="Backdrop" testId="bd-modal" onClose={() => { closes += 1; }}>
        <button type="button" data-testid="bd-inside">Inside</button>
      </DialogShell>,
    );
    await settle();
    const panel = inDocument('[data-testid="bd-modal-panel"]') as HTMLElement;
    // Click inside the panel: must NOT dismiss.
    inDocument('[data-testid="bd-inside"]')!.dispatchEvent(
      new window.MouseEvent("click", { bubbles: true, cancelable: true }),
    );
    await settle();
    expect(closes).toBe(0);
    // Radix dismisses on pointerdown outside the content.
    const overlay = panel.parentElement?.querySelector('[data-slot="dialog-overlay"]') as HTMLElement | null;
    const target = overlay ?? document.body;
    target.dispatchEvent(new window.MouseEvent("pointerdown", { bubbles: true, cancelable: true }));
    target.dispatchEvent(new window.MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    target.dispatchEvent(new window.MouseEvent("click", { bubbles: true, cancelable: true }));
    await settle();
    expect(closes).toBeGreaterThan(0);
  });

  test("panelClassName overrides the panel and defaults are applied", async () => {
    const { DialogShell } = await import("./dialog.tsx");
    await render(
      mounted,
      <DialogShell title="Width" testId="width-modal" panelClassName="max-w-2xl" onClose={() => {}}>
        <p>body</p>
      </DialogShell>,
    );
    await settle();
    expect(inDocument('[data-testid="width-modal-panel"]')?.className).toContain("max-w-2xl");
    await render(
      mounted,
      <DialogShell title="Width" testId="width-modal" onClose={() => {}}>
        <p>body</p>
      </DialogShell>,
    );
    await settle();
    const panel = inDocument('[data-testid="width-modal-panel"]');
    expect(panel?.className).toContain("max-w-lg");
    expect(panel?.className).not.toContain("max-w-2xl");
  });
});
