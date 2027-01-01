// Create/Edit virtual key dialog (`design-project/docs/design/specs/
// virtual-keys.md` → Create surface): 560px surface, Name + Expires
// select with exactly four presets, two independent grant blocks with
// tri-state select-all, the live reach summary, empty-grant validation,
// and the one-payload create/edit mapping that keeps stored scoped grants
// of a kept target.
// bun + happy-dom; modules under test import after installDom() (the repo
// harness exception: Radix and React read DOM globals at module load).
import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import {
  act,
  installDom,
  mount,
  render,
  uninstallDom,
  unmount,
  type Mounted,
} from "../components/dom-harness";
import type { KeyFormPayload, KeyServerOption } from "./views/virtual-keys/KeyFormDialog";
import type { StoredGrant } from "../api/virtual";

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

async function settle(ms = 30): Promise<void> {
  await act(async () => {
    const { promise, resolve } = Promise.withResolvers<void>();
    setTimeout(resolve, ms);
    await promise;
  });
}

async function click(id: string): Promise<void> {
  const el = byTestId(id);
  expect(el).not.toBeNull();
  await act(async () => {
    el!.click();
  });
  await settle();
}

async function typeInto(id: string, text: string): Promise<void> {
  const input = byTestId(id) as HTMLInputElement | HTMLTextAreaElement;
  input.focus();
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")?.set;
  await act(async () => {
    if (setter) setter.call(input, "");
    else input.value = "";
    input.dispatchEvent(new window.InputEvent("input", { bubbles: true }));
  });
  await act(async () => {});
  for (const ch of text) {
    input.dispatchEvent(new window.KeyboardEvent("keydown", { key: ch, bubbles: true }));
    if (setter) setter.call(input, input.value + ch);
    else input.value += ch;
    input.dispatchEvent(new window.InputEvent("input", { bubbles: true, data: ch }));
    input.dispatchEvent(new window.KeyboardEvent("keyup", { key: ch, bubbles: true }));
    await act(async () => {});
  }
  await settle();
}

const SERVERS = [
  {
    id: "srv-canva",
    slug: "canva",
    name: "Canva",
    enabled: true,
    iconUrl: null,
    transport: "streamable_http" as const,
    authMode: "none" as const,
    toolCount: 24,
  },
  {
    id: "srv-linear",
    slug: "linear",
    name: "Linear",
    enabled: false,
    iconUrl: "https://cdn.example/linear.svg",
    transport: "streamable_http" as const,
    authMode: "oauth2_code" as const,
    toolCount: 18,
  },
];

const MULTI_SERVERS: KeyServerOption[] = [
  {
    ...SERVERS[0],
    accounts: [
      {
        id: "acc-work",
        name: "Canva work",
        handle: "k7m2p9x4",
        is_primary: true,
        enabled: true,
        status: "connected",
      },
      {
        id: "acc-personal",
        name: "Canva personal",
        handle: "q3w8r2t6",
        is_primary: false,
        enabled: true,
        status: "connected",
      },
    ],
  },
  SERVERS[1],
];

const VMCPS = [
  { id: "vm-design", slug: "design", name: "Design and docs", enabled: true, toolCount: 41 },
  { id: "vm-ops", slug: "ops", name: "Ops", enabled: true, toolCount: 7 },
];

type FormModule = typeof import("./views/virtual-keys/KeyFormDialog.tsx");

async function mountDialog(
  modules: FormModule,
  props: Partial<Parameters<FormModule["KeyFormDialog"]>[0]> = {},
): Promise<{ payloads: KeyFormPayload[]; closed: number }> {
  const payloads: KeyFormPayload[] = [];
  let closed = 0;
  await render(
    mounted,
    <modules.KeyFormDialog
      mode={props.mode ?? "create"}
      initial={props.initial ?? modules.blankKeyForm()}
      servers={props.servers ?? SERVERS}
      vmcps={props.vmcps ?? VMCPS}
      storedGrants={props.storedGrants}
      currentExpiresAt={props.currentExpiresAt}
      pending={props.pending ?? false}
      error={props.error ?? null}
      onSubmit={(payload) => payloads.push(payload)}
      onClose={() => {
        closed += 1;
      }}
    />,
  );
  await settle(60);
  return { payloads, closed };
}

