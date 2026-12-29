// Component tests for PageHeader under bun + happy-dom (see
// ../dom-harness.tsx). PageHeader is the top bar the Servers, Virtual
// MCP, Virtual Keys, Logs and Dashboard pages hand-rolled: a title with
// an optional count on the left and the page's search/action slot on the
// right, on the page's own root class string (audit 2026-12-27 C4/O1).
// These tests pin the anatomy, so a regression fails here as well as in
// the browser pixel diff.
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

function classes(el: Element | null | undefined): string[] {
  return ((el?.className as string | undefined) ?? "").split(/\s+/).filter(Boolean).sort();
}

const SERVERS_TITLE_CLASS = "text-xl/[28px] font-semibold tracking-[-0.3px] text-ink";

const COMPACT_TITLE_CLASSES = [
  "font-semibold",
  "sm:text-xl/[28px]",
  "sm:tracking-[-0.3px]",
  "text-ink",
  "text-lg/[24px]",
  "tracking-[-0.2px]",
].sort();

const SERVERS_TITLE_CLASSES = [
  "font-semibold",
  "text-ink",
  "text-xl/[28px]",
  "tracking-[-0.3px]",
].sort();

describe("PageHeader", () => {
  test("root class string, testid, title, count and right slot render as given", async () => {
    const { PageHeader } = await import("./PageHeader.tsx");
    await render(
      mounted,
      <PageHeader
        data-testid="servers-top-bar"
        className="flex h-16 shrink-0 items-center justify-between gap-3 border-b border-line px-4 md:px-8"
        title="Servers"
        titleClassName={SERVERS_TITLE_CLASS}
        count="4 of 4"
        countTestId="servers-count"
      >
        <button type="button" data-testid="servers-add">
          Add
        </button>
      </PageHeader>,
    );
    const header = byTestId("servers-top-bar");
    expect(classes(header)).toEqual(
      [
        "border-b",
        "border-line",
        "flex",
        "gap-3",
        "h-16",
        "items-center",
        "justify-between",
        "md:px-8",
        "px-4",
        "shrink-0",
      ].sort(),
    );
    const count = byTestId("servers-count");
    expect(count?.textContent).toBe("4 of 4");
    expect(classes(count)).toEqual(["text-[13px]/[18px]", "text-faint"].sort());
    expect(byTestId("servers-add")?.textContent).toBe("Add");
    const groups = [...(header?.children ?? [])];
    expect(groups.length).toBe(2);
    expect(classes(groups[0])).toEqual(["flex", "gap-2.5", "items-baseline", "min-w-0"].sort());
    expect(classes(groups[1])).toEqual(["flex", "gap-2", "items-center", "sm:gap-3"].sort());
    expect(groups[0].querySelector("h1")?.textContent).toBe("Servers");
    expect(classes(groups[0].querySelector("h1"))).toEqual(SERVERS_TITLE_CLASSES);
    expect(groups[1].querySelector('[data-testid="servers-add"]')).not.toBeNull();
  });

  test("the compact pages get the shared title type and Servers passes its 28px one", async () => {
    const { PageHeader } = await import("./PageHeader.tsx");
    await render(
      mounted,
      <>
        <PageHeader className="flex" title="Logs" count="0 of 0" />
        <PageHeader className="flex" title="Servers" titleClassName={SERVERS_TITLE_CLASS} />
      </>,
    );
    const [compact, servers] = [...document.querySelectorAll("h1")];
    expect(compact?.textContent).toBe("Logs");
    expect(classes(compact)).toEqual(COMPACT_TITLE_CLASSES);
    expect(servers?.textContent).toBe("Servers");
    expect(classes(servers)).toEqual(SERVERS_TITLE_CLASSES);
  });

  test("a page with no count renders the heading alone before the right slot", async () => {
    const { PageHeader } = await import("./PageHeader.tsx");
    await render(mounted, <PageHeader className="flex" title="Dashboard" />);
    expect(document.querySelectorAll("span").length).toBe(0);
    const header = document.querySelector("header");
    expect(header?.children.length).toBe(2);
    expect(header?.children[0].tagName).toBe("H1");
    expect(header?.children[0].textContent).toBe("Dashboard");
  });

  test("countAriaLive is forwarded to the count span (Logs turns it off)", async () => {
    const { PageHeader } = await import("./PageHeader.tsx");
    await render(
      mounted,
      <PageHeader
        className="flex"
        title="Logs"
        count="3 events"
        countTestId="logs-count"
        countAriaLive="off"
      />,
    );
    expect(byTestId("logs-count")?.getAttribute("aria-live")).toBe("off");
  });
});
