// Dashboard page (`design-project/docs/design/specs/dashboard.md`,
// contracts §24): top bar, four stat cards from the summary fixture and
// the empty install, the Connect panel with four config blocks in spec
// order, Copy writing the exact displayed string with label/live-region
// feedback and failure state, no origin override control, and the 390px
// 2×2 grid semantics.
// bun + happy-dom; modules under test import after installDom().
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
import type { DashboardSummary } from "../api/dashboard";
import { TOKEN_PLACEHOLDER } from "../lib/connect.ts";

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
  await settle();
}

function json(status: number, body: unknown) {
  return { status, ok: status >= 200 && status < 300, text: async () => JSON.stringify(body) };
}

const FIXTURE: DashboardSummary = {
  servers: { total: 12, healthy: 10, degraded: 2 },
  virtual_mcp: { total: 3, tools: 27, upstreams: 5 },
  virtual_keys: { total: 4, expiring_this_week: 1 },
  requests_today: { total: 18402, p95_ms: 38, errors: 4, error_rate: 0.0002 },
};

const EMPTY: DashboardSummary = {
  servers: { total: 0, healthy: 0, degraded: 0 },
  virtual_mcp: { total: 0, tools: 0, upstreams: 0 },
  virtual_keys: { total: 0, expiring_this_week: 0 },
  requests_today: { total: 0, p95_ms: null, errors: 0, error_rate: 0 },
};

interface Calls {
  urls: string[];
}

