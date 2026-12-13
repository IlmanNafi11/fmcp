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

  test("panel carries dialog semantics: role + aria-modal + focus inside", async () => {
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
    // AT must treat the page behind the modal as inert.
    expect(panel?.getAttribute("aria-modal")).toBe("true");
    // And focus actually lands inside (focusable surface, not just role).
    expect(panel?.contains(document.activeElement)).toBe(true);
  });

  // /ship R4: Shift+Tab from the first focusable wraps to the last;
  // disabled controls are excluded from the trap edges.
  test("Shift+Tab wraps from first to last focusable inside the panel", async () => {
    const { DialogShell } = await import("./dialog.tsx");
    await render(
      mounted,
      <DialogShell title="Wrap" testId="wrap-modal" onClose={() => {}}>
        <button type="button" data-testid="wrap-first">First</button>
        <button type="button" data-testid="wrap-mid">Mid</button>
        <button type="button" data-testid="wrap-last">Last</button>
        <button type="button" data-testid="wrap-disabled" disabled>Disabled</button>
      </DialogShell>,
    );
    await settle();
    const first = inDocument('[data-testid="wrap-first"]') as HTMLElement;
    first.focus();
    first.dispatchEvent(
      new window.KeyboardEvent("keydown", { key: "Tab", code: "Tab", shiftKey: true, bubbles: true, cancelable: true }),
    );
    await settle();
    // Wrap target is the last tabbable in DOM order — the shell's
    // own Close button follows the children, so assert against the
    // panel's actual focusable list rather than one hard-coded id.
    const panel = inDocument('[data-testid="wrap-modal-panel"]') as HTMLElement;
    const tabbables = Array.from(
      panel.querySelectorAll<HTMLElement>("button:not([disabled])"),
    );
    expect(document.activeElement).toBe(tabbables[tabbables.length - 1]);
    expect(panel.contains(document.activeElement)).toBe(true);
  });

  // /ship R4: closing returns focus to the opener exactly once.
  // Radix's own restore never lands in this harness (probed: focus
  // stays on body ≥300ms after Escape-close), so DialogShell
  // restores itself on unmount — and this test pins that wiring.
  test("focus returns to the opener on close, exactly once", async () => {
    const { DialogShell } = await import("./dialog.tsx");
    let setOpenFn: (v: boolean) => void = () => {};
    function Harness() {
      const [open, setOpen] = useState(false);
      setOpenFn = setOpen;
      return (
        <div>
          <button type="button" data-testid="restore-opener">Open</button>
          {open ? (
            <DialogShell title="Restore" testId="restore-modal" onClose={() => setOpen(false)}>
              <button type="button" data-testid="restore-inside">Inside</button>
            </DialogShell>
          ) : null}
        </div>
      );
    }
    await render(mounted, <Harness />);
    await settle();
    const opener = inDocument('[data-testid="restore-opener"]') as HTMLElement;
    opener.focus();
    await act(async () => {
      setOpenFn(true);
    });
    await settle();
    expect(document.activeElement?.getAttribute("data-testid")).toBe("restore-inside");
    document.activeElement?.dispatchEvent(
      new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
    );
    await settle();
    expect(document.activeElement?.getAttribute("data-testid")).toBe("restore-opener");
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
    // NOTE: Radix's own focus-restore never lands in this harness
    // (probed) — DialogShell restores focus itself on unmount;
    // that behaviour is pinned by the restore test above.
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
