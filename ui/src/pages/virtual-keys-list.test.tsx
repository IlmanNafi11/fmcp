// Virtual Keys list surface (`design-project/docs/design/specs/virtual-keys.md`):
// empty states without a table head, the eight columns, the mask text with no
// copy control, search on name and label only, and the Actions menu visibility
// rules per key status.
// bun + happy-dom; modules under test import after installDom() (the repo
// harness exception: Radix and React read DOM globals at module load).
import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import type { VirtualKeyView } from "../api/virtual";
import { chipFit } from "./views/virtual-keys/chips";
import type { VirtualKeyRowHandlers } from "./views/virtual-keys/VirtualKeysList";
import {
  act,
  installDom,
  mount,
  render,
  uninstallDom,
  unmount,
  type Mounted,
} from "../components/dom-harness";

let mounted: Mounted;

beforeEach(() => {
  installDom();
  mounted = mount();
});

afterEach(() => {
  unmount(mounted);
  uninstallDom();
});

function byTestId(id: string): HTMLElement | null {
  return document.querySelector(`[data-testid="${id}"]`) as HTMLElement | null;
}

function rows(): HTMLElement[] {
  return Array.from(
    document.querySelectorAll('[data-testid="virtual-keys-table"] [data-testid="virtual-key-row"]'),
  ) as HTMLElement[];
}

async function settle(ms = 30): Promise<void> {
  await act(async () => {
    const { promise, resolve } = Promise.withResolvers<void>();
    setTimeout(resolve, ms);
    await promise;
  });
}

async function typeInto(id: string, text: string): Promise<void> {
  const input = byTestId(id) as HTMLInputElement;
  input.focus();
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")?.set;
  if (setter) setter.call(input, "");
  else input.value = "";
  input.dispatchEvent(new window.InputEvent("input", { bubbles: true }));
  await act(async () => {});
  for (const ch of text) {
    input.dispatchEvent(new window.KeyboardEvent("keydown", { key: ch, bubbles: true }));
    if (setter) setter.call(input, input.value + ch);
    else input.value += ch;
    input.dispatchEvent(new window.InputEvent("input", { bubbles: true, data: ch }));
    input.dispatchEvent(new window.KeyboardEvent("keyup", { key: ch, bubbles: true }));
    await act(async () => {});
  }
}

async function openMenu(id: string): Promise<void> {
  const trigger = byTestId(id);
  expect(trigger).not.toBeNull();
  await act(async () => {
    trigger!.click();
    trigger!.dispatchEvent(
      new window.PointerEvent("pointerdown", {
        bubbles: true,
        cancelable: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
      }),
    );
  });
  await settle(80);
}

async function closeMenu(): Promise<void> {
  await act(async () => {
    document.dispatchEvent(
      new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  });
  await settle(40);
}

function key(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: "k-1",
    name: "Design ops",
    display_id: "fmk_4f2a-0000-0000-0000-000000004f2a",
    created_at: "2026-12-12T08:00:00Z",
    expires_at: "2027-03-12T08:00:00Z",
    revoked_at: null,
    last_used_at: null,
    status: "active",
    expiry_preset: "90d",
    created_by_email: "alan@example.com",
    rotation_count: 0,
    rotated_from_id: null,
    grants_summary: { server_ids: ["srv-a", "srv-b"], vmcp_ids: ["vm-1"], scoped_rows: 0 },
    ...overrides,
  };
}

const SERVERS = [
  { id: "srv-a", name: "Canva" },
  { id: "srv-b", name: "Notion" },
  { id: "srv-c", name: "Linear" },
];
const VMCPS = [{ id: "vm-1", name: "Design and docs" }];

const noopHandlers = {
  onCreate: () => {},
  onViewGrants: () => {},
  onRotate: () => {},
  onEdit: () => {},
  onRevoke: () => {},
};

async function mountList(
  keys: Record<string, unknown>[],
  handlers: VirtualKeyRowHandlers = noopHandlers,
) {
  const modbed = await import("./views/virtual-keys/VirtualKeysList.tsx");
  await render(
    mounted,
    <modbed.VirtualKeysList
      keys={keys as unknown as VirtualKeyView[]}
      servers={SERVERS}
      vmcps={VMCPS}
      handlers={handlers}
      isPending={false}
      isError={false}
    />,
  );
  await settle();
  return modbed;
}

