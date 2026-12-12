// Component tests for DialogShell under bun + happy-dom (see
// ../dom-harness.tsx). The shell is the retired hand-rolled Modal's
// drop-in replacement: same testids, Radix-grade dismissal. Radix
// portals render into document.body, outside the mount container.
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, test } from "bun:test";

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
});
