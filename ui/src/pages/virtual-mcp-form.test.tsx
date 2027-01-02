// Create/Update virtual MCP dialog (`docs/design/specs/virtual-mcp.md` →
// Create dialog): 600px surface, server attachment, per-server tool groups
// with independent filters and select-all, "nothing checked means all"
// submission, duplicate-slug field error, and Update prefill.
// bun + happy-dom; modules under test import after installDom() (the repo
// harness exception: Radix and React read DOM globals at module load).
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router";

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

const realFetch = globalThis.fetch;

afterEach(() => {
  Object.defineProperty(globalThis, "fetch", {
    value: realFetch,
    configurable: true,
    writable: true,
  });
  unmount(mounted);
  uninstallDom();
});

function byTestId(id: string): HTMLElement | null {
  return document.querySelector(`[data-testid="${id}"]`) as HTMLElement | null;
}

async function settle(ms = 40): Promise<void> {
  await act(async () => {
    const { promise, resolve } = Promise.withResolvers<void>();
    setTimeout(resolve, ms);
    await promise;
  });
}

async function waitFor(check: () => boolean, timeoutMs = 3000): Promise<boolean> {
  const started = Date.now();
  while (Date.now() - started < timeoutMs) {
    if (check()) return true;
    await settle(25);
  }
  return check();
}

async function click(id: string): Promise<void> {
  const el = byTestId(id);
  expect(el).not.toBeNull();
  await act(async () => {
    el!.click();
  });
  await settle(60);
}

async function typeInto(id: string, text: string): Promise<void> {
  const input = byTestId(id) as HTMLInputElement | HTMLTextAreaElement;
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

function accountSummary(
  id: string,
  name: string,
  handle: string,
  isPrimary = false,
): Record<string, unknown> {
  return {
    id,
    name,
    handle,
    is_primary: isPrimary,
    enabled: true,
    status: "connected",
  };
}

function serverView(
  id: string,
  slug: string,
  name: string,
  accounts?: Record<string, unknown>[],
): Record<string, unknown> {
  return {
    id,
    slug,
    name,
    transport: "streamable_http",
    url: "https://upstream.example/mcp",
    command: null,
    args: [],
    env_keys: [],
    auth_mode: "none",
    auth: {
      has_api_key: false,
      api_key_location: null,
      api_key_header: null,
      has_oauth_client_secret: false,
      oauth_client_id: null,
      header_names: [],
    },
    enabled: true,
    created_at: "2026-12-20T00:00:00Z",
    updated_at: "2026-12-20T00:00:00Z",
    verified_at: null,
    status: { status: "connected", tools: 3, since: "2026-12-20T00:00:00Z" },
    base_url: `https://pub.example.com/mcp/${slug}`,
    icon_url: null,
    ...(accounts !== undefined ? { account_count: accounts.length, accounts } : {}),
  };
}

function vmcpView(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: "vm-1",
    slug: "design",
    name: "Design and docs",
    description: "Docs and design tools",
    created_at: "2026-12-23T09:10:00Z",
    updated_at: "2026-12-23T09:10:00Z",
    enabled: true,
    base_url: "https://pub.example.com/mcp/design",
    server_count: 2,
    tools_exposed: 3,
    tools_total: 5,
    tools: [
      { server_id: "srv-canva", tool_pattern: "alpha", mode: "include" },
      { server_id: "srv-canva", tool_pattern: "beta", mode: "include" },
      { server_id: "srv-notion", tool_pattern: "*", mode: "include" },
    ],
    ...overrides,
  };
}

const TOOLS: Record<string, string[]> = {
  "srv-canva": ["alpha", "beta", "gamma"],
  "srv-notion": ["notion_a", "notion_b"],
};

interface Calls {
  creates: unknown[];
  updates: { url: string; body: unknown }[];
  /** `/api/mcp-servers/<id>/tools` requests, in issue order. */
  toolRequests: string[];
}

