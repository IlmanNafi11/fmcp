// Created (one-time key) and View grants (read-only) dialogs
// (`design-project/docs/design/specs/virtual-keys.md` → Created surface /
// Blocks). bun + happy-dom; modules under test import after installDom().
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, test } from "bun:test";

import {
  act,
  installDom,
  mount,
  render,
  uninstallDom,
  unmount,
  type Mounted,
} from "../components/dom-harness";
import type { CreatedKey, KeyViewResponse } from "../api/virtual";

let mounted: Mounted;

// Install once per file: React's Scheduler may read window globals
// between tests; per-test isolation is the mount container.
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

async function settle(ms = 30): Promise<void> {
  await act(async () => {
    const { promise, resolve } = Promise.withResolvers<void>();
    setTimeout(resolve, ms);
    await promise;
  });
}

function stubClipboard(impl: (text: string) => Promise<void>): string[] {
  const written: string[] = [];
  Object.defineProperty(window.navigator, "clipboard", {
    value: {
      writeText: async (text: string) => {
        written.push(text);
        await impl(text);
      },
    },
    configurable: true,
  });
  return written;
}

const CREATED: CreatedKey = {
  id: "k-new",
  name: "Design ops",
  display_id: "fmk_…8b21",
  created_at: "2026-12-24T09:00:00Z",
  expires_at: "2027-03-24T09:00:00Z",
  revoked_at: null,
  last_used_at: null,
  status: "active",
  expiry_preset: "90d",
  created_by_email: "alan@example.com",
  rotation_count: 0,
  rotated_from_id: null,
  grants_summary: {
    server_ids: ["srv-a", "srv-b"],
    vmcp_ids: ["vm-1"],
    account_ids: [],
    scoped_rows: 0,
  },
  token: "fmk_test_00000000000000000000000000000000",
};

const VIEW: KeyViewResponse = {
  key: CREATED,
  servers: [
    {
      id: "srv-a",
      name: "Canva",
      slug: "canva",
      enabled: true,
      account_id: null,
      account_name: null,
      account_handle: null,
      tools: { all: true, include: [], exclude: [] },
    },
    {
      id: "srv-b",
      name: "Notion",
      slug: "notion",
      enabled: false,
      account_id: null,
      account_name: null,
      account_handle: null,
      tools: { all: false, include: ["search_*"], exclude: ["delete_*"] },
    },
    {
      id: "srv-gone",
      name: null,
      slug: null,
      enabled: false,
      account_id: null,
      account_name: null,
      account_handle: null,
      tools: { all: true, include: [], exclude: [] },
    },
  ],
  vmcps: [
    {
      id: "vm-1",
      name: "Design and docs",
      slug: "design",
      enabled: true,
      account_id: null,
      account_name: null,
      account_handle: null,
      tools: { all: false, include: ["search_*"], exclude: [] },
    },
  ],
};