describe("KeyFormDialog", () => {
  test("Create dialog renders the spec order and tab order at 560px", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    await mountDialog(modules);

    expect(byTestId("key-form-modal-panel")?.className).toContain("max-w-[560px]");
    expect(byTestId("key-form-modal-title")?.textContent).toBe("Create virtual key");
    expect(byTestId("key-form-subtitle")?.textContent).toBe(
      "Name the key, choose how long it lives, then grant accounts and tools per account.",
    );

    const blocks = Array.from(
      document.querySelectorAll('[data-testid^="key-form-block-"]'),
    ).map((el) => el.getAttribute("data-testid"));
    expect(blocks).toEqual(["key-form-block-server", "key-form-block-vmcp"]);

    expect(byTestId("key-form-server-count")?.textContent).toBe("0 of 2 selected");
    expect(byTestId("key-form-vmcp-count")?.textContent).toBe("0 of 2 selected");
    // Server rows carry a brand tile; VMCP rows do not.
    expect(byTestId("key-form-server-tile-srv-canva")).not.toBeNull();
    expect(byTestId("key-form-server-tile-srv-linear")).not.toBeNull();
    expect(byTestId("key-form-vmcp-tile-vm-design")).toBeNull();
    // Server meta merges transport and auth; a disabled target appends
    // `· disabled`; a virtual MCP meta is its `/mcp/<slug>` endpoint.
    expect(byTestId("key-form-meta-server-srv-linear")?.textContent).toBe(
      "Streamable HTTP · OAuth account · disabled",
    );
    expect(byTestId("key-form-meta-server-srv-canva")?.textContent).toBe(
      "Streamable HTTP · No auth",
    );
    expect(byTestId("key-form-meta-vmcp-vm-design")?.textContent).toBe("/mcp/design");

    // Tab order: name, expires, select all servers, server rows, select all
    // virtual MCPs, virtual MCP rows, Cancel, Create key.
    const order = Array.from(
      document.querySelectorAll(
        "input, button, [role='combobox'], [role='checkbox']",
      ),
    )
      .filter((el) => {
        const t = el as HTMLElement;
        return (
          !t.hasAttribute("disabled") &&
          (t.tagName === "INPUT" ||
            t.getAttribute("role") === "combobox" ||
            t.getAttribute("role") === "checkbox" ||
            t.getAttribute("data-testid")?.startsWith("key-form-"))
        );
      })
      .map((el) => {
        const t = el as HTMLElement;
        return (
          t.getAttribute("aria-label") ??
          t.getAttribute("data-testid") ??
          t.getAttribute("id") ??
          ""
        );
      })
      .filter((id) => id.length > 0 && !id.includes("modal"));
    expect(order.slice(0, 10)).toEqual([
      "key-form-name",
      "key-form-expires",
      "Select all MCP servers",
      "Grant Canva",
      "Grant Linear",
      "Select all virtual MCPs",
      "Grant Design and docs",
      "Grant Ops",
      "key-form-cancel",
      "key-form-submit",
    ]);

    // Exactly the four Straye expiry options and no date input.
    await click("key-form-expires");
    const items = Array.from(document.querySelectorAll('[data-testid^="key-form-expires-"]'))
      .map((el) => el.textContent?.trim())
      .filter((label): label is string => label !== undefined && label.length > 0);
    expect(items).toEqual(["30 days", "90 days", "1 year", "Never"]);
    expect(document.querySelector('input[type="date"]')).toBeNull();
    expect(byTestId("key-form-submit")?.textContent).toContain("Create key");
  });

  test("clearing both blocks surfaces the empty-grant message and keeps the dialog open", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    const { payloads, closed } = await mountDialog(modules, {
      initial: {
        name: "Design ops",
        expiry: "90d",
        serverIds: ["srv-canva"],
        vmcpIds: ["vm-design"],
      },
    });
    // Both blocks start partially ticked (mixed); a mixed select-all ticks
    // every row, a second click clears the block.
    await click("key-form-select-all-server");
    expect(byTestId("key-form-server-count")?.textContent).toBe("2 of 2 selected");
    await click("key-form-select-all-server");
    await click("key-form-select-all-vmcp");
    await click("key-form-select-all-vmcp");
    expect(byTestId("key-form-server-count")?.textContent).toBe("0 of 2 selected");
    expect(byTestId("key-form-vmcp-count")?.textContent).toBe("0 of 2 selected");

    await click("key-form-submit");
    expect(byTestId("key-form-grants-error")?.textContent).toBe(
      "Grant at least one server or virtual MCP.",
    );
    expect(byTestId("key-form-modal-panel")).not.toBeNull();
    expect(payloads).toEqual([]);
    expect(closed).toBe(0);
  });

  test("summary numbers update independently as servers and endpoints are ticked", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    await mountDialog(modules);
    expect(byTestId("key-form-summary")).toBeNull();

    await click("key-form-grant-server-srv-canva");
    expect(byTestId("key-form-summary")?.textContent).toBe(
      "This key reaches 24 tools directly.",
    );
    await click("key-form-grant-vmcp-vm-design");
    expect(byTestId("key-form-summary")?.getAttribute("aria-live")).toBe("polite");
    expect(byTestId("key-form-summary")?.textContent).toBe(
      "A server and a virtual MCP that exposes it are both granted: this key reaches 41 tools through the endpoint, or 24 directly.",
    );
    await click("key-form-grant-server-srv-linear");
    expect(byTestId("key-form-summary")?.textContent).toBe(
      "A server and a virtual MCP that exposes it are both granted: this key reaches 41 tools through the endpoint, or 42 directly.",
    );
  });

  test("create emits all grants for ticked targets in one payload", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    const { payloads } = await mountDialog(modules);
    await typeInto("key-form-name", "  Design ops  ");
    await click("key-form-grant-server-srv-canva");
    await click("key-form-grant-vmcp-vm-design");
    await click("key-form-expires");
    await click("key-form-expires-90d");
    // Selected count and tri-state: one of two in a block is mixed.
    expect(byTestId("key-form-server-count")?.textContent).toBe("1 of 2 selected");
    expect(byTestId("key-form-select-all-server")?.getAttribute("data-state")).toBe(
      "indeterminate",
    );

    await click("key-form-submit");
    expect(payloads).toEqual([
      {
        name: "Design ops",
        expiry_preset: "90d",
        grants: [
          { target_kind: "server", target_id: "srv-canva", server_id: "srv-canva", mode: "all" },
          { target_kind: "vmcp", target_id: "vm-design", mode: "all" },
        ],
      },
    ]);
  });

  test("edit keeps the stored scoped rows of a kept target and emits all for a new one", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    const storedGrants = [
      { target: { Server: "srv-canva" }, server_id: "srv-canva", tool_pattern: "search_*", mode: "include" as const },
      { target: { Server: "srv-canva" }, server_id: "srv-canva", tool_pattern: "delete_*", mode: "exclude" as const },
      { target: { Vmcp: "vm-design" }, tool_pattern: null, mode: "all" as const },
    ];
    const { payloads } = await mountDialog(modules, {
      mode: "edit",
      initial: modules.keyFormFromDetail(
        {
          id: "k1",
          name: "Design ops",
          display_id: "fmk_…4f2a",
          created_at: "2026-12-10T08:00:00Z",
          expires_at: "2027-03-10T08:00:00Z",
          revoked_at: null,
          last_used_at: null,
          status: "active",
          expiry_preset: "90d",
          created_by_email: "alan@example.com",
          rotation_count: 0,
          rotated_from_id: null,
          grants_summary: {
            server_ids: ["srv-canva"],
            vmcp_ids: ["vm-design"],
            account_ids: [],
            scoped_rows: 2,
          },
        },
        storedGrants,
      ),
      storedGrants,
    });
    expect((byTestId("key-form-name") as HTMLInputElement).value).toBe("Design ops");
    expect(byTestId("key-form-grant-server-srv-canva")?.getAttribute("data-state")).toBe("checked");
    expect(byTestId("key-form-grant-vmcp-vm-design")?.getAttribute("data-state")).toBe("checked");
    expect(byTestId("key-form-submit")?.textContent).toContain("Save changes");

    // Keep Canva (scoped rows), drop the VMCP, tick Linear as new.
    await click("key-form-grant-vmcp-vm-design");
    await click("key-form-grant-server-srv-linear");
    await click("key-form-submit");
    expect(payloads).toEqual([
      {
        name: "Design ops",
        expiry_preset: "90d",
        grants: [
          {
            target_kind: "server",
            target_id: "srv-canva",
            server_id: "srv-canva",
            tool_pattern: "search_*",
            mode: "include",
          },
          {
            target_kind: "server",
            target_id: "srv-canva",
            server_id: "srv-canva",
            tool_pattern: "delete_*",
            mode: "exclude",
          },
          { target_kind: "server", target_id: "srv-linear", server_id: "srv-linear", mode: "all" },
        ],
      },
    ]);
  });

  test("a target in both lists is listed once per block and both ticks are granted", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    // A virtual MCP named/shaped like a server never merges the blocks.
    const { payloads } = await mountDialog(modules, {
      servers: [{ ...SERVERS[0], id: "shared", name: "Canva" }],
      vmcps: [{ id: "shared", slug: "canva-endpoint", name: "Canva endpoint", enabled: true, toolCount: 5 }],
    });
    await typeInto("key-form-name", "Both");
    await click("key-form-grant-server-shared");
    await click("key-form-grant-vmcp-shared");
    expect(byTestId("key-form-server-count")?.textContent).toBe("1 of 1 selected");
    expect(byTestId("key-form-vmcp-count")?.textContent).toBe("1 of 1 selected");
    await click("key-form-submit");
    expect(payloads[0]?.grants).toEqual([
      { target_kind: "server", target_id: "shared", server_id: "shared", mode: "all" },
      { target_kind: "vmcp", target_id: "shared", mode: "all" },
    ]);
  });

  test("a legacy key offers Keep current expiry with its stored date", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    const { payloads } = await mountDialog(modules, {
      mode: "edit",
      initial: {
        name: "Old key",
        expiry: "keep",
        serverIds: ["srv-canva"],
        vmcpIds: [],
      },
      storedGrants: [
        { target: { Server: "srv-canva" }, server_id: "srv-canva", tool_pattern: null, mode: "all" },
      ],
      currentExpiresAt: "2027-01-05T00:00:00Z",
    });
    await click("key-form-expires");
    expect(byTestId("key-form-expires-keep")?.textContent).toBe(
      "Keep current expiry (5 Jan 2027)",
    );
    await click("key-form-expires-keep");

    // Keeping the current expiry sends no expiry_preset at all.
    await click("key-form-submit");
    expect(payloads).toHaveLength(1);
    expect("expiry_preset" in payloads[0]!).toBe(false);
    expect(payloads[0]?.name).toBe("Old key");
  });

  test("name is required and capped at 60 characters", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    const { payloads } = await mountDialog(modules, {
      initial: { name: "   ", expiry: "30d", serverIds: ["srv-canva"], vmcpIds: [] },
    });
    await click("key-form-submit");
    expect(byTestId("key-form-name-error")?.textContent).toBe("Name is required.");
    expect(payloads).toEqual([]);

    await typeInto("key-form-name", "x".repeat(61));
    await click("key-form-submit");
    expect(byTestId("key-form-name-error")?.textContent).toBe(
      "Name must be 60 characters or fewer.",
    );
    expect(payloads).toEqual([]);
  });
});

