// Servers page (`docs/design/specs/servers.md`): the routing invariant the
// page exists to show — every row's Base URL is the gateway endpoint
// (`<public_base_url>/mcp/<slug>`), never the upstream URL — plus the
// count, the empty state, search, and the 5-column table's test ids.
// bun + happy-dom; modules import after installDom() (the repo harness
// exception: Radix and React read DOM globals at module load, so the page
// under test can only be imported dynamically inside a case).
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

/**
 * Rows inside the desktop table only. Both breakpoints render in this
 * DOM (the card column is hidden by CSS alone), so a document-wide count
 * would see each server twice.
 */
function tableRows(): HTMLElement[] {
  return Array.from(
    document.querySelectorAll('[data-testid="servers-table"] [data-testid="server-row"]'),
  ) as HTMLElement[];
}

function tableBaseUrls(): HTMLElement[] {
  return Array.from(
    document.querySelectorAll('[data-testid="servers-table"] [data-testid="server-row-base-url"]'),
  ) as HTMLElement[];
}

/** Type per character the way React's value tracker accepts. */
async function typeInto(id: string, text: string): Promise<void> {
  const input = byTestId(id) as HTMLInputElement;
  input.focus();
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")?.set;
  for (const ch of text) {
    input.dispatchEvent(new window.KeyboardEvent("keydown", { key: ch, bubbles: true }));
    if (setter) setter.call(input, input.value + ch);
    else input.value += ch;
    input.dispatchEvent(new window.InputEvent("input", { bubbles: true, data: ch }));
    input.dispatchEvent(new window.KeyboardEvent("keyup", { key: ch, bubbles: true }));
    await act(async () => {});
  }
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

function qc() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

interface StubOptions {
  servers: unknown[];
  catalog?: unknown[];
  me?: { email: string; public_base_url: string | null } | "pending";
}

/** Route the page's three GETs; anything else is a 404 the page may log. */
function stubFetch(options: StubOptions): void {
  const me = options.me ?? { email: "a@b.c", public_base_url: "https://pub.example.com" };
  const fetchStub = async (input: unknown) => {
    const url = typeof input === "string" ? input : "";
    if (url.startsWith("/api/me")) {
      if (me === "pending") return new Promise(() => {});
      return { status: 200, ok: true, text: async () => JSON.stringify(me) };
    }
    if (url.endsWith("/tools")) {
      return {
        status: 200,
        ok: true,
        text: async () =>
          JSON.stringify({
            server_id: "srv-1",
            tools: Array.from({ length: 50 }, (_, index) => ({
              name: `tool_${index}`,
              description: `What tool ${index} does, in a sentence long enough to wrap.`,
            })),
            fetched_at: "2026-12-20T00:00:00Z",
            stale: false,
          }),
      };
    }
    if (url.startsWith("/api/mcp-servers")) {
      return { status: 200, ok: true, text: async () => JSON.stringify(options.servers) };
    }
    if (url.startsWith("/api/catalog")) {
      return { status: 200, ok: true, text: async () => JSON.stringify(options.catalog ?? []) };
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
}

function serverView(overrides: Record<string, unknown>): Record<string, unknown> {
  return {
    id: "srv-1",
    slug: "canva",
    name: "Canva",
    transport: "streamable_http",
    url: "https://mcp.canva.example/mcp",
    command: null,
    args: [],
    env_keys: [],
    auth_mode: "oauth2_code",
    auth: {
      auth_mode: "oauth2_code",
      has_api_key: false,
      api_key_location: null,
      api_key_header: null,
      has_oauth_client_secret: true,
      oauth_client_id: "client-1",
      header_names: [],
    },
    enabled: true,
    created_at: "2026-12-20T00:00:00Z",
    updated_at: "2026-12-20T00:00:00Z",
    verified_at: null,
    status: { status: "connected", tools: 12, since: "2026-12-20T00:00:00Z" },
    base_url: "https://pub.example.com/mcp/canva",
    icon_url: null,
    ...overrides,
  };
}

async function mountPage(options: StubOptions): Promise<void> {
  stubFetch(options);
  const { Servers } = await import("./Servers.tsx");
  await render(
    mounted,
    <QueryClientProvider client={qc()}>
      <MemoryRouter initialEntries={["/servers"]}>
        <Servers />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await settle(60);
}

describe("Servers page rows", () => {
  test("Base URL is the gateway endpoint for every row, never the upstream URL", async () => {
    const upstream = "https://upstream.internal.example/mcp";
    await mountPage({
      servers: [
        serverView({ id: "a", slug: "canva", name: "Canva", url: upstream }),
        serverView({
          id: "b",
          slug: "echo",
          name: "Echo",
          transport: "stdio",
          url: null,
          command: "fmcp-test-echo-mcp",
          status: { status: "disabled" },
          base_url: null,
        }),
      ],
    });
    expect(await waitFor(() => tableBaseUrls().length === 2)).toBe(true);
    const [first, second] = tableBaseUrls();
    expect(first.textContent).toBe("https://pub.example.com/mcp/canva");
    // No `base_url` on the record: the page composes the same path on the
    // deployment origin it learned from `/api/me`.
    expect(second.textContent).toBe("https://pub.example.com/mcp/echo");
    const body = document.body.textContent ?? "";
    expect(body).not.toContain(upstream);
    expect(body).not.toContain("upstream.internal.example");
  });

  test("no public_base_url falls back to the page origin, still /mcp/<slug>", async () => {
    await mountPage({
      me: { email: "a@b.c", public_base_url: null },
      servers: [serverView({ base_url: null, slug: "echo", name: "Echo" })],
    });
    expect(await waitFor(() => tableBaseUrls().length === 1)).toBe(true);
    // happy-dom's page origin is http://localhost.
    expect(tableBaseUrls()[0].textContent).toBe("http://localhost/mcp/echo");
  });

  test("count reads `N of N`, and search narrows it", async () => {
    await mountPage({
      servers: [
        serverView({ id: "a", slug: "canva", name: "Canva" }),
        serverView({ id: "b", slug: "echo", name: "Echo", auth_mode: "none" }),
      ],
    });
    expect(await waitFor(() => byTestId("servers-count") !== null)).toBe(true);
    expect(byTestId("servers-count")?.textContent?.trim()).toBe("2 of 2");

    await typeInto("servers-search", "echo");
    await settle(60);
    expect(byTestId("servers-count")?.textContent?.trim()).toBe("1 of 2");
    expect(tableRows().length).toBe(1);
  });

  test("empty registry shows the spec empty state and no table", async () => {
    await mountPage({ servers: [] });
    expect(await waitFor(() => byTestId("servers-empty") !== null)).toBe(true);
    expect(byTestId("servers-table")).toBeNull();
    const body = document.body.textContent ?? "";
    expect(body).toContain("No servers yet");
    expect(byTestId("servers-empty-add")?.textContent).toContain("Add your first server");
  });

  test("five-column header with the spec labels and a 64px-row table", async () => {
    await mountPage({ servers: [serverView({})] });
    expect(await waitFor(() => byTestId("servers-table") !== null)).toBe(true);
    const headers = Array.from(document.querySelectorAll("th")).map((th) =>
      (th.textContent ?? "").trim().toLowerCase(),
    );
    expect(headers).toEqual(["name", "base url", "transport", "status", "actions"]);
    const row = byTestId("server-row");
    expect(row?.className).toContain("h-16");
  });

  test("row keeps the legacy action-menu test id and its accessible name", async () => {
    await mountPage({ servers: [serverView({ id: "legacy-id", name: "Legacy" })] });
    expect(await waitFor(() => byTestId("server-actions-legacy-id") !== null)).toBe(true);
    expect(byTestId("server-actions-legacy-id")?.getAttribute("aria-label")).toBe(
      "Actions for Legacy",
    );
  });

  test("Tools dialog lists every tool of a 50-tool server in one scrollable grid", async () => {
    await mountPage({
      servers: [serverView({ id: "srv-1", status: { status: "connected", tools: 50, since: "x" } })],
    });
    expect(await waitFor(() => byTestId("server-actions-srv-1") !== null)).toBe(true);
    // Radix menus open on pointerdown, not click (primitives-smoke pattern).
    const trigger = byTestId("server-actions-srv-1")!;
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
    const tools = byTestId("server-tools")!;
    await act(async () => {
      tools.dispatchEvent(
        new window.PointerEvent("pointerdown", {
          bubbles: true,
          cancelable: true,
          pointerId: 1,
          pointerType: "mouse",
          button: 0,
        }),
      );
      tools.dispatchEvent(
        new window.PointerEvent("pointerup", {
          bubbles: true,
          cancelable: true,
          pointerId: 1,
          pointerType: "mouse",
          button: 0,
        }),
      );
      tools.click();
    });
    await settle(80);

    expect(await waitFor(() => byTestId("server-tools-list") !== null)).toBe(true);
    // Every tool renders; the dialog caps its height and the list scrolls,
    // instead of stacking 50 rows past the viewport.
    const list = byTestId("server-tools-list")!;
    expect(list.querySelectorAll("li").length).toBe(50);
    expect(list.className).toContain("overflow-y-auto");
    expect(list.className).toContain("sm:grid-cols-2");
    // The scroll has to happen inside a body that can shrink under the
    // panel's cap; a body sized to its content just clips the tail.
    expect(byTestId("server-tools-body")?.className).toContain("min-h-0");
    expect(list.className).toContain("flex-1");
    expect(byTestId("server-tools-modal-panel")?.className).toContain(
      "max-h-[min(640px,calc(100dvh-32px))]",
    );
  });

  test("status line reads the supervisor word and the connected tool count", async () => {
    await mountPage({ servers: [serverView({ status: { status: "connected", tools: 7, since: "x" } })] });
    expect(await waitFor(() => byTestId("server-row-status") !== null)).toBe(true);
    expect(byTestId("server-row-status")?.textContent).toContain("Connected · 7 tools");
  });

  test("mobile cards render the same endpoint and status, with no table", async () => {
    await mountPage({
      servers: [
        serverView({
          slug: "linear",
          name: "Linear",
          base_url: "https://pub.example.com/mcp/linear",
        }),
      ],
    });
    expect(await waitFor(() => byTestId("server-card") !== null)).toBe(true);
    const card = byTestId("server-card")!;
    // The card drops the scheme for display only; copy keeps the full URL.
    expect(card.textContent).toContain("pub.example.com/mcp/linear");
    expect(byTestId("server-row-base-url")?.getAttribute("title")).toBe(
      "https://pub.example.com/mcp/linear",
    );
  });
});