describe("KeyCreatedDialog", () => {
  test("shows the spec copy, meta strip, warning, snippet and 540px surface", async () => {
    const { KeyCreatedDialog } = await import("./views/virtual-keys/KeyCreatedDialog.tsx");
    await render(mounted, <KeyCreatedDialog created={CREATED} onClose={() => {}} />);
    await settle();

    expect(byTestId("key-created-modal-panel")?.className).toContain("max-w-[540px]");
    expect(byTestId("key-created-modal-title")?.textContent).toBe("Virtual key created");
    expect(document.body.textContent).toContain("Key created. This is the only time it is shown.");
    expect(byTestId("key-created-token")?.textContent).toBe(CREATED.token);
    expect(byTestId("key-created-meta")?.textContent).toBe(
      "Design ops · expires 24 Mar 2027 · 2 servers · 1 virtual MCP",
    );
    expect(byTestId("key-created-warning")?.textContent).toContain(
      "You cannot see this key again",
    );
    expect(byTestId("key-created-warning")?.textContent).toContain(
      "The gateway stores only a hash. If you lose it, revoke this key and create a new one — there is no recovery.",
    );
    const snippet = byTestId("key-created-snippet")?.textContent ?? "";
    expect(snippet).toBe('--header "Authorization: Bearer $FMCP_KEY"');
    expect(snippet).not.toContain(CREATED.token);
    expect(document.body.textContent).toContain("Where the key goes");
    expect(byTestId("key-created-copy")?.textContent).toContain("Copy");
    expect(byTestId("key-created-close")?.textContent).toContain("Close");
    expect(byTestId("key-created-copy-close")?.textContent).toContain("Copy and close");
  });

  test("focus starts on Copy; Escape and scrim do not close until Copy is pressed", async () => {
    const { KeyCreatedDialog } = await import("./views/virtual-keys/KeyCreatedDialog.tsx");
    stubClipboard(async () => {});
    let closed = 0;
    await render(
      mounted,
      <KeyCreatedDialog
        created={CREATED}
        onClose={() => {
          closed += 1;
        }}
      />,
    );
    await settle();
    expect(document.activeElement?.getAttribute("data-testid")).toBe("key-created-copy");

    // Escape before any copy does not dismiss.
    document.activeElement?.dispatchEvent(
      new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
    );
    await settle();
    expect(closed).toBe(0);

    // Scrim pointerdown before any copy does not dismiss.
    const panel = byTestId("key-created-modal-panel") as HTMLElement;
    const overlay = panel.parentElement?.querySelector('[data-slot="dialog-overlay"]') as
      | HTMLElement
      | null;
    const target = overlay ?? document.body;
    target.dispatchEvent(new window.MouseEvent("pointerdown", { bubbles: true, cancelable: true }));
    target.dispatchEvent(new window.MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    target.dispatchEvent(new window.MouseEvent("click", { bubbles: true, cancelable: true }));
    await settle();
    expect(closed).toBe(0);

    // Copy once → dismissal is enabled and the live region announces it.
    byTestId("key-created-copy")!.click();
    await settle();
    expect(byTestId("key-created-copy")?.textContent).toContain("Copied");
    expect(byTestId("key-created-live")?.getAttribute("aria-live")).toBe("polite");
    expect(byTestId("key-created-live")?.textContent).toBe("Key copied");

    document.activeElement?.dispatchEvent(
      new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
    );
    await settle();
    expect(closed).toBe(1);
  });

  test("copy failure reports Copy failed for 2 s and keeps the token visible", async () => {
    const { KeyCreatedDialog } = await import("./views/virtual-keys/KeyCreatedDialog.tsx");
    stubClipboard(async () => {
      throw new Error("denied");
    });
    await render(mounted, <KeyCreatedDialog created={CREATED} onClose={() => {}} />);
    await settle();
    byTestId("key-created-copy")!.click();
    await settle();
    expect(byTestId("key-created-copy")?.textContent).toContain("Copy failed");
    expect(byTestId("key-created-live")?.textContent).toBe("Copy failed");
    expect(byTestId("key-created-token")?.textContent).toBe(CREATED.token);
    // The label resets after the 2 s window.
    await settle(2100);
    expect(byTestId("key-created-copy")?.textContent).toContain("Copy");
    expect(byTestId("key-created-copy")?.textContent).not.toContain("Copy failed");
  });

  test("Copy and close copies the token then dismisses; Close alone dismisses without copying", async () => {
    const { KeyCreatedDialog } = await import("./views/virtual-keys/KeyCreatedDialog.tsx");
    const written = stubClipboard(async () => {});
    let closed = 0;
    await render(
      mounted,
      <KeyCreatedDialog
        created={CREATED}
        onClose={() => {
          closed += 1;
        }}
      />,
    );
    await settle();
    byTestId("key-created-copy-close")!.click();
    await settle();
    expect(written).toEqual([CREATED.token]);
    expect(closed).toBe(1);

    // Close alone calls onClose and writes nothing.
    const written2 = stubClipboard(async () => {});
    await render(mounted, <KeyCreatedDialog created={CREATED} onClose={() => {}} />);
    await settle();
    byTestId("key-created-close")!.click();
    await settle();
    expect(written2).toEqual([]);
  });
});

describe("KeyGrantsViewDialog", () => {
  test("renders both blocks with names, reach and disabled/missing states", async () => {
    const { KeyGrantsViewDialog } = await import(
      "./views/virtual-keys/KeyGrantsViewDialog.tsx"
    );
    await render(
      mounted,
      <KeyGrantsViewDialog view={VIEW} onEdit={() => {}} onClose={() => {}} />,
    );
    await settle();

    expect(byTestId("key-view-modal-title")?.textContent).toBe("Design ops");
    expect(byTestId("key-view-server-count")?.textContent).toBe("3 targets");
    expect(byTestId("key-view-vmcp-count")?.textContent).toBe("1 target");

    // Server rows: all tools, include/exclude with disabled, and a stale
    // target kept as removed rather than vanishing.
    expect(byTestId("key-view-name-server-srv-a")?.textContent).toBe("Canva");
    expect(byTestId("key-view-reach-server-srv-a")?.textContent).toBe("All tools");
    expect(byTestId("key-view-name-server-srv-b")?.textContent).toBe("Notion");
    expect(byTestId("key-view-meta-server-srv-b")?.textContent).toBe("notion · disabled");
    expect(byTestId("key-view-reach-server-srv-b")?.textContent).toBe(
      "include search_* · exclude delete_*",
    );
    expect(byTestId("key-view-name-server-srv-gone")?.textContent).toBe("Removed target");
    expect(byTestId("key-view-meta-server-srv-gone")?.textContent).toBe(
      "No longer exists · removed",
    );
    // Virtual MCP row shows its endpoint and reach.
    expect(byTestId("key-view-name-vmcp-vm-1")?.textContent).toBe("Design and docs");
    expect(byTestId("key-view-meta-vmcp-vm-1")?.textContent).toBe("/mcp/design");
    expect(byTestId("key-view-reach-vmcp-vm-1")?.textContent).toBe("include search_*");
  });

  test("never issues a write: no fetch during render, Edit and Close call back", async () => {
    const { KeyGrantsViewDialog } = await import(
      "./views/virtual-keys/KeyGrantsViewDialog.tsx"
    );
    const calls: string[] = [];
    const origFetch = globalThis.fetch;
    Object.defineProperty(globalThis, "fetch", {
      value: async () => {
        calls.push("fetch");
        return { status: 404, ok: false, text: async () => "{}" };
      },
      configurable: true,
      writable: true,
    });
    try {
      let edits = 0;
      let closes = 0;
      await render(
        mounted,
        <KeyGrantsViewDialog
          view={VIEW}
          onEdit={() => {
            edits += 1;
          }}
          onClose={() => {
            closes += 1;
          }}
        />,
      );
      await settle();
      expect(calls).toEqual([]);
      byTestId("key-view-edit")!.click();
      await settle();
      expect(edits).toBe(1);
      byTestId("key-view-close")!.click();
      await settle();
      expect(closes).toBe(1);
    } finally {
      Object.defineProperty(globalThis, "fetch", {
        value: origFetch,
        configurable: true,
        writable: true,
      });
    }
  });
});

describe("KeyGrantsViewDialog account grants", () => {
  test("renders one row per account with account names and per-account tool reach", async () => {
    const { KeyGrantsViewDialog } = await import(
      "./views/virtual-keys/KeyGrantsViewDialog.tsx"
    );
    const view: KeyViewResponse = {
      key: CREATED,
      servers: [
        {
          id: "srv-a",
          name: "Canva",
          slug: "canva",
          enabled: true,
          account_id: "acc-work",
          account_name: "Canva work",
          account_handle: "k7m2p9x4",
          tools: { all: false, include: ["list_designs"], exclude: [] },
        },
        {
          id: "srv-a",
          name: "Canva",
          slug: "canva",
          enabled: true,
          account_id: "acc-personal",
          account_name: "Canva personal",
          account_handle: "q3w8r2t6",
          tools: { all: false, include: [], exclude: ["get_design"] },
        },
      ],
      vmcps: [
        {
          id: "vm-1",
          name: "Design and docs",
          slug: "design",
          enabled: true,
          account_id: "acc-work",
          account_name: "Canva work",
          account_handle: "k7m2p9x4",
          tools: { all: true, include: [], exclude: [] },
        },
      ],
    };
    await render(
      mounted,
      <KeyGrantsViewDialog view={view} onEdit={() => {}} onClose={() => {}} />,
    );
    await settle();

    expect(byTestId("key-view-server-count")?.textContent).toBe("2 targets");
    expect(byTestId("key-view-account-server-srv-a-acc-work")?.textContent).toBe(
      "Canva work · k7m2p9x4",
    );
    expect(byTestId("key-view-reach-server-srv-a-acc-work")?.textContent).toBe(
      "include list_designs",
    );
    expect(byTestId("key-view-account-server-srv-a-acc-personal")?.textContent).toBe(
      "Canva personal · q3w8r2t6",
    );
    expect(byTestId("key-view-reach-server-srv-a-acc-personal")?.textContent).toBe(
      "exclude get_design",
    );
    expect(byTestId("key-view-account-vmcp-vm-1-acc-work")?.textContent).toBe(
      "Canva work · k7m2p9x4",
    );
    expect(byTestId("key-view-reach-vmcp-vm-1-acc-work")?.textContent).toBe("All tools");
  });
});

