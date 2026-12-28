// Component tests for EmptyState under bun + happy-dom (see
// ../dom-harness.tsx). The component is the one empty/no-match body for
// the Servers, Virtual MCP, Virtual Keys and Logs lists: the four pages
// hand-rolled the same 64px tile + 24px line + 20/8/24/16 spacer body
// (audit 2026-12-27 C4/O1). These tests pin that anatomy, so a layout
// regression fails here as well as in the browser pixel diff.
//
// Imports are dynamic on purpose: components load after the DOM exists.
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, test } from "bun:test";

import {
  installDom,
  mount,
  render,
  uninstallDom,
  unmount,
  type Mounted,
} from "./dom-harness";

let mounted: Mounted;

// Install ONCE per file (same reason as ui/dialog.test.tsx: React's
// Scheduler reads `window.event` from pending work between tests).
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

function byTestId(id: string): HTMLElement | null {
  return document.querySelector(`[data-testid="${id}"]`) as HTMLElement | null;
}

/**
 * Sorted class tokens: `cn()` merges through tailwind-merge, which
 * reorders the output, so assertions compare the set of utilities.
 */
function classes(el: Element | null | undefined): string[] {
  return ((el?.className as string | undefined) ?? "").split(/\s+/).filter(Boolean).sort();
}