function stubFetch(options: {
  vmcps?: Record<string, unknown>[];
  servers?: Record<string, unknown>[];
  createStatus?: number;
  createBody?: unknown;
}): Calls {
  const calls: Calls = { creates: [], updates: [], toolRequests: [] };
  const fetchStub = async (input: unknown, init?: RequestInit) => {
    const url = typeof input === "string" ? input : "";
    const method = init?.method ?? "GET";
    if (url.startsWith("/api/me")) {
      return {
        status: 200,
        ok: true,
        text: async () => JSON.stringify({ email: "a@b.c", public_base_url: "https://pub.example.com" }),
      };
    }
    if (url.startsWith("/api/mcp-servers") && url.endsWith("/tools")) {
      const serverId = url.match(/\/api\/mcp-servers\/([^/]+)\/tools/)?.[1] ?? "";
      calls.toolRequests.push(serverId);
      return {
        status: 200,
        ok: true,
        text: async () =>
          JSON.stringify({
            server_id: serverId,
            tools: (TOOLS[serverId] ?? []).map((name) => ({ name })),
            fetched_at: "2026-01-01T00:00:00Z",
            stale: false,
          }),
      };
    }
    if (url.startsWith("/api/mcp-servers")) {
      return {
        status: 200,
        ok: true,
        text: async () =>
          JSON.stringify(
            options.servers ?? [
              serverView("srv-canva", "canva", "Canva"),
              serverView("srv-notion", "notion", "Notion"),
            ],
          ),
      };
    }
    if (url === "/api/virtual-mcp" && method === "POST") {
      const body = init?.body ? JSON.parse(String(init.body)) : null;
      calls.creates.push(body);
      const status = options.createStatus ?? 201;
      return {
        status,
        ok: status < 400,
        text: async () => JSON.stringify(options.createBody ?? vmcpView({ id: "vm-new" })),
      };
    }
    if (url.startsWith("/api/virtual-mcp/") && method === "PUT") {
      const body = init?.body ? JSON.parse(String(init.body)) : null;
      calls.updates.push({ url, body });
      return { status: 200, ok: true, text: async () => JSON.stringify(vmcpView()) };
    }
    if (url === "/api/virtual-mcp" && method === "GET") {
      return { status: 200, ok: true, text: async () => JSON.stringify(options.vmcps ?? []) };
    }
    return {
      status: 404,
      ok: false,
      text: async () => JSON.stringify({ error: { code: "not_found", message: "no stub" } }),
    };
  };
  Object.defineProperty(globalThis, "fetch", {
    value: fetchStub,
    configurable: true,
    writable: true,
  });
  return calls;
}

/** The client the last mounted page renders with; reads its cache per test. */
let pageClient: QueryClient;