describe("KeyFormDialog multi-account grants", () => {
  test("selecting a multi-account server shows its accounts and disables Save until one is selected", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    const { payloads } = await mountDialog(modules, { servers: MULTI_SERVERS });
    await typeInto("key-form-name", "Design ops");
    await click("key-form-grant-server-srv-canva");
    expect(byTestId("key-form-accounts-srv-canva")).not.toBeNull();
    expect(byTestId("key-form-account-srv-canva-acc-work")).not.toBeNull();
    expect(byTestId("key-form-account-srv-canva-acc-personal")).not.toBeNull();
    expect(byTestId("key-form-accounts-count-srv-canva")?.textContent).toBe("0 of 2 accounts");
    expect((byTestId("key-form-submit") as HTMLButtonElement).disabled).toBe(true);
    expect(byTestId("key-form-accounts-error")?.textContent).toContain(
      "Select at least one account for Canva.",
    );

    await click("key-form-account-srv-canva-acc-work");
    expect(byTestId("key-form-accounts-count-srv-canva")?.textContent).toBe("1 of 2 accounts");
    expect((byTestId("key-form-submit") as HTMLButtonElement).disabled).toBe(false);
    await click("key-form-submit");
    expect(payloads).toEqual([
      {
        name: "Design ops",
        expiry_preset: "30d",
        grants: [
          {
            target_kind: "server",
            target_id: "srv-canva",
            account_id: "acc-work",
            server_id: "srv-canva",
            mode: "all",
          },
        ],
      },
    ]);
  });

  test("two selected accounts carry distinct per-account tool rules", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    const { payloads } = await mountDialog(modules, { servers: MULTI_SERVERS });
    await typeInto("key-form-name", "Design ops");
    await click("key-form-grant-server-srv-canva");
    await click("key-form-account-srv-canva-acc-work");
    await click("key-form-account-srv-canva-acc-personal");
    await typeInto("key-form-account-include-acc-work", "list_designs, export_design");
    await typeInto("key-form-account-exclude-acc-personal", "get_design");
    await click("key-form-submit");
    expect(payloads[0]?.grants).toEqual([
      {
        target_kind: "server",
        target_id: "srv-canva",
        account_id: "acc-work",
        server_id: "srv-canva",
        tool_pattern: "list_designs",
        mode: "include",
      },
      {
        target_kind: "server",
        target_id: "srv-canva",
        account_id: "acc-work",
        server_id: "srv-canva",
        tool_pattern: "export_design",
        mode: "include",
      },
      {
        target_kind: "server",
        target_id: "srv-canva",
        account_id: "acc-personal",
        server_id: "srv-canva",
        tool_pattern: "get_design",
        mode: "exclude",
      },
    ]);
  });

  test("single-account server still grants implicitly without account_id", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    const servers: KeyServerOption[] = [
      {
        ...SERVERS[0],
        accounts: [
          {
            id: "acc-only",
            name: "Canva only",
            handle: "only1234",
            is_primary: true,
            enabled: true,
            status: "connected",
          },
        ],
      },
    ];
    const { payloads } = await mountDialog(modules, { servers });
    await typeInto("key-form-name", "Design ops");
    await click("key-form-grant-server-srv-canva");
    expect(byTestId("key-form-accounts-srv-canva")).toBeNull();
    expect((byTestId("key-form-submit") as HTMLButtonElement).disabled).toBe(false);
    await click("key-form-submit");
    expect(payloads[0]?.grants).toEqual([
      { target_kind: "server", target_id: "srv-canva", server_id: "srv-canva", mode: "all" },
    ]);
  });

  test("edit prefills stored per-account grants and preserves include/exclude rows", async () => {
    const modules = await import("./views/virtual-keys/KeyFormDialog.tsx");
    const storedGrants: StoredGrant[] = [
      {
        target: { Server: "srv-canva" },
        server_id: "srv-canva",
        account_id: "acc-work",
        tool_pattern: "list_designs",
        mode: "include",
      },
      {
        target: { Server: "srv-canva" },
        server_id: "srv-canva",
        account_id: "acc-work",
        tool_pattern: "get_design",
        mode: "exclude",
      },
      {
        target: { Server: "srv-canva" },
        server_id: "srv-canva",
        account_id: "acc-personal",
        tool_pattern: null,
        mode: "all",
      },
    ];
    const initial = modules.keyFormFromDetail(
      {
        id: "k1",
        name: "Design ops",
        display_id: "fmk_…4f2a",
        created_at: "2026-12-10T08:00:00Z",
        expires_at: "2027-03-10T08:00:00Z",
        revoked_at: null,
        last_used_at: null,
        status: "active",
        expiry_preset: "90d",
        created_by_email: "alan@example.com",
        rotation_count: 0,
        rotated_from_id: null,
        grants_summary: {
          server_ids: ["srv-canva"],
          vmcp_ids: [],
          account_ids: ["acc-work", "acc-personal"],
          scoped_rows: 2,
        },
      },
      storedGrants,
    );
    const { payloads } = await mountDialog(modules, {
      mode: "edit",
      initial,
      servers: MULTI_SERVERS,
      storedGrants,
    });
    expect((byTestId("key-form-account-include-acc-work") as HTMLInputElement).value).toBe(
      "list_designs",
    );
    expect((byTestId("key-form-account-exclude-acc-work") as HTMLInputElement).value).toBe(
      "get_design",
    );
    expect((byTestId("key-form-account-include-acc-personal") as HTMLInputElement).value).toBe("");
    await click("key-form-submit");
    expect(payloads[0]?.grants).toEqual([
      {
        target_kind: "server",
        target_id: "srv-canva",
        account_id: "acc-work",
        server_id: "srv-canva",
        tool_pattern: "list_designs",
        mode: "include",
      },
      {
        target_kind: "server",
        target_id: "srv-canva",
        account_id: "acc-work",
        server_id: "srv-canva",
        tool_pattern: "get_design",
        mode: "exclude",
      },
      {
        target_kind: "server",
        target_id: "srv-canva",
        account_id: "acc-personal",
        server_id: "srv-canva",
        mode: "all",
      },
    ]);
  });
});