describe("EmptyState", () => {
  test("icon renders inside the 64px rounded tile", async () => {
    const { EmptyState } = await import("./EmptyState.tsx");
    const { KeyRound } = await import("lucide-react");
    await render(
      mounted,
      <EmptyState
        title="No virtual keys yet"
        description="Create a key."
        icon={<KeyRound data-testid="key-glyph" className="size-7" />}
        data-testid="empty"
      />,
    );
    const iconTile = byTestId("empty")?.querySelector<HTMLElement>('[data-slot="empty-state-tile"]');
    expect(iconTile).not.toBeNull();
    expect(classes(iconTile)).toEqual([
      "bg-glass",
      "border",
      "border-line",
      "flex",
      "items-center",
      "justify-center",
      "rounded-2xl",
      "shrink-0",
      "size-16",
    ]);
    expect(byTestId("key-glyph")?.parentElement).toBe(iconTile);
  });

  test("without an icon no tile renders", async () => {
    const { EmptyState } = await import("./EmptyState.tsx");
    await render(mounted, <EmptyState title="No rows" data-testid="empty" />);
    expect(byTestId("empty")?.querySelector('[data-slot="empty-state-tile"]')).toBeNull();
  });

  test("title, body, action and hint keep the 20/8/24/16 rhythm", async () => {
    const { EmptyState } = await import("./EmptyState.tsx");
    await render(
      mounted,
      <EmptyState
        title="No events yet"
        description="Time, level, server."
        action={<button type="button">Create</button>}
        hint="Logs are kept for 30 days, then dropped."
        data-testid="empty"
      />,
    );
    const root = byTestId("empty");
    const spacers = [...(root?.querySelectorAll('[data-slot="empty-state-spacer"]') ?? [])];
    expect(spacers.map((spacer) => classes(spacer))).toEqual([
      ["h-5", "shrink-0"],
      ["h-2", "shrink-0"],
      ["h-6", "shrink-0"],
      ["h-4", "shrink-0"],
    ]);
    // Reading order: title spacer, title, spacer, body, spacer, action, spacer, hint.
    expect([...(root?.children ?? [])].map((el) => el.tagName.toLowerCase())).toEqual([
      "div",
      "h2",
      "div",
      "p",
      "div",
      "button",
      "div",
      "p",
    ]);
    const heading = root?.querySelector("h2");
    expect(heading?.textContent).toBe("No events yet");
    expect(classes(heading)).toEqual(["font-semibold", "text-base/[24px]", "text-ink"]);
    expect(classes(root?.querySelector("p"))).toEqual([
      "max-w-[300px]",
      "sm:max-w-[360px]",
      "text-[13px]/[20px]",
      "text-muted",
    ]);
    expect(root?.querySelector("p:last-child")?.textContent).toBe(
      "Logs are kept for 30 days, then dropped.",
    );
    expect(classes(root?.querySelector("p:last-child"))).toEqual([
      "flex",
      "gap-1.5",
      "items-center",
      "text-faint",
      "text-xs/[16px]",
    ]);
    expect(root?.querySelector("button")?.textContent).toBe("Create");
  });

  test("margins layout is the centred body Servers and Virtual MCP keep", async () => {
    const { EmptyState } = await import("./EmptyState.tsx");
    const { Info } = await import("lucide-react");
    await render(
      mounted,
      <EmptyState
        layout="margins"
        icon={<span className="size-7" />}
        tileClassName="gap-1.5 text-faint"
        title="No servers yet"
        description="Connect your first server."
        bodyClassName="sm:w-[340px]"
        action={<button type="button" className="mt-6">Add</button>}
        hint={
          <>
            <Info className="size-3 shrink-0" aria-hidden="true" />
            Servers added here become available to every virtual key.
          </>
        }
        data-testid="servers-empty"
      />,
    );
    const root = byTestId("servers-empty");
    expect(classes(root)).toEqual(
      [
        "flex",
        "flex-1",
        "flex-col",
        "items-center",
        "justify-center",
        "px-4",
        "py-12",
        "text-center",
        "sm:py-16",
      ].sort(),
    );
    // No spacer divs: the margins layout spaces blocks with mt-*.
    expect(root?.querySelectorAll('[data-slot="empty-state-spacer"]').length).toBe(0);
    const tile = root?.querySelector('[data-slot="empty-state-tile"]');
    expect(classes(tile)).toContain("gap-1.5");
    expect(classes(tile)).toContain("text-faint");
    expect(classes(tile)).toContain("size-16");
    const heading = root?.querySelector("h2");
    expect(classes(heading)).toContain("mt-5");
    const body = root?.querySelector("p");
    for (const token of [
      "mt-2",
      "w-[300px]",
      "max-w-full",
      "sm:w-[340px]",
      "text-[13px]/[20px]",
      "text-muted",
    ]) {
      expect(classes(body)).toContain(token);
    }
    const hint = root?.querySelector("p:last-child");
    for (const token of [
      "mt-4",
      "flex",
      "items-center",
      "gap-1.5",
      "text-xs/[16px]",
      "text-faint",
    ]) {
      expect(classes(hint)).toContain(token);
    }
  });

  test("the spacers layout puts the 16px spacer between action and hint", async () => {
    const { EmptyState } = await import("./EmptyState.tsx");
    const { Lock } = await import("lucide-react");
    await render(
      mounted,
      <EmptyState
        icon={<span className="size-7" />}
        title="No virtual keys yet"
        description="Create a key."
        action={<button type="button">Create</button>}
        hint={
          <>
            <Lock className="size-3 shrink-0" aria-hidden="true" />
            A key is shown once, right after you create it.
          </>
        }
        data-testid="virtual-keys-empty"
      />,
    );
    const root = byTestId("virtual-keys-empty");
    const spacers = [...(root?.querySelectorAll('[data-slot="empty-state-spacer"]') ?? [])];
    expect(spacers.map((spacer) => classes(spacer))).toEqual([
      ["h-5", "shrink-0"],
      ["h-2", "shrink-0"],
      ["h-6", "shrink-0"],
      ["h-4", "shrink-0"],
    ]);
    expect([...(root?.children ?? [])].map((el) => el.tagName.toLowerCase())).toEqual([
      "div",
      "div",
      "h2",
      "div",
      "p",
      "div",
      "button",
      "div",
      "p",
    ]);
    const hint = root?.querySelector("p:last-child");
    for (const token of ["flex", "items-center", "gap-1.5", "text-xs/[16px]", "text-faint"]) {
      expect(classes(hint)).toContain(token);
    }
  });

  test("hintClassName replaces the hint's type size only", async () => {
    const { EmptyState } = await import("./EmptyState.tsx");
    await render(
      mounted,
      <EmptyState
        title="No events yet"
        hint="Logs are kept for 30 days, then dropped."
        hintClassName="text-[11px]/[16px]"
        data-testid="logs-empty"
      />,
    );
    const hint = byTestId("logs-empty")?.querySelector("p:last-child");
    expect(classes(hint)).toEqual([
      "flex",
      "gap-1.5",
      "items-center",
      "text-[11px]/[16px]",
      "text-faint",
    ]);
  });

  test("the root keeps the caller's testid and the 390px layout", async () => {
    const { EmptyState } = await import("./EmptyState.tsx");
    await render(
      mounted,
      <EmptyState title="No events yet" className="flex-1" data-testid="logs-empty" />,
    );
    const root = byTestId("logs-empty");
    expect(root?.getAttribute("data-slot")).toBe("empty-state");
    const tokens = classes(root);
    for (const token of [
      "flex-1",
      "flex",
      "flex-col",
      "items-center",
      "px-4",
      "pb-11",
      "pt-12",
      "text-center",
      "sm:justify-center",
      "sm:py-10",
    ]) {
      expect(tokens).toContain(token);
    }
  });
});