async function mountPage(options: Parameters<typeof stubFetch>[0]): Promise<Calls> {
  const calls = stubFetch(options);
  pageClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const { VirtualMcp } = await import("./VirtualMcp.tsx");
  await render(
    mounted,
    <QueryClientProvider client={pageClient}>
      <MemoryRouter initialEntries={["/virtual-mcp"]}>
        <VirtualMcp />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await settle(60);
  return calls;
}

/** Open the shared (Radix) picker and choose one option by testid. */
async function pickOption(itemId: string): Promise<void> {
  const select = byTestId("vmcp-form-add-server");
  expect(select).not.toBeNull();
  // The picker is the shared Select's trigger, never a native control.
  expect(select!.tagName).not.toBe("SELECT");
  await act(async () => {
    select!.click();
  });
  await settle(80);
  const item = byTestId(itemId);
  expect(item).not.toBeNull();
  await act(async () => {
    item!.click();
  });
  await settle(80);
}

/** Open the shared (Radix) picker and choose one server's item. */
async function pickServer(serverId: string): Promise<void> {
  await pickOption(`vmcp-form-add-server-${serverId}`);
}

async function openRowMenu(id: string, itemId: string): Promise<void> {
  const trigger = byTestId(`vmcp-actions-${id}`)!;
  await act(async () => {
    trigger.click();
    trigger.dispatchEvent(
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
  const item = byTestId(itemId)!;
  await act(async () => {
    item.dispatchEvent(
      new window.PointerEvent("pointerdown", {
        bubbles: true,
        cancelable: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
      }),
    );
    item.dispatchEvent(
      new window.PointerEvent("pointerup", {
        bubbles: true,
        cancelable: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
      }),
    );
    item.click();
  });
  await settle(80);
}

async function clickToolCheckbox(groupTestId: string, toolName: string): Promise<void> {
  const checkbox = document.querySelector(
    `[data-testid="${groupTestId}"] button[role="checkbox"][aria-label="${toolName}"]`,
  ) as HTMLElement | null;
  expect(checkbox).not.toBeNull();
  await act(async () => {
    checkbox!.click();
  });
  await settle(40);
}

describe("Virtual MCP Create/Update dialog", () => {
  test("Create dialog renders the spec order and derives the slug from Name", async () => {
    await mountPage({ vmcps: [] });
    expect(await waitFor(() => byTestId("vmcps-empty") !== null)).toBe(true);
    await click("vmcps-empty-add");
    expect(await waitFor(() => byTestId("vmcp-form-modal-panel") !== null)).toBe(true);
    expect(byTestId("vmcp-form-modal-panel")?.className).toContain("max-w-[600px]");

    await typeInto("vmcp-form-name", "Design and docs");
    await settle(40);
    expect((byTestId("vmcp-form-slug") as HTMLInputElement).value).toBe("design-and-docs");
    expect(byTestId("vmcp-form-endpoint")?.textContent).toBe(
      "https://pub.example.com/mcp/design-and-docs",
    );
    await typeInto("vmcp-form-description", "Docs and design tools");
    await settle(40);
    expect(byTestId("vmcp-form-description-counter")?.textContent).toBe("21 / 200");

    // No servers attached: Create is disabled with the hint.
    expect((byTestId("vmcp-form-submit") as HTMLButtonElement).disabled).toBe(true);
    expect(byTestId("vmcp-form-no-servers")?.textContent).toContain("Attach at least one server");
    expect(byTestId("vmcp-form-submit")?.textContent).toContain("Create endpoint");
  });

  test("attaching two servers shows two independent groups; select-all acts on hidden rows", async () => {
    await mountPage({ vmcps: [] });
    await click("vmcps-empty-add");
    expect(await waitFor(() => byTestId("vmcp-form-name") !== null)).toBe(true);

    await pickServer("srv-canva");
    await pickServer("srv-notion");
    expect(await waitFor(() => byTestId("vmcp-tool-group-srv-notion") !== null)).toBe(true);
    // Summary with nothing checked = all tools.
    expect(byTestId("vmcp-form-summary")?.textContent).toBe("5 of 5 selected");

    // Filter Canva to rows that do not include beta, then select-all: the
    // whole group is selected, including the filtered-out beta.
    await typeInto("vmcp-group-filter-srv-canva", "alpha");
    await settle(60);
    const rows = Array.from(
      document.querySelectorAll('[data-testid="vmcp-tool-group-srv-canva"] li label'),
    );
    expect(rows.length).toBe(1);
    await click("vmcp-group-select-all-srv-canva");
    expect(byTestId("vmcp-group-selected-srv-canva")?.textContent).toContain("3 selected");
    // Notion group is independent and still counts its full list.
    expect(byTestId("vmcp-group-selected-srv-notion")?.textContent).toContain("2 selected");
    expect(byTestId("vmcp-form-summary")?.textContent).toBe("5 of 5 selected");
  });

  test("each attached server is queried once for the row count and the group's tools", async () => {
    const calls = await mountPage({ vmcps: [] });
    await click("vmcps-empty-add");
    expect(await waitFor(() => byTestId("vmcp-form-name") !== null)).toBe(true);

    await pickServer("srv-canva");
    await pickServer("srv-notion");
    expect(await waitFor(() => byTestId("vmcp-tool-group-srv-notion") !== null)).toBe(true);
    // The row count and the group's tool list both wait on the snapshot.
    expect(
      await waitFor(
        () => byTestId("vmcp-attached-srv-notion")?.textContent?.includes("2 tools") ?? false,
      ),
    ).toBe(true);
    expect(byTestId("vmcp-form-summary")?.textContent).toBe("5 of 5 selected");
    // One subscription per server: a second hook in the other component
    // would subscribe twice (two observers, two fetches once stale).
    const toolQueries = ["srv-canva", "srv-notion"].map(
      (serverId) =>
        pageClient
          .getQueryCache()
          .find({ queryKey: ["mcp-server-tools", serverId], exact: true })
          ?.getObserversCount() ?? 0,
    );
    expect(toolQueries).toEqual([1, 1]);
    expect([...calls.toolRequests].sort()).toEqual(["srv-canva", "srv-notion"]);
  });

  test("the add-server picker stays selectable after every server is attached and one is removed", async () => {
    await mountPage({ vmcps: [] });
    await click("vmcps-empty-add");
    expect(await waitFor(() => byTestId("vmcp-form-name") !== null)).toBe(true);

    await pickServer("srv-canva");
    await pickServer("srv-notion");
    expect(await waitFor(() => byTestId("vmcp-attached-srv-notion") !== null)).toBe(true);

    // Every server attached: the trigger keeps its placeholder and is disabled.
    const trigger = byTestId("vmcp-form-add-server")!;
    expect((trigger as HTMLButtonElement).disabled).toBe(true);
    expect(trigger.textContent).toContain("+ Add another server");

    // Remove one: the picker re-enables with no item marked checked, so the
    // removed server can be attached again.
    await click("vmcp-attached-remove-srv-canva");
    expect(await waitFor(() => byTestId("vmcp-attached-srv-canva") === null)).toBe(true);
    expect((byTestId("vmcp-form-add-server") as HTMLButtonElement).disabled).toBe(false);
    await act(async () => {
      byTestId("vmcp-form-add-server")!.click();
    });
    await settle(80);
    expect(byTestId("vmcp-form-add-server-srv-canva")).not.toBeNull();
    expect(byTestId("vmcp-form-add-server-srv-notion")).toBeNull();
    expect(document.querySelector('[data-slot="select-item"][data-state="checked"]')).toBeNull();

    await pickServer("srv-canva");
    expect(await waitFor(() => byTestId("vmcp-attached-srv-canva") !== null)).toBe(true);
  });

  test("expanding a tool group shows every row the `Show <n> more` label counts", async () => {
    await mountPage({ vmcps: [] });
    await click("vmcps-empty-add");
    expect(await waitFor(() => byTestId("vmcp-form-name") !== null)).toBe(true);
    // Twelve tools: 3 collapsed + a `Show 9 more` label. Dynamic import
    // because ToolGroup pulls the Radix Checkbox, which reads DOM globals
    // at module load — the same harness rule as the page under test.
    const { ToolGroup } = await import("./views/virtual-mcp/ToolGroup.tsx");
    await render(
      mounted,
      <ToolGroup
        serverId="srv-big"
        serverName="Big"
        serverSlug="big"
        tools={Array.from({ length: 12 }, (_, index) => ({ name: `tool_${index}` }))}
        loading={false}
        error={false}
        selected={[]}
        disabled={false}
        onChange={() => {}}
      />,
    );
    await settle(40);
    const bigRows = () =>
      document.querySelectorAll('[data-testid="vmcp-tool-group-srv-big"] li label').length;
    expect(bigRows()).toBe(3);
    expect(byTestId("vmcp-group-show-more-srv-big")?.textContent).toBe("Show 9 more");
    await click("vmcp-group-show-more-srv-big");
    expect(bigRows()).toBe(12);
  });

  test("nothing checked in a group submits one `*` include rule for it", async () => {
    const calls = await mountPage({ vmcps: [] });
    await click("vmcps-empty-add");
    expect(await waitFor(() => byTestId("vmcp-form-name") !== null)).toBe(true);
    await typeInto("vmcp-form-name", "Design and docs");
    await typeInto("vmcp-form-description", "Docs and design tools");
    await pickServer("srv-canva");
    await pickServer("srv-notion");
    expect(await waitFor(() => byTestId("vmcp-tool-group-srv-notion") !== null)).toBe(true);
    expect(byTestId("vmcp-form-summary")?.textContent).toBe("5 of 5 selected");
    expect(byTestId("vmcp-form-summary")?.getAttribute("aria-live")).toBe("polite");

    await click("vmcp-form-submit");
    expect(await waitFor(() => calls.creates.length === 1)).toBe(true);
    expect(calls.creates[0]).toEqual({
      slug: "design-and-docs",
      name: "Design and docs",
      description: "Docs and design tools",
      enabled: true,
      tools: [
        { server_id: "srv-canva", tool_pattern: "*", mode: "include" },
        { server_id: "srv-notion", tool_pattern: "*", mode: "include" },
      ],
    });
    expect(await waitFor(() => byTestId("vmcp-form-modal-panel") === null)).toBe(true);
  });

  test("a duplicate slug shows the contract sentence under Slug and keeps the dialog open", async () => {
    const calls = await mountPage({
      vmcps: [],
      createStatus: 409,
      createBody: {
        error: {
          code: "slug_taken",
          message: "`canva` is already used by another server.",
        },
      },
    });
    await click("vmcps-empty-add");
    expect(await waitFor(() => byTestId("vmcp-form-name") !== null)).toBe(true);
    await typeInto("vmcp-form-name", "Canva");
    await pickServer("srv-canva");
    expect(await waitFor(() => byTestId("vmcp-tool-group-srv-canva") !== null)).toBe(true);
    await click("vmcp-form-submit");
    expect(await waitFor(() => calls.creates.length === 1)).toBe(true);
    expect(await waitFor(() => (document.body.textContent ?? "").includes("`canva` is already used by another server."))).toBe(true);
    expect(byTestId("vmcp-form-modal-panel")).not.toBeNull();
    expect(byTestId("vmcp-form-error")).toBeNull();
    expect(byTestId("vmcp-form-slug")?.getAttribute("aria-invalid")).toBe("true");
  });

  test("Update prefills every value from the VMCP and its rules", async () => {
    const calls = await mountPage({ vmcps: [vmcpView()] });
    expect(await waitFor(() => byTestId("vmcp-actions-vm-1") !== null)).toBe(true);
    const trigger = byTestId("vmcp-actions-vm-1")!;
    // Radix menus open on pointerdown, not click.
    await act(async () => {
      trigger.click();
      trigger.dispatchEvent(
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
    const edit = byTestId("vmcp-edit")!;
    await act(async () => {
      edit.dispatchEvent(
        new window.PointerEvent("pointerdown", {
          bubbles: true,
          cancelable: true,
          pointerId: 1,
          pointerType: "mouse",
          button: 0,
        }),
      );
      edit.click();
    });
    await settle(80);

    expect(await waitFor(() => byTestId("vmcp-form-modal-panel") !== null)).toBe(true);
    expect((byTestId("vmcp-form-name") as HTMLInputElement).value).toBe("Design and docs");
    expect((byTestId("vmcp-form-slug") as HTMLInputElement).value).toBe("design");
    expect((byTestId("vmcp-form-description") as HTMLTextAreaElement).value).toBe(
      "Docs and design tools",
    );
    expect(byTestId("vmcp-form-enabled")?.getAttribute("aria-checked")).toBe("true");
    expect(byTestId("vmcp-form-submit")?.textContent).toContain("Save changes");
    expect(byTestId("vmcp-attached-srv-canva")).not.toBeNull();
    expect(byTestId("vmcp-attached-srv-notion")).not.toBeNull();
    expect(await waitFor(() => byTestId("vmcp-tool-group-srv-notion") !== null)).toBe(true);
    // Canva prefill kept the two exact includes (alpha, beta), Notion the `*`.
    await settle(60);
    expect(byTestId("vmcp-group-selected-srv-canva")?.textContent).toContain("2 selected");
    expect(byTestId("vmcp-group-selected-srv-notion")?.textContent).toContain("2 selected");
    expect(byTestId("vmcp-form-summary")?.textContent).toBe("4 of 5 selected");

    await click("vmcp-form-submit");
    expect(await waitFor(() => calls.updates.length === 1)).toBe(true);
    expect(calls.updates[0].body).toEqual({
      slug: "design",
      name: "Design and docs",
      description: "Docs and design tools",
      enabled: true,
      tools: [
        { server_id: "srv-canva", tool_pattern: "alpha", mode: "include" },
        { server_id: "srv-canva", tool_pattern: "beta", mode: "include" },
        { server_id: "srv-notion", tool_pattern: "*", mode: "include" },
      ],
    });
  });

  test("attaching two accounts of one server creates independent groups and sends account_id rules", async () => {
    const calls = await mountPage({
      vmcps: [],
      servers: [
        serverView("srv-canva", "canva", "Canva", [
          accountSummary("a-work", "Canva work", "k7m2p9x4", true),
          accountSummary("a-personal", "Canva personal", "q3w8r2t6"),
        ]),
        serverView("srv-notion", "notion", "Notion"),
      ],
    });
    await click("vmcps-empty-add");
    expect(await waitFor(() => byTestId("vmcp-form-name") !== null)).toBe(true);
    await typeInto("vmcp-form-name", "Design and docs");
    await pickOption("vmcp-form-add-account-a-work");
    await pickOption("vmcp-form-add-account-a-personal");
    await pickOption("vmcp-form-add-server-srv-notion");

    expect(await waitFor(() => byTestId("vmcp-tool-group-srv-canva-a-work") !== null)).toBe(true);
    expect(byTestId("vmcp-tool-group-srv-canva-a-personal")).not.toBeNull();
    expect(byTestId("vmcp-tool-group-srv-notion")).not.toBeNull();
    expect(byTestId("vmcp-attached-srv-canva-a-work")?.textContent).toContain(
      "Canva · Canva work",
    );
    expect(byTestId("vmcp-attached-srv-canva-a-personal")?.textContent).toContain(
      "Canva · Canva personal",
    );
    expect(byTestId("vmcp-form-summary")?.textContent).toBe("8 of 8 selected");
    expect((byTestId("vmcp-form-add-server") as HTMLButtonElement).disabled).toBe(true);

    // Each account group owns its own selection.
    await clickToolCheckbox("vmcp-tool-group-srv-canva-a-work", "alpha");
    await clickToolCheckbox("vmcp-tool-group-srv-canva-a-personal", "beta");
    expect(byTestId("vmcp-group-selected-srv-canva-a-work")?.textContent).toContain("1 selected");
    expect(byTestId("vmcp-group-selected-srv-canva-a-personal")?.textContent).toContain(
      "1 selected",
    );
    expect(byTestId("vmcp-form-summary")?.textContent).toBe("4 of 8 selected");

    await click("vmcp-form-submit");
    expect(await waitFor(() => calls.creates.length === 1)).toBe(true);
    expect(calls.creates[0]).toEqual({
      slug: "design-and-docs",
      name: "Design and docs",
      description: "",
      enabled: true,
      tools: [
        { account_id: "a-work", tool_pattern: "alpha", mode: "include" },
        { account_id: "a-personal", tool_pattern: "beta", mode: "include" },
        { server_id: "srv-notion", tool_pattern: "*", mode: "include" },
      ],
    });
  });

  test("removing one account keeps its sibling and reoffers only the removed account", async () => {
    await mountPage({
      vmcps: [],
      servers: [
        serverView("srv-canva", "canva", "Canva", [
          accountSummary("a-work", "Canva work", "k7m2p9x4", true),
          accountSummary("a-personal", "Canva personal", "q3w8r2t6"),
        ]),
      ],
    });
    expect(await waitFor(() => byTestId("vmcps-empty") !== null)).toBe(true);
    await click("vmcps-empty-add");
    expect(await waitFor(() => byTestId("vmcp-form-name") !== null)).toBe(true);
    await pickOption("vmcp-form-add-account-a-work");
    await pickOption("vmcp-form-add-account-a-personal");
    expect(await waitFor(() => byTestId("vmcp-attached-srv-canva-a-personal") !== null)).toBe(
      true,
    );
    expect((byTestId("vmcp-form-add-server") as HTMLButtonElement).disabled).toBe(true);

    await click("vmcp-attached-remove-srv-canva-a-personal");
    expect(await waitFor(() => byTestId("vmcp-attached-srv-canva-a-personal") === null)).toBe(
      true,
    );
    expect(byTestId("vmcp-attached-srv-canva-a-work")).not.toBeNull();
    expect(byTestId("vmcp-tool-group-srv-canva-a-work")).not.toBeNull();
    expect(byTestId("vmcp-tool-group-srv-canva-a-personal")).toBeNull();
    expect((byTestId("vmcp-form-add-server") as HTMLButtonElement).disabled).toBe(false);

    await act(async () => {
      byTestId("vmcp-form-add-server")!.click();
    });
    await settle(80);
    expect(byTestId("vmcp-form-add-account-a-personal")).not.toBeNull();
    expect(byTestId("vmcp-form-add-account-a-work")).toBeNull();
  });

  test("Update prefills per-account groups and saves account_id rules while single-account stays implicit", async () => {
    const calls = await mountPage({
      vmcps: [
        vmcpView({
          account_count: 3,
          server_count: 2,
          tools_exposed: 4,
          tools_total: 8,
          tools: [
            { server_id: "srv-canva", account_id: "a-work", tool_pattern: "alpha", mode: "include" },
            {
              server_id: "srv-canva",
              account_id: "a-personal",
              tool_pattern: "beta",
              mode: "include",
            },
            { server_id: "srv-notion", account_id: "a-notion", tool_pattern: "*", mode: "include" },
          ],
        }),
      ],
      servers: [
        serverView("srv-canva", "canva", "Canva", [
          accountSummary("a-work", "Canva work", "k7m2p9x4", true),
          accountSummary("a-personal", "Canva personal", "q3w8r2t6"),
        ]),
        serverView("srv-notion", "notion", "Notion", [
          accountSummary("a-notion", "Notion work", "n0t10n01", true),
        ]),
      ],
    });
    expect(await waitFor(() => byTestId("vmcp-actions-vm-1") !== null)).toBe(true);
    await openRowMenu("vm-1", "vmcp-edit");
    expect(await waitFor(() => byTestId("vmcp-form-modal-panel") !== null)).toBe(true);
    expect(await waitFor(() => byTestId("vmcp-tool-group-srv-canva-a-work") !== null)).toBe(true);
    expect(byTestId("vmcp-tool-group-srv-canva-a-personal")).not.toBeNull();
    expect(byTestId("vmcp-tool-group-srv-notion")).not.toBeNull();
    expect(byTestId("vmcp-attached-srv-canva-a-work")?.textContent).toContain(
      "Canva · Canva work",
    );
    expect(byTestId("vmcp-attached-srv-canva-a-personal")?.textContent).toContain(
      "Canva · Canva personal",
    );
    expect(byTestId("vmcp-attached-srv-notion")?.textContent).toContain("Notion");
    expect(byTestId("vmcp-group-selected-srv-canva-a-work")?.textContent).toContain("1 selected");
    expect(byTestId("vmcp-group-selected-srv-canva-a-personal")?.textContent).toContain(
      "1 selected",
    );
    expect(byTestId("vmcp-group-selected-srv-notion")?.textContent).toContain("2 selected");
    expect(byTestId("vmcp-form-summary")?.textContent).toBe("4 of 8 selected");

    await click("vmcp-form-submit");
    expect(await waitFor(() => calls.updates.length === 1)).toBe(true);
    expect(calls.updates[0].body).toEqual({
      slug: "design",
      name: "Design and docs",
      description: "Docs and design tools",
      enabled: true,
      tools: [
        { account_id: "a-work", tool_pattern: "alpha", mode: "include" },
        { account_id: "a-personal", tool_pattern: "beta", mode: "include" },
        { server_id: "srv-notion", tool_pattern: "*", mode: "include" },
      ],
    });
  });
});
