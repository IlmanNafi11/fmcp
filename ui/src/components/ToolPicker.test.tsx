// Component tests for ToolPicker under bun + happy-dom (see
// dom-harness.tsx). Components are imported dynamically AFTER the
// DOM is installed; only type imports are static.
import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import type { PickerTool, ToolPickerProps } from "./ToolPicker";

import {
  act,
  installDom,
  mount,
  render,
  uninstallDom,
  unmount,
  type Mounted,
} from "./dom-harness";

let mounted: Mounted;

beforeEach(() => {
  installDom();
  mounted = mount();
});

afterEach(() => {
  unmount(mounted);
  uninstallDom();
});

const TOOLS: PickerTool[] = [{ name: "alpha" }, { name: "beta" }, { name: "gamma" }];

async function renderPicker(overrides: Partial<ToolPickerProps> = {}): Promise<ToolPickerProps> {
  const { ToolPicker } = await import("./ToolPicker.tsx");
  const props: ToolPickerProps = {
    tools: TOOLS,
    selected: new Set(["alpha"]),
    onToggle: () => {},
    onToggleMany: () => {},
    chips: [],
    onRemoveChip: () => {},
    testId: "picker",
    ...overrides,
  };
  await render(mounted, <ToolPicker {...props} />);
  return props;
}

function byTestId(id: string): HTMLElement {
  const el = mounted.container.querySelector(`[data-testid="${id}"]`);
  expect(el).not.toBeNull();
  return el as HTMLElement;
}

describe("ToolPicker", () => {
  test("select-all batches into ONE onToggleMany with only unselected names", async () => {
    const calls: Array<[string[], boolean]> = [];
    await renderPicker({
      onToggleMany: (names, checked) => { calls.push([names, checked]); },
    });
    byTestId("picker-select-all").click();
    expect(calls).toEqual([[["beta", "gamma"], true]]);
  });

  test("clear-visible batches selected names into one onToggleMany(false)", async () => {
    const calls: Array<[string[], boolean]> = [];
    await renderPicker({
      selected: new Set(["alpha", "beta"]),
      onToggleMany: (names, checked) => { calls.push([names, checked]); },
    });
    byTestId("picker-clear").click();
    expect(calls).toEqual([[["alpha", "beta"], false]]);
  });

  test("single toggle calls onToggle once with the tool name", async () => {
    const toggled: string[] = [];
    await renderPicker({ onToggle: (name) => { toggled.push(name); } });
    byTestId("picker-tool-beta").click();
    expect(toggled).toEqual(["beta"]);
  });

  test("search filter narrows select-all to visible tools only", async () => {
    const calls: Array<[string[], boolean]> = [];
    await renderPicker({
      onToggleMany: (names, checked) => { calls.push([names, checked]); },
    });
    const search = byTestId("picker-search") as HTMLInputElement;
    search.focus();
    // Simulate real typing: React's value tracker ignores a bare
    // `value=` assignment + input event (no change seen); the native
    // prototype setter per keystroke + InputEvent is what a browser
    // does and what React's onChange responds to (probed in happy-dom).
    const setter = Object.getOwnPropertyDescriptor(
      Object.getPrototypeOf(search),
      "value",
    )?.set;
    for (const ch of "amm") {
      search.dispatchEvent(new window.KeyboardEvent("keydown", { key: ch, bubbles: true }));
      if (setter) setter.call(search, search.value + ch);
      else search.value += ch;
      search.dispatchEvent(new window.InputEvent("input", { bubbles: true, data: ch }));
      search.dispatchEvent(new window.KeyboardEvent("keyup", { key: ch, bubbles: true }));
    }
    await act(async () => {});
    byTestId("picker-select-all").click();
    expect(calls).toEqual([[["gamma"], true]]);
  });

  test("chip remove button reports pattern and mode", async () => {
    const removed: Array<[string, string]> = [];
    await renderPicker({
      chips: [{ pattern: "get_*", mode: "exclude" }],
      onRemoveChip: (pattern, mode) => { removed.push([pattern, mode]); },
    });
    byTestId("picker-chip-remove-get_*").click();
    expect(removed).toEqual([["get_*", "exclude"]]);
  });

  test("empty tools render the empty hint, no select-all", async () => {
    await renderPicker({ tools: [], emptyHint: "Nothing here." });
    expect(byTestId("picker-empty").textContent).toContain("Nothing here.");
    expect(mounted.container.querySelector('[data-testid="picker-select-all"]')).toBeNull();
  });
});
