// Virtual MCP page (`docs/design/specs/virtual-mcp.md`): the list's columns,
// the empty and no-match states, the gateway endpoint `/mcp/<slug>`, and
// the one-click Disable/Enable that sends a partial PUT and patches the row
// without a list refetch or reload.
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

function tableRows(): HTMLElement[] {
  return Array.from(
    document.querySelectorAll('[data-testid="vmcps-table"] [data-testid="vmcp-row"]'),
  ) as HTMLElement[];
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
      auth_mode: "none",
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
    status: { status: "connected", tools: 12, since: "2026-12-20T00:00:00Z" },
    base_url: `https://pub.example.com/mcp/${slug}`,
    icon_url: null,
  };
}

interface Calls {
  listGets: number;
  toggles: { url: string; body: unknown }[];
}

function stubFetch(options: {
  vmcps: Record<string, unknown>[];
  servers?: Record<string, unknown>[];
}): Calls {
  const calls: Calls = { listGets: 0, toggles: [] };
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
    if (url.startsWith("/api/mcp-servers")) {
      return {
        status: 200,
        ok: true,
        text: async () => JSON.stringify(options.servers ?? []),
      };
    }
    if (url === "/api/virtual-mcp" && method === "GET") {
      calls.listGets += 1;
      return { status: 200, ok: true, text: async () => JSON.stringify(options.vmcps) };
    }
    if (url.startsWith("/api/virtual-mcp/") && method === "PUT") {
      const body = init?.body ? JSON.parse(String(init.body)) : null;
      calls.toggles.push({ url, body });
      const id = url.replace("/api/virtual-mcp/", "");
      const current = options.vmcps.find((row) => row.id === id) ?? vmcpView({ id });
      const enabled = (body as { enabled?: boolean } | null)?.enabled ?? true;
      const updated = {
        ...current,
        enabled,
        tools_exposed: enabled ? current.tools_exposed : 0,
        tools_total: enabled ? current.tools_total : 0,
      };
      return { status: 200, ok: true, text: async () => JSON.stringify(updated) };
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

async function clickMenuItem(id: string): Promise<void> {
  const item = byTestId(id);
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

describe("Virtual MCP page", () => {
  test("empty DB renders the spec empty state and no table head", async () => {
    await mountPage({ vmcps: [] });
    expect(await waitFor(() => byTestId("vmcps-empty") !== null)).toBe(true);
    expect(byTestId("vmcps-table")).toBeNull();
    expect(document.querySelector("th")).toBeNull();
    const body = document.body.textContent ?? "";
    expect(body).toContain("No virtual MCPs yet");
    expect(byTestId("vmcps-empty-add")?.textContent).toContain("Create a virtual MCP");
    expect(byTestId("vmcps-count")?.textContent?.trim()).toBe("0 of 0");
  });

  test("three rows render the spec columns, a disabled row has an empty Tools cell", async () => {
    await mountPage({
      servers: [serverView("srv-canva", "canva", "Canva"), serverView("srv-notion", "notion", "Notion")],
      vmcps: [
        vmcpView({ id: "vm-1", name: "Design and docs" }),
        vmcpView({
          id: "vm-2",
          slug: "research",
          name: "Research",
          base_url: null,
          server_count: 1,
          enabled: false,
          tools_exposed: 0,
          tools_total: 0,
          tools: [{ server_id: "srv-canva", tool_pattern: "*", mode: "include" }],
        }),
        vmcpView({ id: "vm-3", slug: "writing", name: "Writing stack", server_count: 3, tools_exposed: 12, tools_total: 30 }),
      ],
    });
    expect(await waitFor(() => tableRows().length === 3)).toBe(true);
    const headers = Array.from(document.querySelectorAll("th")).map((th) =>
      (th.textContent ?? "").trim().toLowerCase(),
    );
    expect(headers).toEqual(["name", "endpoint", "tools", "status", "actions"]);
    expect(tableRows()[0].className).toContain("h-16");
    expect(byTestId("vmcps-count")?.textContent?.trim()).toBe("3 of 3");

    const first = tableRows()[0];
    expect(first.querySelector('[data-testid="vmcp-row-endpoint"]')?.textContent).toBe(
      "https://pub.example.com/mcp/design",
    );
    expect(first.querySelector('[data-testid="vmcp-row-tools"]')?.textContent).toBe("41 of 55");
    expect(first.querySelector('[data-testid="vmcp-row-status"]')?.textContent).toContain("Enabled");

    // A row without base_url composes the same /mcp/<slug> path on the origin.
    const disabled = tableRows()[1];
    expect(disabled.getAttribute("data-enabled")).toBe("false");
    expect(disabled.querySelector('[data-testid="vmcp-row-endpoint"]')?.textContent).toBe(
      "https://pub.example.com/mcp/research",
    );
    expect(disabled.querySelector('[data-testid="vmcp-row-tools"]')?.textContent).toBe("");
    const status = disabled.querySelector('[data-testid="vmcp-row-status"]');
    expect(status?.textContent).toContain("Disabled");
    expect(status?.getAttribute("data-tone")).toBe("disabled");

    const body = document.body.textContent ?? "";
    expect(body).not.toContain("/virtual/");
  });

  test("filtering to no match keeps the header and shows the no-match state", async () => {
    await mountPage({
      vmcps: [
        vmcpView({ id: "vm-1", name: "Design and docs" }),
        vmcpView({ id: "vm-2", name: "Writing stack", slug: "writing", description: "Docs" }),
      ],
    });
    expect(await waitFor(() => tableRows().length === 2)).toBe(true);
    await typeInto("vmcps-search", "zzz");
    await settle(60);
    expect(byTestId("vmcps-no-match")).not.toBeNull();
    expect(tableRows().length).toBe(0);
    expect(document.body.textContent).toContain("All virtual MCPs");
    expect(byTestId("vmcps-count")?.textContent?.trim()).toBe("0 of 2");
  });

  test("search matches name, slug and description", async () => {
    await mountPage({
      vmcps: [
        vmcpView({ id: "vm-1", name: "Design and docs", slug: "design", description: "Docs and design tools" }),
        vmcpView({ id: "vm-2", name: "Writing stack", slug: "writing", description: "Long form" }),
      ],
    });
    expect(await waitFor(() => tableRows().length === 2)).toBe(true);
    await typeInto("vmcps-search", "design tools");
    await settle(60);
    expect(tableRows().length).toBe(1);
    expect(byTestId("vmcps-count")?.textContent?.trim()).toBe("1 of 2");
    await typeInto("vmcps-search", "writing");
    await settle(60);
    expect(tableRows().length).toBe(1);
    expect(tableRows()[0].textContent).toContain("Writing stack");
  });

  test("Disable sends one partial PUT and flips the row without a list refetch", async () => {
    const calls = await mountPage({
      vmcps: [vmcpView({ id: "vm-1", name: "Design and docs" })],
    });
    expect(await waitFor(() => tableRows().length === 1)).toBe(true);
    const listGetsBefore = calls.listGets;
    const trigger = byTestId("vmcp-actions-vm-1");
    expect(trigger?.getAttribute("aria-label")).toBe("Actions for Design and docs");

    await openMenu("vmcp-actions-vm-1");
    expect(await waitFor(() => byTestId("vmcp-toggle-enabled") !== null)).toBe(true);
    expect(byTestId("vmcp-toggle-enabled")?.textContent).toBe("Disable Design and docs");
    await clickMenuItem("vmcp-toggle-enabled");

    expect(calls.toggles).toEqual([{ url: "/api/virtual-mcp/vm-1", body: { enabled: false } }]);
    expect(await waitFor(() => tableRows()[0]?.getAttribute("data-enabled") === "false")).toBe(true);
    const row = tableRows()[0];
    expect(row.querySelector('[data-testid="vmcp-row-status"]')?.textContent).toContain("Disabled");
    expect(row.querySelector('[data-testid="vmcp-row-tools"]')?.textContent).toBe("");
    expect(byTestId("vmcps-announce")?.textContent).toBe("Design and docs disabled");
    // The row updated in place: no reload and no second list GET.
    expect(calls.listGets).toBe(listGetsBefore);

    await openMenu("vmcp-actions-vm-1");
    expect(await waitFor(() => byTestId("vmcp-toggle-enabled") !== null)).toBe(true);
    expect(byTestId("vmcp-toggle-enabled")?.textContent).toBe("Enable Design and docs");
  });
});
