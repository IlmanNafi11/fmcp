// Read-only View dialog (`docs/design/specs/virtual-mcp.md` → View dialog):
// opening issues only `GET /api/virtual-mcp/{id}/view` and renders one card
// per attached server in attach order with its included/excluded counts;
// an unavailable server keeps its card; Update closes View and opens the
// prefilled 600px form; Close dismisses.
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
    tools_exposed: 41,
    tools_total: 55,
    tools: [
      { server_id: "srv-canva", tool_pattern: "*", mode: "include" },
      { server_id: "srv-notion", tool_pattern: "*", mode: "include" },
    ],
    ...overrides,
  };
}

function serverView(id: string, slug: string, name: string): Record<string, unknown> {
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
  };
}

interface Calls {
  viewGets: number;
  writes: string[];
}

function stubFetch(options: {
  view?: unknown;
  vmcps?: Record<string, unknown>[];
}): Calls {
  const calls: Calls = { viewGets: 0, writes: [] };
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
      return {
        status: 200,
        ok: true,
        text: async () =>
          JSON.stringify({
            server_id: serverId,
            tools: [{ name: `${serverId}_tool` }],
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
          JSON.stringify([
            serverView("srv-canva", "canva", "Canva"),
            serverView("srv-notion", "notion", "Notion"),
          ]),
      };
    }
    if (url === "/api/virtual-mcp" && method === "GET") {
      return {
        status: 200,
        ok: true,
        text: async () => JSON.stringify(options.vmcps ?? [vmcpView()]),
      };
    }
    if (url.endsWith("/view") && method === "GET") {
      calls.viewGets += 1;
      return {
        status: 200,
        ok: true,
        text: async () =>
          JSON.stringify(
            options.view ?? {
              vmcp: vmcpView(),
              servers: [
                {
                  server_id: "srv-canva",
                  server_slug: "canva",
                  server_name: "Canva",
                  status: "ready",
                  tools_total: 24,
                  included: Array.from({ length: 14 }, (_, i) => `canva_tool_${i}`),
                  excluded: Array.from({ length: 10 }, (_, i) => `canva_hidden_${i}`),
                },
                {
                  server_id: "srv-notion",
                  server_slug: "notion",
                  server_name: "Notion",
                  status: "ready",
                  tools_total: 31,
                  included: Array.from({ length: 27 }, (_, i) => `notion_tool_${i}`),
                  excluded: Array.from({ length: 4 }, (_, i) => `notion_hidden_${i}`),
                },
              ],
            },
          ),
      };
    }
    if (method !== "GET") calls.writes.push(`${method} ${url}`);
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

async function mountPage(options: Parameters<typeof stubFetch>[0]): Promise<Calls> {
  const calls = stubFetch(options);
  const { VirtualMcp } = await import("./VirtualMcp.tsx");
  await render(
    mounted,
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={["/virtual-mcp"]}>
        <VirtualMcp />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await settle(60);
  return calls;
}

async function openMenuItem(menuTriggerId: string, itemId: string): Promise<void> {
  const trigger = byTestId(menuTriggerId);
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
  const item = byTestId(itemId);
  expect(item).not.toBeNull();
  await act(async () => {
    item!.dispatchEvent(
      new window.PointerEvent("pointerdown", {
        bubbles: true,
        cancelable: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
      }),
    );
    item!.dispatchEvent(
      new window.PointerEvent("pointerup", {
        bubbles: true,
        cancelable: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
      }),
    );
    item!.click();
  });
  await settle(80);
}

describe("Virtual MCP View dialog", () => {
  test("opens on View, reads only the view endpoint, renders cards in attach order", async () => {
    const calls = await mountPage({});
    expect(await waitFor(() => byTestId("vmcp-actions-vm-1") !== null)).toBe(true);
    await openMenuItem("vmcp-actions-vm-1", "vmcp-view");
    expect(await waitFor(() => byTestId("vmcp-view-modal-panel") !== null)).toBe(true);
    expect(await waitFor(() => byTestId("vmcp-view-cards") !== null)).toBe(true);

    expect(calls.viewGets).toBe(1);
    expect(calls.writes).toEqual([]);
    expect(byTestId("vmcp-view-modal-panel")?.className).toContain("max-w-[720px]");
    expect(byTestId("vmcp-view-subtitle")?.textContent).toBe(
      "Read-only view · 2 servers · 41 of 55 tools exposed",
    );
    expect(byTestId("vmcp-view-endpoint")?.textContent).toContain(
      "https://pub.example.com/mcp/design",
    );
    expect(byTestId("vmcp-view-status")?.textContent).toContain("Enabled");

    const cards = Array.from(
      document.querySelectorAll('[data-testid="vmcp-view-cards"] > [data-testid^="vmcp-view-card-"]'),
    );
    expect(cards.map((card) => card.getAttribute("data-testid"))).toEqual([
      "vmcp-view-card-srv-canva",
      "vmcp-view-card-srv-notion",
    ]);
    expect(cards[0].textContent).toContain("14 included");
    expect(cards[0].textContent).toContain("10 excluded");
    expect(cards[1].textContent).toContain("27 included");
    expect(cards[1].textContent).toContain("4 excluded");
    expect(cards[0].textContent).toContain("Canva");
    expect(cards[1].textContent).toContain("Notion");
  }, 20000);

  test("an unavailable server keeps its card with the retry line while the rest render", async () => {
    const calls = await mountPage({
      view: {
        vmcp: vmcpView({ server_count: 2 }),
        servers: [
          {
            server_id: "srv-canva",
            server_slug: "canva",
            server_name: "Canva",
            status: "ready",
            tools_total: 3,
            included: ["alpha", "beta"],
            excluded: ["gamma"],
          },
          {
            server_id: "srv-notion",
            server_slug: "notion",
            server_name: "Notion",
            status: "unavailable",
            tools_total: 0,
            included: [],
            excluded: [],
          },
        ],
      },
    });
    expect(await waitFor(() => byTestId("vmcp-actions-vm-1") !== null)).toBe(true);
    await openMenuItem("vmcp-actions-vm-1", "vmcp-view");
    expect(await waitFor(() => byTestId("vmcp-view-cards") !== null)).toBe(true);
    const cards = Array.from(
      document.querySelectorAll('[data-testid="vmcp-view-cards"] > [data-testid^="vmcp-view-card-"]'),
    );
    expect(cards.length).toBe(2);
    expect(cards[0].textContent).toContain("2 included");
    const unavailable = byTestId("vmcp-view-unavailable");
    expect(unavailable?.textContent).toContain("Tools unavailable — the server did not answer");
    expect(byTestId("vmcp-view-error")).toBeNull();
    expect(calls.viewGets).toBe(1);
    await act(async () => {
      byTestId("vmcp-view-retry")!.click();
    });
    expect(await waitFor(() => calls.viewGets === 2)).toBe(true);
  }, 20000);

  test("Update closes View and opens the prefilled form; Close dismisses", async () => {
    const calls = await mountPage({});
    expect(await waitFor(() => byTestId("vmcp-actions-vm-1") !== null)).toBe(true);
    await openMenuItem("vmcp-actions-vm-1", "vmcp-view");
    expect(await waitFor(() => byTestId("vmcp-view-update") !== null)).toBe(true);

    await act(async () => {
      byTestId("vmcp-view-update")!.click();
    });
    await settle(80);
    expect(byTestId("vmcp-view-modal-panel")).toBeNull();
    expect(await waitFor(() => byTestId("vmcp-form-modal-panel") !== null)).toBe(true);
    expect((byTestId("vmcp-form-name") as HTMLInputElement).value).toBe("Design and docs");
    expect((byTestId("vmcp-form-slug") as HTMLInputElement).value).toBe("design");
    expect(byTestId("vmcp-form-submit")?.textContent).toContain("Save changes");
    expect(calls.writes).toEqual([]);

    await act(async () => {
      byTestId("vmcp-form-modal-panel")
        ?.querySelector('[aria-label="Close"]')
        ?.dispatchEvent(new window.MouseEvent("click", { bubbles: true }));
    });
    await settle(80);
    expect(byTestId("vmcp-form-modal-panel")).toBeNull();

    await openMenuItem("vmcp-actions-vm-1", "vmcp-view");
    expect(await waitFor(() => byTestId("vmcp-view-close") !== null)).toBe(true);
    await act(async () => {
      byTestId("vmcp-view-close")!.click();
    });
    await settle(80);
    expect(byTestId("vmcp-view-modal-panel")).toBeNull();
  }, 20000);

  test("renders one card per attached account with names and counts summing to tools_exposed", async () => {
    const calls = await mountPage({
      view: {
        vmcp: vmcpView({ server_count: 2, account_count: 3, tools_exposed: 5, tools_total: 9 }),
        servers: [
          {
            server_id: "srv-canva",
            server_slug: "canva",
            server_name: "Canva",
            account_id: "a-work",
            account_name: "Canva work",
            account_handle: "k7m2p9x4",
            status: "ready",
            tools_total: 3,
            included: ["alpha", "beta"],
            excluded: ["gamma"],
          },
          {
            server_id: "srv-canva",
            server_slug: "canva",
            server_name: "Canva",
            account_id: "a-personal",
            account_name: "Canva personal",
            account_handle: "q3w8r2t6",
            status: "ready",
            tools_total: 3,
            included: ["alpha"],
            excluded: ["beta", "gamma"],
          },
          {
            server_id: "srv-notion",
            server_slug: "notion",
            server_name: "Notion",
            account_id: "a-notion",
            account_name: "Notion work",
            account_handle: "n0t10n01",
            status: "ready",
            tools_total: 3,
            included: ["n1", "n2"],
            excluded: ["n3"],
          },
        ],
      },
    });
    expect(await waitFor(() => byTestId("vmcp-actions-vm-1") !== null)).toBe(true);
    await openMenuItem("vmcp-actions-vm-1", "vmcp-view");
    expect(await waitFor(() => byTestId("vmcp-view-cards") !== null)).toBe(true);

    expect(byTestId("vmcp-view-subtitle")?.textContent).toBe(
      "Read-only view · 2 servers · 3 accounts · 5 of 9 tools exposed",
    );
    const cards = Array.from(
      document.querySelectorAll('[data-testid="vmcp-view-cards"] > [data-testid^="vmcp-view-card-"]'),
    );
    expect(cards.map((card) => card.getAttribute("data-testid"))).toEqual([
      "vmcp-view-card-srv-canva-a-work",
      "vmcp-view-card-srv-canva-a-personal",
      "vmcp-view-card-srv-notion-a-notion",
    ]);
    expect(cards[0].textContent).toContain("Canva · Canva work");
    expect(cards[0].textContent).toContain("2 included");
    expect(cards[0].textContent).toContain("1 excluded");
    expect(cards[1].textContent).toContain("Canva · Canva personal");
    expect(cards[1].textContent).toContain("1 included");
    expect(cards[1].textContent).toContain("2 excluded");
    expect(cards[2].textContent).toContain("Notion · Notion work");
    expect(cards[2].textContent).toContain("2 included");
    expect(cards[2].textContent).toContain("1 excluded");
    expect(cards[0].querySelector('[data-testid="vmcp-view-card-name"]')?.getAttribute("title")).toBe(
      "Canva · Canva work (k7m2p9x4)",
    );
    const includedChips = cards.reduce(
      (sum, card) => sum + card.querySelectorAll('[data-testid="vmcp-view-included-chip"]').length,
      0,
    );
    expect(includedChips).toBe(5);
    expect(calls.viewGets).toBe(1);
    expect(calls.writes).toEqual([]);
  }, 20000);
});