const FOUR = [
  key({
    id: "k-active",
    name: "Design ops",
    display_id: "fmk_0000-0000-0000-0000-000000004f2a",
    created_by_email: "product-team@example.com",
    rotation_count: 0,
  }),
  key({
    id: "k-rotated",
    name: "CI pipeline",
    display_id: "fmk_0000-0000-0000-0000-000000009c17",
    created_at: "2026-11-04T08:00:00Z",
    expires_at: null,
    expiry_preset: "never",
    created_by_email: "deploy-bot@example.com",
    rotation_count: 2,
    rotated_from_id: "k-0",
    grants_summary: { server_ids: ["srv-a", "srv-b", "srv-c"], vmcp_ids: [], scoped_rows: 0 },
  }),
  key({
    id: "k-legacy",
    name: "Legacy exporter",
    display_id: "fmk_0000-0000-0000-0000-000000007b03",
    status: "expired",
    created_at: "2026-06-18T08:00:00Z",
    expires_at: "2026-07-18T08:00:00Z",
    expiry_preset: null,
    created_by_email: null,
    grants_summary: { server_ids: ["srv-b"], vmcp_ids: ["vm-1"], scoped_rows: 0 },
  }),
  key({
    id: "k-revoked",
    name: "Laptop (old)",
    display_id: "fmk_0000-0000-0000-0000-000000002d90",
    status: "revoked",
    revoked_at: "2026-10-02T08:00:00Z",
    expires_at: "2026-10-02T08:00:00Z",
    created_at: "2026-09-02T08:00:00Z",
    grants_summary: { server_ids: ["srv-c"], vmcp_ids: [], scoped_rows: 0 },
  }),
];

describe("chipFit", () => {
  // Budgets from the 132px MCP-servers cell of `specs/virtual-keys.md`.
  // Widths are measured in Chrome: Shadcn-UI 62, GitHub 47, Canva 41,
  // `+1` 25 (14px padding around a 5.33px advance per character).
  test("shows every chip when the row fits", () => {
    expect(chipFit(["Canva", "Notion"], 132)).toEqual({ shown: ["Canva", "Notion"], extra: 0 });
    // Three short names need 136px (41 + 46 + 41 and two gaps), so the
    // cell keeps two and the badge counts the third.
    expect(chipFit(["Canva", "Notion", "Slack"], 132)).toEqual({
      shown: ["Canva", "Notion"],
      extra: 1,
    });
  });

  test("counts the rest when whole chips no longer fit", () => {
    // Shadcn-UI (62) + GitHub (47) + the +1 badge (25) and two gaps is
    // 146px, so one label shows and the badge carries the other two —
    // the row the console renders for a key with three servers.
    expect(chipFit(["Shadcn-UI", "GitHub", "Notion"], 132)).toEqual({
      shown: ["Shadcn-UI"],
      extra: 2,
    });
  });

  test("always keeps one chip rather than a bare overflow badge", () => {
    expect(chipFit(["Design and docs"], 60)).toEqual({ shown: ["Design and docs"], extra: 0 });
    expect(chipFit(["Design and docs", "Notion"], 60)).toEqual({
      shown: ["Design and docs"],
      extra: 1,
    });
  });
});

