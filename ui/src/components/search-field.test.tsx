// Component tests for SearchField under bun + happy-dom (see
// ../dom-harness.tsx). The component is the one search box of the console
// top bars and the catalog dialog: five pages and the dialog hand-rolled
// the same icon + 240x36 input + focus ring (audit 2026-12-27 C4). These
// tests pin the anatomy, the two sizing variants and the ref the Logs
// no-match action focuses, so a regression fails here as well as in the
// browser geometry drives.
//
// Imports are dynamic on purpose: components load after the DOM exists.
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, test } from "bun:test";

import { act, installDom, mount, render, uninstallDom, unmount, type Mounted } from "./dom-harness";

let mounted: Mounted;

// Install ONCE per file (same reason as empty-state.test.tsx).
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

/** Type one character at a time, the recipe the page tests use (React's change plugin). */
async function typeInto(input: HTMLInputElement, text: string): Promise<void> {
  input.focus();
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")?.set;
  await act(async () => {
    if (setter) setter.call(input, "");
    else input.value = "";
    input.dispatchEvent(new window.InputEvent("input", { bubbles: true }));
  });
  for (const ch of text) {
    input.dispatchEvent(new window.KeyboardEvent("keydown", { key: ch, bubbles: true }));
    if (setter) setter.call(input, input.value + ch);
    else input.value += ch;
    input.dispatchEvent(new window.InputEvent("input", { bubbles: true, data: ch }));
    input.dispatchEvent(new window.KeyboardEvent("keyup", { key: ch, bubbles: true }));
    await act(async () => {});
  }
}

const HEADER_INPUT = [
  "bg-glass",
  "border",
  "border-line",
  "focus-visible:border-white/24",
  "focus-visible:outline-none",
  "focus-visible:ring-2",
  "focus-visible:ring-ring/40",
  "h-9",
  "pl-9",
  "placeholder:text-faint",
  "pr-3",
  "rounded-lg",
  "text-[13px]",
  "text-ink",
  "w-[240px]",
];

const DIALOG_INPUT = [
  "bg-glass",
  "border",
  "border-line",
  "focus-visible:border-white/24",
  "focus-visible:outline-none",
  "focus-visible:ring-2",
  "focus-visible:ring-ring/40",
  "h-10",
  "pl-9",
  "placeholder:text-faint",
  "pr-3",
  "rounded-lg",
  "sm:h-9",
  "text-[13px]",
  "text-ink",
  "w-full",
];

const ICON = [
  "-translate-y-1/2",
  "absolute",
  "left-3",
  "lucide",
  "lucide-search",
  "pointer-events-none",
  "size-3.5",
  "text-faint",
  "top-1/2",
];

describe("SearchField", () => {
  test("header variant is the 240x36 search box, hidden below sm", async () => {
    const { SearchField } = await import("./SearchField.tsx");
    await render(
      mounted,
      <SearchField
        value=""
        onChange={() => {}}
        testId="servers-search"
        ariaLabel="Search servers"
        placeholder="Search servers"
      />,
    );
    const input = byTestId("servers-search") as HTMLInputElement | null;
    expect(input).not.toBeNull();
    expect(input?.tagName.toLowerCase()).toBe("input");
    expect(input?.getAttribute("type")).toBe("search");
    expect(input?.getAttribute("aria-label")).toBe("Search servers");
    expect(input?.getAttribute("placeholder")).toBe("Search servers");
    expect(classes(input)).toEqual(HEADER_INPUT);
    const wrapper = input?.parentElement;
    expect(classes(wrapper)).toEqual(["hidden", "relative", "sm:block"]);
    const icon = wrapper?.querySelector("svg");
    expect(icon).not.toBeNull();
    expect(icon?.getAttribute("aria-hidden")).toBe("true");
    expect(classes(icon)).toEqual(ICON);
  });

  test("dialog variant fills its column, 40px on mobile and 36px from sm", async () => {
    const { SearchField } = await import("./SearchField.tsx");
    await render(
      mounted,
      <SearchField
        variant="dialog"
        value=""
        onChange={() => {}}
        testId="catalog-search"
        ariaLabel="Search catalog"
        placeholder="Search 0 servers"
      />,
    );
    const input = byTestId("catalog-search");
    expect(classes(input)).toEqual(DIALOG_INPUT);
    expect(classes(input?.parentElement)).toEqual(["relative", "shrink-0"]);
  });

  test("leadingClassName swaps only the leading", async () => {
    const { SearchField } = await import("./SearchField.tsx");
    await render(
      mounted,
      <SearchField
        value=""
        onChange={() => {}}
        testId="logs-search"
        ariaLabel="Search messages"
        placeholder="Search messages…"
        leadingClassName="text-[13px]/[18px]"
      />,
    );
    const got = classes(byTestId("logs-search"));
    expect(got).toEqual(
      [...HEADER_INPUT.filter((token) => token !== "text-[13px]"), "text-[13px]/[18px]"].sort(),
    );
  });

  test("typing reports the value, not the event", async () => {
    const { SearchField } = await import("./SearchField.tsx");
    const seen: string[] = [];
    await render(
      mounted,
      <SearchField
        value=""
        onChange={(value) => seen.push(value)}
        testId="servers-search"
        ariaLabel="Search servers"
        placeholder="Search servers"
      />,
    );
    await typeInto(byTestId("servers-search") as HTMLInputElement, "echo");
    expect(seen).toEqual(["e", "c", "h", "o"]);
  });

  test("inputRef points at the input", async () => {
    const { SearchField } = await import("./SearchField.tsx");
    const { createRef } = await import("react");
    const ref = createRef<HTMLInputElement>();
    await render(
      mounted,
      <SearchField
        value=""
        onChange={() => {}}
        testId="logs-search"
        ariaLabel="Search messages"
        placeholder="Search messages…"
        inputRef={ref}
      />,
    );
    expect(ref.current).toBe(byTestId("logs-search") as HTMLInputElement);
  });
});