function stubFetch(options: {
  summary?: DashboardSummary;
  me?: { email: string; public_base_url: string | null };
}): Calls {
  const calls: Calls = { urls: [] };
  const summary = options.summary ?? EMPTY;
  const me = options.me ?? { email: "alan@example.com", public_base_url: "https://fmcp.example.com" };
  const fetchStub = async (input: unknown) => {
    const url = typeof input === "string" ? input : String(input);
    calls.urls.push(url);
    if (url === "/api/dashboard/summary") return json(200, summary);
    if (url === "/api/me") return json(200, me);
    return json(404, { error: { code: "not_found", message: `no stub ${url}` } });
  };
  Object.defineProperty(globalThis, "fetch", {
    value: fetchStub,
    configurable: true,
    writable: true,
  });
  return calls;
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

async function mountPage(options: Parameters<typeof stubFetch>[0] = {}): Promise<Calls> {
  const calls = stubFetch(options);
  const { Dashboard } = await import("./Dashboard.tsx");
  await render(
    mounted,
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={["/"]}>
        <Dashboard />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await settle(80);
  return calls;
}

function cardValue(id: string): string | undefined {
  return byTestId(`dashboard-stat-${id}-value`)?.textContent?.trim();
}

function cardMeta(id: string): string | undefined {
  return byTestId(`dashboard-stat-${id}-meta`)?.textContent?.trim();
}

describe("Dashboard page", () => {
  test("top bar shows Dashboard, 240×36 search and an Add server link to /servers", async () => {
    await mountPage();
    expect(await waitFor(() => byTestId("dashboard-page") !== null)).toBe(true);
    expect(document.querySelector("h1")?.textContent).toBe("Dashboard");
    const search = byTestId("dashboard-search") as HTMLInputElement;
    expect(search).not.toBeNull();
    expect(search.getAttribute("aria-label")).toBe("Search dashboard");
    expect(search.className).toContain("w-[240px]");
    expect(search.className).toContain("h-9");
    const add = byTestId("dashboard-add-server")!;
    expect(add.getAttribute("href")).toBe("/servers");
    expect(add.textContent).toContain("Add server");
  });

  test("four cards show the exact fixture values and formatted meta", async () => {
    await mountPage({ summary: FIXTURE });
    expect(await waitFor(() => cardValue("servers") === "12")).toBe(true);
    expect(cardValue("servers")).toBe("12");
    expect(cardMeta("servers")).toBe("10 healthy · 2 degraded");
    expect(cardValue("virtual-mcp")).toBe("3");
    expect(cardMeta("virtual-mcp")).toBe("tools across 5 upstreams");
    expect(cardValue("virtual-keys")).toBe("4");
    expect(cardMeta("virtual-keys")).toBe("1 expiring this week");
    expect(cardValue("requests-today")).toBe("18,402");
    expect(cardMeta("requests-today")).toBe("p95 38ms · 0.02% errors");
    // Labels in spec order.
    const labels = Array.from(
      byTestId("dashboard-stats")!.querySelectorAll('[data-testid$="-value"]'),
    ).map((el) => el.parentElement?.querySelector("p")?.textContent);
    expect(labels).toEqual(["Servers", "Virtual MCP", "Virtual Keys", "Requests today"]);
  });

  test("empty install renders zeros with p95 — · 0.00% errors and no legacy empty CTA", async () => {
    await mountPage({ summary: EMPTY });
    expect(await waitFor(() => cardValue("servers") === "0")).toBe(true);
    expect(cardValue("servers")).toBe("0");
    expect(cardMeta("servers")).toBe("0 healthy · 0 degraded");
    expect(cardValue("virtual-mcp")).toBe("0");
    expect(cardMeta("virtual-mcp")).toBe("tools across 0 upstreams");
    expect(cardValue("virtual-keys")).toBe("0");
    expect(cardMeta("virtual-keys")).toBe("0 expiring this week");
    expect(cardValuesSettled()).toBe(true);
    expect(cardValue("requests-today")).toBe("0");
    expect(cardMeta("requests-today")).toBe("p95 — · 0.00% errors");
    expect(byTestId("dashboard-empty")).toBeNull();
    expect(byTestId("dashboard-empty-cta")).toBeNull();
  });

  test("Connect panel shows the endpoint from public_base_url, HTTP · bearer auth and four blocks in spec order", async () => {
    await mountPage({ summary: FIXTURE });
    expect(await waitFor(() => byTestId("dashboard-config-claude-code") !== null)).toBe(true);
    expect(byTestId("dashboard-connect-endpoint")?.textContent).toBe("fmcp.example.com/mcp");
    expect(byTestId("dashboard-connect-auth")?.textContent).toBe("HTTP · bearer auth");
    const blocks = Array.from(byTestId("dashboard-connect-grid")!.children).map((el) =>
      el.getAttribute("data-testid"),
    );
    expect(blocks).toEqual([
      "dashboard-config-claude-code",
      "dashboard-config-cursor",
      "dashboard-config-vscode",
      "dashboard-config-codex",
    ]);
    // Paths and languages per spec.
    expect(byTestId("dashboard-config-claude-code")?.getAttribute("data-language")).toBe("shell");
    expect(byTestId("dashboard-config-claude-code")?.textContent).toContain("shell");
    expect(byTestId("dashboard-config-cursor")?.textContent).toContain("~/.cursor/mcp.json");
    expect(byTestId("dashboard-config-vscode")?.textContent).toContain(".vscode/mcp.json");
    expect(byTestId("dashboard-config-codex")?.textContent).toContain("~/.codex/config.toml");
    // Every block carries the placeholder only.
    const all = document.body.textContent ?? "";
    for (const id of ["claude-code", "cursor", "vscode", "codex"]) {
      expect(byTestId(`dashboard-config-${id}-code`)?.textContent).toContain(TOKEN_PLACEHOLDER);
    }
    expect(all).toContain("https://fmcp.example.com/mcp");
    // No override input anywhere: no text field mentions a base URL or
    // override, and no stored override surface exists.
    for (const input of Array.from(document.querySelectorAll("input"))) {
      const hints = [
        input.id,
        input.getAttribute("data-testid"),
        input.getAttribute("aria-label"),
        input.getAttribute("placeholder"),
      ]
        .filter(Boolean)
        .join(" ");
      expect(hints).not.toMatch(/override|base\s*url/i);
    }
    // Storage access would throw if an override persisted; the page does
    // not touch it at all.
    expect(Object.keys(window.localStorage).length).toBe(0);
    expect(Object.keys(window.sessionStorage).length).toBe(0);
  });

  test("falls back to the page origin when public_base_url is null", async () => {
    await mountPage({
      summary: FIXTURE,
      me: { email: "alan@example.com", public_base_url: null },
    });
    expect(await waitFor(() => byTestId("dashboard-connect-endpoint") !== null)).toBe(true);
    const origin = window.location.origin.replace(/^https?:\/\//, "");
    expect(byTestId("dashboard-connect-endpoint")?.textContent).toBe(`${origin}/mcp`);
    expect(byTestId("dashboard-config-claude-code-code")?.textContent).toContain(
      `${window.location.origin}/mcp`,
    );
  });

  test("each Copy writes the exact displayed string and updates label, check and live region", async () => {
    const written = stubClipboard(async () => {});
    await mountPage({ summary: FIXTURE });
    expect(await waitFor(() => byTestId("dashboard-config-claude-code-copy") !== null)).toBe(true);

    for (const [id, client] of [
      ["claude-code", "Claude Code"],
      ["cursor", "Cursor"],
      ["vscode", "VS Code"],
      ["codex", "Codex"],
    ] as const) {
      const code = byTestId(`dashboard-config-${id}-code`)!.textContent ?? "";
      const button = byTestId(`dashboard-config-${id}-copy`)!;
      expect(button.getAttribute("aria-label")).toBe(`Copy ${client} config`);
      expect(button.textContent?.trim()).toBe("Copy");
      await click(`dashboard-config-${id}-copy`);
      expect(written[written.length - 1]).toBe(code);
      expect(written[written.length - 1]).toContain(TOKEN_PLACEHOLDER);
      expect(button.textContent?.trim()).toBe("Copied");
      expect(button.querySelector("svg")).not.toBeNull();
      expect(byTestId(`dashboard-config-${id}-status`)?.textContent?.trim()).toBe(
        `${client} config copied`,
      );
      // Width stays reserved (fixed 88px) so the label swap never shifts layout.
      expect(button.className).toContain("w-[88px]");
    }
  });

  test("clipboard failure reads Copy failed in destructive colour, keeps code visible and announces it", async () => {
    stubClipboard(async () => {
      throw new Error("denied");
    });
    await mountPage({ summary: FIXTURE });
    expect(await waitFor(() => byTestId("dashboard-config-codex-copy") !== null)).toBe(true);
    await click("dashboard-config-codex-copy");
    const button = byTestId("dashboard-config-codex-copy")!;
    expect(button.textContent?.trim()).toBe("Copy failed");
    expect(button.className).toContain("text-destructive");
    expect(byTestId("dashboard-config-codex-status")?.textContent?.trim()).toBe(
      "Could not copy Codex config",
    );
    // Code remains visible for manual copy.
    expect(byTestId("dashboard-config-codex-code")?.textContent).toContain(
      "bearer_token_env_var = \"FMCP_TOKEN\"",
    );
  });

  test("Copied label returns to Copy after 1.5s", async () => {
    stubClipboard(async () => {});
    await mountPage({ summary: FIXTURE });
    expect(await waitFor(() => byTestId("dashboard-config-cursor-copy") !== null)).toBe(true);
    await click("dashboard-config-cursor-copy");
    expect(byTestId("dashboard-config-cursor-copy")?.textContent?.trim()).toBe("Copied");
    await settle(1700);
    expect(byTestId("dashboard-config-cursor-copy")?.textContent?.trim()).toBe("Copy");
  });

  test("stat cards lay out as 2×2 beneath 640px and one row at desktop", async () => {
    await mountPage({ summary: FIXTURE });
    expect(await waitFor(() => byTestId("dashboard-stats") !== null)).toBe(true);
    const grid = byTestId("dashboard-stats")!;
    expect(grid.className).toContain("grid-cols-2");
    expect(grid.className).toContain("lg:grid-cols-4");
    // Connect grid stacks on mobile and is 2×2 at md+.
    const connectGrid = byTestId("dashboard-connect-grid")!;
    expect(connectGrid.className).toContain("grid-cols-1");
    expect(connectGrid.className).toContain("md:grid-cols-2");
    expect(connectGrid.className).toContain("md:grid-rows-2");
  });

  test("summary poll is a single request and surfaces an error without hiding the cards", async () => {
    const calls = await mountPage({ summary: FIXTURE });
    expect(await waitFor(() => cardValue("servers") === "12")).toBe(true);
    expect(calls.urls.filter((url) => url === "/api/dashboard/summary").length).toBe(1);

    stubFetchError();
    const { Dashboard } = await import("./Dashboard.tsx");
    unmount(mounted);
    mounted = mount();
    await render(
      mounted,
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <MemoryRouter initialEntries={["/"]}>
          <Dashboard />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(await waitFor(() => byTestId("dashboard-error") !== null)).toBe(true);
    expect(byTestId("dashboard-stats")).not.toBeNull();
  });
});

function cardValuesSettled(): boolean {
  return (
    cardValue("servers") === "0" &&
    cardValue("virtual-mcp") === "0" &&
    cardValue("virtual-keys") === "0" &&
    cardValue("requests-today") === "0"
  );
}

function stubFetchError(): void {
  const fetchStub = async (input: unknown) => {
    const url = typeof input === "string" ? input : String(input);
    if (url === "/api/dashboard/summary") {
      return json(500, { error: { code: "storage_error", message: "db down" } });
    }
    if (url === "/api/me") {
      return json(200, { email: "alan@example.com", public_base_url: null });
    }
    return json(404, { error: { code: "not_found", message: `no stub ${url}` } });
  };
  Object.defineProperty(globalThis, "fetch", {
    value: fetchStub,
    configurable: true,
    writable: true,
  });
}