describe("VirtualKeysList", () => {
  test("empty list renders the spec empty state and no table head", async () => {
    await mountList([]);
    expect(byTestId("virtual-keys-empty")).not.toBeNull();
    expect(byTestId("virtual-keys-table")).toBeNull();
    expect(document.querySelector("th")).toBeNull();
    const body = document.body.textContent ?? "";
    expect(body).toContain("No virtual keys yet");
    expect(body).toContain("Create your first key");
    expect(body).toContain("A key is shown once, right after you create it.");
    expect(byTestId("virtual-keys-count")?.textContent?.replace(/\s+/g, " ").trim()).toBe("0 of 0");
    expect(byTestId("virtual-keys-count-badge")?.textContent).toBe("0");
    expect(byTestId("virtual-keys-sort")?.className).toContain("opacity-40");
  });

  test("empty state action calls onCreate", async () => {
    let created = 0;
    await mountList([], { ...noopHandlers, onCreate: () => (created += 1) });
    await act(async () => {
      byTestId("virtual-keys-empty-add")!.click();
    });
    expect(created).toBe(1);
  });

  test("four fixture rows render the eight columns and the mask has no copy control", async () => {
    await mountList(FOUR);
    expect(rows().length).toBe(4);
    const headers = Array.from(document.querySelectorAll("th")).map((th) =>
      (th.textContent ?? "").trim().toLowerCase(),
    );
    expect(headers).toEqual([
      "name",
      "key",
      "created",
      "expires",
      "status",
      "mcp servers",
      "virtual mcps",
      "actions",
    ]);
    expect(rows()[0].className).toContain("h-16");
    expect(byTestId("virtual-keys-count")?.textContent?.replace(/\s+/g, " ").trim()).toBe("4 of 4");

    const first = rows()[0];
    const mask = first.querySelector('[data-testid="virtual-key-row-mask"]');
    expect(mask?.textContent).toBe("fmk_••••••••••••4f2a");
    expect(first.querySelector('[data-testid="virtual-key-row-mask"] button')).toBeNull();
    expect(first.querySelector('[data-testid="virtual-key-row-mask"]')?.tagName).toBe("P");
    expect(first.textContent).not.toContain("fmk_0000-0000");
    expect(first.querySelector('[data-testid="virtual-key-row-meta"]')?.textContent).toBe(
      "product-team@example.com · not rotated",
    );
    expect(first.querySelector('[data-testid="virtual-key-row-created"]')?.textContent).toContain(
      "12 Dec",
    );
    expect(first.querySelector('[data-testid="virtual-key-row-created"]')?.textContent).toContain(
      "2026",
    );
    expect(first.querySelector('[data-testid="virtual-key-row-expires"]')?.textContent).toContain(
      "12 Mar",
    );
    expect(first.querySelector('[data-testid="virtual-key-row-expires"]')?.textContent).toContain(
      "2027",
    );
    expect(first.querySelector('[data-testid="virtual-key-row-status"]')?.textContent).toBe("Active");
    const chips = Array.from(
      first.querySelectorAll('[data-testid="virtual-key-row-servers"] [data-testid="virtual-key-grant-chip"]'),
    ).map((el) => el.textContent);
    expect(chips).toEqual(["Canva", "Notion"]);
    expect(first.querySelector('[data-testid="virtual-key-row-vmcps"]')?.textContent).toBe(
      "Design and docs",
    );

    const rotated = rows()[1];
    expect(rotated.querySelector('[data-testid="virtual-key-row-meta"]')?.textContent).toBe(
      "deploy-bot@example.com · rotated 2×",
    );
    expect(rotated.querySelector('[data-testid="virtual-key-row-expires"]')?.textContent).toContain(
      "Never",
    );
    expect(
      rotated.querySelector('[data-testid="virtual-key-row-servers"] [data-testid="virtual-key-grant-overflow"]')
        ?.textContent,
    ).toBe("+1");
    expect(rotated.querySelector('[data-testid="virtual-key-row-vmcps"]')?.textContent).toBe("None");

    const legacy = rows()[2];
    expect(legacy.querySelector('[data-testid="virtual-key-row-meta"]')?.textContent).toBe(
      "migration · no owner",
    );
    expect(legacy.querySelector('[data-testid="virtual-key-row-status"]')?.textContent).toBe(
      "Expired",
    );
    expect(legacy.getAttribute("data-status")).toBe("expired");

    const revoked = rows()[3];
    expect(revoked.querySelector('[data-testid="virtual-key-row-status"]')?.textContent).toBe(
      "Revoked",
    );
    expect(revoked.querySelector('[data-testid="virtual-key-row-name"]')?.className).toContain(
      "text-muted",
    );
  });

  test("search filters on name and label suffix and updates the count", async () => {
    await mountList(FOUR);
    await typeInto("virtual-keys-search", "9c17");
    await settle(60);
    expect(rows().length).toBe(1);
    expect(rows()[0].textContent).toContain("CI pipeline");
    expect(byTestId("virtual-keys-count")?.textContent?.replace(/\s+/g, " ").trim()).toBe("1 of 4");

    await typeInto("virtual-keys-search", "design");
    await settle(60);
    expect(rows().length).toBe(1);
    expect(rows()[0].textContent).toContain("Design ops");

    // A bullet mask string is never searchable.
    await typeInto("virtual-keys-search", "••••");
    await settle(60);
    expect(rows().length).toBe(0);
    expect(byTestId("virtual-keys-no-match")).not.toBeNull();
    expect(byTestId("virtual-keys-count")?.textContent?.replace(/\s+/g, " ").trim()).toBe("0 of 4");
  });

  test("Actions menu: Active row has View grants, Rotate <name> key, Edit, rule, Revoke", async () => {
    const seen: string[] = [];
    await mountList(FOUR, {
      ...noopHandlers,
      onViewGrants: () => seen.push("view"),
      onRotate: () => seen.push("rotate"),
      onEdit: () => seen.push("edit"),
      onRevoke: () => seen.push("revoke"),
    });
    const trigger = byTestId("virtual-key-actions-k-active");
    expect(trigger?.getAttribute("aria-label")).toBe("Actions for Design ops");
    await openMenu("virtual-key-actions-k-active");
    const menu = document.querySelector('[role="menu"]');
    expect(menu).not.toBeNull();
    expect(menu?.className).toContain("w-[212px]");
    const itemIds = Array.from(menu?.querySelectorAll('[role="menuitem"]') ?? []).map((el) =>
      el.getAttribute("data-testid"),
    );
    expect(itemIds).toEqual([
      "virtual-key-grants",
      "virtual-key-rotate",
      "virtual-key-edit",
      "virtual-key-revoke",
    ]);
    expect(byTestId("virtual-key-grants")?.textContent).toBe("View grants");
    expect(byTestId("virtual-key-rotate")?.textContent).toBe("Rotate Design ops key");
    expect(byTestId("virtual-key-edit")?.textContent).toBe("Edit");
    expect(byTestId("virtual-key-revoke")?.textContent).toBe("Revoke");
    expect(menu?.querySelector('[data-slot="dropdown-menu-separator"]')).not.toBeNull();
    await closeMenu();
  });

  test("Expired row menu drops Rotate and keeps View grants, Edit, Revoke", async () => {
    await mountList(FOUR);
    await openMenu("virtual-key-actions-k-legacy");
    const itemIds = Array.from(document.querySelectorAll('[role="menuitem"]')).map((el) =>
      el.getAttribute("data-testid"),
    );
    expect(itemIds).toEqual(["virtual-key-grants", "virtual-key-edit", "virtual-key-revoke"]);
    expect(byTestId("virtual-key-rotate")).toBeNull();
    await closeMenu();
  });

  test("Revoked row menu has View grants and Edit only, no rule", async () => {
    await mountList(FOUR);
    await openMenu("virtual-key-actions-k-revoked");
    const itemIds = Array.from(document.querySelectorAll('[role="menuitem"]')).map((el) =>
      el.getAttribute("data-testid"),
    );
    expect(itemIds).toEqual(["virtual-key-grants", "virtual-key-edit"]);
    expect(byTestId("virtual-key-revoke")).toBeNull();
    expect(document.querySelector('[data-slot="dropdown-menu-separator"]')).toBeNull();
    await closeMenu();
  });

  test("390px card renders the spec lines with shortened mask and labelled grant rows", async () => {
    const modbed = await import("./views/virtual-keys/VirtualKeysList.tsx");
    await render(
      mounted,
      <modbed.VirtualKeyCard
        row={FOUR[0] as unknown as VirtualKeyView}
        servers={SERVERS}
        vmcps={VMCPS}
        handlers={noopHandlers}
        pending={false}
      />,
    );
    await settle();
    const card = byTestId("virtual-key-card");
    expect(card).not.toBeNull();
    expect(card?.querySelector('[data-testid="virtual-key-row-mask"]')?.textContent).toBe(
      "fmk_••••…4f2a",
    );
    const text = (card?.textContent ?? "").toLowerCase();
    expect(text).toContain("created");
    expect(text).toContain("expires");
    expect(text).toContain("mcp servers");
    expect(text).toContain("virtual mcps");
    expect(card?.textContent).toContain("12 Dec");
    expect(card?.textContent).not.toContain("2026");
    const caps = Array.from(card?.querySelectorAll("span") ?? []).filter(
      (el) => el.textContent === "Created" || el.textContent === "MCP servers",
    );
    expect(caps.every((el) => el.className.includes("uppercase"))).toBe(true);
  });
});
