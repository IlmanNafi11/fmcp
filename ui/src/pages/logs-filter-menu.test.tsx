// Log Filter Menu (`design-project/docs/design/specs/logs.md`,
// `components.md` → Log Filter Menu): one 224px component rendered as
// four instances. Option ticks move with the pointer, only Apply commits;
// Reset clears the axis and closes; Escape returns focus to the input;
// focus stays trapped in the open panel; options and counts come from the
// §23 envelope facets (never constants).
// bun + happy-dom; modules under test import after installDom().
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { useMemo, useState } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

import {
  act,
  installDom,
  mount,
  render,
  uninstallDom,
  unmount,
  type Mounted,
} from "../components/dom-harness";
import type { EventFacets, EventView, EventsEnvelope } from "../api/events";
import type { LogFilterMenu as LogFilterMenuComponent } from "./views/logs/LogFilterMenu";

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

const FACETS: EventFacets = {
  level: { debug: 2, info: 4, warn: 2, error: 2 },
  source: [
    { source: "server:srv-canva", count: 3 },
    { source: "server:srv-notion", count: 2 },
    { source: "server:srv-linear", count: 3 },
    { source: "vmcp:vm-design", count: 2 },
    { source: "union", count: 0 },
  ],
  virtual_key: [
    { id: "key-1", display_id: "fmk_0000-0000-0000-0000-000000004f2a", count: 5 },
    { id: "key-2", display_id: "fmk_0000-0000-0000-0000-000000008b21", count: 2 },
    { id: "key-3", display_id: "fmk_0000-0000-0000-0000-00000000c3d4", count: 2 },
    { id: "key-4", display_id: "fmk_0000-0000-0000-0000-00000000e5f6", count: 1 },
  ],
  account: [
    { id: "acct-canva-personal", label: "Canva personal", count: 1 },
    { id: "acct-canva-work", label: "Canva work", count: 2 },
    { id: "acct-notion-work", label: "Notion work", count: 2 },
  ],
};

const SERVERS = [
  { id: "srv-canva", slug: "canva", name: "Canva" },
  { id: "srv-notion", slug: "notion", name: "Notion" },
  { id: "srv-linear", slug: "linear", name: "Linear" },
];
const VMCPS = [{ id: "vm-design", slug: "design", name: "Design and docs" }];

interface HarnessLog {
  applies: Array<{ axis: string; value: string }>;
  resets: string[];
}

function MenuHarness({ log }: { log: HarnessLog }) {
  const [values, setValues] = useState<Record<string, string>>({
    level: "",
    source: "",
    account: "",
    key: "",
  });
  const [openAxis, setOpenAxis] = useState<string | null>(null);
  const options = useMemo(() => {
    const total = FACETS.source.reduce((sum, facet) => sum + facet.count, 0);
    const sourceLabel = (source: string): string => {
      if (source.startsWith("server:")) {
        const id = source.slice("server:".length);
        return SERVERS.find((s) => s.id === id)?.name ?? id;
      }
      if (source.startsWith("vmcp:")) {
        const id = source.slice("vmcp:".length);
        return VMCPS.find((v) => v.id === id)?.name ?? id;
      }
      return source === "union" ? "Union" : source;
    };
    return {
      level: [
        {
          value: "",
          label: "All levels",
          count: FACETS.level.debug + FACETS.level.info + FACETS.level.warn + FACETS.level.error,
        },
        { value: "error", label: "Error", count: FACETS.level.error, level: "error" as const },
        { value: "warn", label: "Warn", count: FACETS.level.warn, level: "warn" as const },
        { value: "info", label: "Info", count: FACETS.level.info, level: "info" as const },
        { value: "debug", label: "Debug", count: FACETS.level.debug, level: "debug" as const },
      ],
      source: [
        { value: "", label: "All servers", count: total },
        ...FACETS.source.map((facet) => ({
          value: facet.source,
          label: sourceLabel(facet.source),
          count: facet.count,
        })),
      ],
      account: [
        { value: "", label: "All accounts", count: 5 },
        ...FACETS.account.map((facet) => ({
          value: facet.id,
          label: facet.label,
          count: facet.count,
        })),
      ],
      key: [
        { value: "", label: "All keys", count: 10 },
        ...FACETS.virtual_key.map((facet) => ({
          value: facet.id,
          label: facet.display_id,
          count: facet.count,
        })),
      ],
    };
  }, []);
  return (
    <div>
      {(["level", "source", "account", "key"] as const).map((axis) => (
        <LogFilterMenuImpl
          key={axis}
          axis={axis}
          options={options[axis]}
          value={values[axis]}
          open={openAxis === axis}
          onOpenChange={(open) => setOpenAxis(open ? axis : null)}
          onApply={(value) => {
            log.applies.push({ axis, value });
            setValues((current) => ({ ...current, [axis]: value }));
          }}
          onReset={() => {
            log.resets.push(axis);
            setValues((current) => ({ ...current, [axis]: "" }));
          }}
        />
      ))}
    </div>
  );
}

let LogFilterMenuImpl: typeof LogFilterMenuComponent;

function mountHarness(): HarnessLog {
  const log: HarnessLog = { applies: [], resets: [] };
  return log;
}

async function renderHarness(log: HarnessLog): Promise<void> {
  ({ LogFilterMenu: LogFilterMenuImpl } = await import("./views/logs/LogFilterMenu.tsx"));
  await render(mounted, <MenuHarness log={log} />);
  await settle();
}

// The real Logs page backed by the envelope endpoints.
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
    status: { status: "connected", tools: 12, since: "2026-12-20T00:00:00Z" },
    base_url: null,
    icon_url: null,
  };
}

function vmcpView(id: string, slug: string, name: string): Record<string, unknown> {
  return {
    id,
    slug,
    name,
    description: null,
    created_at: "2026-12-20T00:00:00Z",
    updated_at: "2026-12-20T00:00:00Z",
    enabled: true,
    base_url: null,
    server_count: 1,
    tools_exposed: 12,
    tools_total: 12,
    tools: [{ server_id: "srv-canva", tool_pattern: "*", mode: "include" }],
  };
}

function eventRow(index: number, overrides: Partial<EventView>): EventView {
  return {
    id: 10 - index,
    at: `2026-12-25T14:${String(9 - index).padStart(2, "0")}:31Z`,
    level: "info",
    kind: "gateway",
    server_id: "srv-canva",
    vmcp_id: null,
    endpoint: "server",
    virtual_key_id: "key-1",
    virtual_key_display_id: FACETS.virtual_key[0].display_id,
    account_id: null,
    account_label: null,
    duration_ms: 40,
    outcome: "ok",
    message: "tools/call canva_design completed",
    detail: null,
    ...overrides,
  };
}

// 10 events: error 2, warn 2, info 4, debug 2; canva 3, notion 2, linear 3, vm-design 2; keys 5/2/2/1.
const EVENTS: EventView[] = [
  eventRow(0, { level: "error", server_id: "srv-canva", outcome: "error", account_id: "acct-canva-work", account_label: "Canva work", message: "tools/call failed: upstream returned 502" }),
  eventRow(1, { level: "error", server_id: "srv-notion", outcome: "error", account_id: "acct-notion-work", account_label: "Notion work", message: "tools/call failed: timed out" }),
  eventRow(2, { level: "warn", server_id: "srv-linear", message: "tools/call excluded by rules: x" }),
  eventRow(3, { level: "warn", server_id: null, vmcp_id: "vm-design", endpoint: "vmcp", virtual_key_id: "key-2", virtual_key_display_id: FACETS.virtual_key[1].display_id, message: "forbidden: no grant" }),
  eventRow(4, { server_id: "srv-canva", account_id: "acct-canva-work", account_label: "Canva work", message: "tools/call canva_design completed" }),
  eventRow(5, { server_id: "srv-linear", virtual_key_id: "key-2", virtual_key_display_id: FACETS.virtual_key[1].display_id, message: "tools/call linear_list completed" }),
  eventRow(6, { server_id: null, vmcp_id: "vm-design", endpoint: "vmcp", virtual_key_id: "key-3", virtual_key_display_id: FACETS.virtual_key[2].display_id, message: "tools/call design_search completed" }),
  eventRow(7, { server_id: null, endpoint: "union", virtual_key_id: "key-3", virtual_key_display_id: FACETS.virtual_key[2].display_id, message: "initialize completed" }),
  eventRow(8, { level: "debug", server_id: "srv-canva", account_id: "acct-canva-personal", account_label: "Canva personal", message: "tools/list (12 tools)" }),
  eventRow(9, { level: "debug", server_id: "srv-notion", virtual_key_id: "key-4", virtual_key_display_id: FACETS.virtual_key[3].display_id, account_id: "acct-notion-work", account_label: "Notion work", message: "tools/list (9 tools)" }),
];

function envelopeFor(events: EventView[], params: URLSearchParams): EventsEnvelope {
  const level = params.get("level");
  const source = params.get("source");
  const account = params.get("account_id");
  const key = params.get("virtual_key_id");
  const bucket = (event: EventView): string => {
    if (event.server_id !== null) return `server:${event.server_id}`;
    if (event.vmcp_id !== null) return `vmcp:${event.vmcp_id}`;
    if (event.endpoint === "union") return "union";
    return "gateway";
  };
  const matches = (event: EventView, ignore?: "level" | "source" | "account" | "key"): boolean =>
    (ignore === "level" || level === null || event.level === level) &&
    (ignore === "source" || source === null || bucket(event) === source) &&
    (ignore === "account" || account === null || event.account_id === account) &&
    (ignore === "key" || key === null || event.virtual_key_id === key);
  const items = events
    .filter((event) => matches(event))
    .sort((a, b) => (a.at < b.at ? 1 : a.at > b.at ? -1 : b.id - a.id));
  const levelCounts: Record<string, number> = { debug: 0, info: 0, warn: 0, error: 0 };
  for (const event of events) {
    if (matches(event, "level")) levelCounts[event.level] += 1;
  }
  const sourceTotals = new Map<string, number>();
  for (const event of events) sourceTotals.set(bucket(event), 0);
  for (const event of events) {
    if (matches(event, "source")) {
      const b = bucket(event);
      sourceTotals.set(b, (sourceTotals.get(b) ?? 0) + 1);
    }
  }
  const keyLabels = new Map<string, string>();
  for (const event of [...events].sort((a, b) => (a.at < b.at ? -1 : 1))) {
    if (event.virtual_key_id !== null && event.virtual_key_display_id !== null) {
      keyLabels.set(event.virtual_key_id, event.virtual_key_display_id);
    }
  }
  const keyCounts = new Map<string, number>();
  for (const event of events) {
    if (event.virtual_key_id !== null && matches(event, "key")) {
      keyCounts.set(event.virtual_key_id, (keyCounts.get(event.virtual_key_id) ?? 0) + 1);
    }
  }
  const accountLabels = new Map<string, string>();
  for (const event of [...events].sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : a.id - b.id))) {
    if (event.account_id !== null && event.account_label !== null) {
      accountLabels.set(event.account_id, event.account_label);
    }
  }
  const accountCounts = new Map<string, number>();
  for (const event of events) {
    if (event.account_id !== null && matches(event, "account")) {
      accountCounts.set(event.account_id, (accountCounts.get(event.account_id) ?? 0) + 1);
    }
  }
  return {
    day: "2026-12-25",
    total: EVENTS.length,
    filtered_total: items.length,
    items,
    facets: {
      level: {
        debug: levelCounts.debug,
        info: levelCounts.info,
        warn: levelCounts.warn,
        error: levelCounts.error,
      },
      source: [...sourceTotals.entries()].map(([source, count]) => ({ source, count })),
      virtual_key: [...keyLabels.entries()].map(([id, display_id]) => ({
        id,
        display_id,
        count: keyCounts.get(id) ?? 0,
      })),
      account: [...accountLabels.entries()]
        .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
        .map(([id, label]) => ({ id, label, count: accountCounts.get(id) ?? 0 })),
    },
  };
}

interface LogsStore {
  requests: string[];
}

const LIFECYCLE_ROW: EventView = {
  id: 1,
  at: "2026-12-25T13:10:00Z",
  level: "info",
  kind: "lifecycle",
  server_id: "srv-canva",
  vmcp_id: null,
  endpoint: null,
  virtual_key_id: null,
  virtual_key_display_id: null,
  account_id: null,
  account_label: null,
  duration_ms: null,
  outcome: null,
  message: "connected",
  detail: null,
};

function stubLogsFetch(events: EventView[]): LogsStore {
  const store: LogsStore = { requests: [] };
  const fetchStub = async (input: unknown) => {
    const url = typeof input === "string" ? input : String(input);
    if (url === "/api/mcp-servers") {
      return json(
        200,
        SERVERS.map((server) => serverView(server.id, server.slug, server.name)),
      );
    }
    if (url === "/api/virtual-mcp") {
      return json(200, VMCPS.map((vmcp) => vmcpView(vmcp.id, vmcp.slug, vmcp.name)));
    }
    if (url === "/api/virtual-keys") {
      return json(
        200,
        FACETS.virtual_key.map((key, index) => ({
          id: key.id,
          name: `Key ${key.id}`,
          display_id: key.display_id,
          created_at: "2026-12-12T08:00:00Z",
          expires_at: "2027-03-12T08:00:00Z",
          revoked_at: null,
          last_used_at: null,
          status: index === 1 ? "revoked" : "active",
          expiry_preset: "90d",
          created_by_email: "alan@example.com",
          rotation_count: 0,
          rotated_from_id: null,
          grants_summary: { server_ids: ["srv-canva"], vmcp_ids: [], scoped_rows: 0 },
        })),
      );
    }
    if (url.startsWith("/api/events")) {
      store.requests.push(url);
      const parsed = new URL(url, "http://localhost");
      return json(200, envelopeFor(events, parsed.searchParams));
    }
    return json(404, { error: { code: "not_found", message: `no stub ${url}` } });
  };
  Object.defineProperty(globalThis, "fetch", {
    value: fetchStub,
    configurable: true,
    writable: true,
  });
  return store;
}

async function mountLogsPage(events: EventView[]): Promise<LogsStore> {
  const store = stubLogsFetch(events);
  const { Logs } = await import("./Logs.tsx");
  await render(
    mounted,
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <Logs />
    </QueryClientProvider>,
  );
  await settle(60);
  return store;
}

function levelPanelOptions(axis: string): HTMLElement[] {
  const panel = byTestId(`logs-filter-${axis}-panel`);
  if (panel === null) return [];
  return Array.from(panel.querySelectorAll('[role="option"]')) as HTMLElement[];
}

describe("Log Filter Menu", () => {
  test("Level panel lists All + four levels whose counts sum to the day total", async () => {
    const store = await mountLogsPage(EVENTS);
    expect(await waitFor(() => document.querySelectorAll('[data-testid="log-row"]').length > 0)).toBe(true);
    await click("logs-filter-level-trigger");
    const options = levelPanelOptions("level");
    expect(options.length).toBe(5);
    expect(options.map((o) => o.getAttribute("aria-label"))).toEqual([
      "All levels, 10 events, selected",
      "Error, 2 events",
      "Warn, 2 events",
      "Info, 4 events",
      "Debug, 2 events",
    ]);
    // Every level option has a 6px dot except All.
    expect(options.slice(1).every((o) => o.querySelector("span.rounded-full") !== null)).toBe(
      true,
    );
    expect(byTestId("logs-filter-level-total")?.textContent).toBe("10 events");
    // Opening the menu does not refetch.
    expect(store.requests.length).toBe(1);
  });

  test("all four panels are 224px wide and show axis header + total", async () => {
    await mountLogsPage(EVENTS);
    expect(await waitFor(() => byTestId("logs-filter-level-trigger") !== null)).toBe(true);
    for (const axis of ["level", "source", "account", "key"] as const) {
      await click(`logs-filter-${axis}-trigger`);
      const panel = byTestId(`logs-filter-${axis}-panel`);
      expect(panel).not.toBeNull();
      expect(panel!.className).toContain("w-[224px]");
      expect(byTestId(`logs-filter-${axis}-total`)?.textContent).toBe(
        axis === "account" ? "5 events" : "10 events",
      );
      expect(byTestId(`logs-filter-${axis}-reset`)).not.toBeNull();
      expect(byTestId(`logs-filter-${axis}-apply`)).not.toBeNull();
    }
  });

  test("with Level = Error applied, Server counts follow Level=Error and zero options stay listed", async () => {
    await mountLogsPage(EVENTS);
    expect(await waitFor(() => byTestId("logs-filter-level-trigger") !== null)).toBe(true);
    await click("logs-filter-level-trigger");
    await click("logs-filter-option-level-error");
    await click("logs-filter-level-apply");

    await click("logs-filter-source-trigger");
    const options = levelPanelOptions("source");
    const labels = options.map((o) => o.getAttribute("aria-label"));
    expect(labels).toContain("All servers, 2 events, selected");
    expect(labels).toContain("Canva, 1 event");
    expect(labels).toContain("Notion, 1 event");
    // Linear and Design and docs match no Error rows: kept at 0.
    expect(labels).toContain("Linear, 0 events");
    expect(labels).toContain("Design and docs, 0 events");

    // Level menu still lists all four levels regardless of the level filter.
    await click("logs-filter-level-trigger");
    expect(levelPanelOptions("level").map((o) => o.getAttribute("aria-label"))).toContain(
      "Debug, 2 events",
    );
  });

  test("Reset clears only its own axis, closes and does not apply the drafted option", async () => {
    await mountLogsPage(EVENTS);
    expect(await waitFor(() => byTestId("logs-filter-level-trigger") !== null)).toBe(true);
    await click("logs-filter-level-trigger");
    await click("logs-filter-option-level-warn");
    await click("logs-filter-level-apply");
    expect(byTestId("logs-filter-level-trigger")?.textContent).toContain("Warn");

    await click("logs-filter-source-trigger");
    await click("logs-filter-option-source-server:srv-linear");
    await click("logs-filter-source-apply");
    expect(byTestId("logs-filter-source-trigger")?.textContent).toContain("Linear");

    // Open Level, draft Debug, then Reset: Debug is not applied; Source stays Linear.
    await click("logs-filter-level-trigger");
    await click("logs-filter-option-level-debug");
    const before = byTestId("logs-filter-level-panel");
    expect(before).not.toBeNull();
    await click("logs-filter-level-reset");
    expect(byTestId("logs-filter-level-panel")).toBeNull();
    expect(byTestId("logs-filter-level-trigger")?.textContent).toContain("Level");
    expect(byTestId("logs-filter-source-trigger")?.textContent).toContain("Linear");
  });

  test("Apply commits the highlighted option and closes; Reset calls onReset only", async () => {
    const log = mountHarness();
    await renderHarness(log);

    await click("logs-filter-level-trigger");
    await click("logs-filter-option-level-warn");
    // Highlighting moves the tick but does not commit.
    expect(log.applies).toEqual([]);
    expect(byTestId("logs-filter-option-level-warn")?.getAttribute("aria-selected")).toBe("true");
    expect(byTestId("logs-filter-option-level-all")?.getAttribute("aria-selected")).toBe("false");
    expect(byTestId("logs-filter-level-trigger")?.textContent).toContain("Level");

    await click("logs-filter-level-apply");
    expect(log.applies).toEqual([{ axis: "level", value: "warn" }]);
    expect(byTestId("logs-filter-level-panel")).toBeNull();
    expect(byTestId("logs-filter-level-trigger")?.textContent).toContain("Warn");
    expect(document.activeElement).toBe(byTestId("logs-filter-level-trigger"));

    await click("logs-filter-source-trigger");
    await click("logs-filter-source-reset");
    expect(log.resets).toEqual(["source"]);
    expect(log.applies.length).toBe(1);
    expect(byTestId("logs-filter-level-trigger")?.textContent).toContain("Warn");
  });

  test("changing one axis leaves the others applied and refetches once on Apply", async () => {
    const store = await mountLogsPage(EVENTS);
    expect(await waitFor(() => byTestId("logs-filter-level-trigger") !== null)).toBe(true);
    const initial = store.requests.length;

    await click("logs-filter-level-trigger");
    await click("logs-filter-option-level-error");
    await click("logs-filter-level-apply");
    await waitFor(() => store.requests.some((url) => url.includes("level=error")));

    await click("logs-filter-source-trigger");
    await click("logs-filter-option-source-server:srv-canva");
    await click("logs-filter-source-apply");
    expect(
      await waitFor(() =>
        store.requests.some(
          (url) => url.includes("level=error") && url.includes("source=server%3Asrv-canva"),
        ),
      ),
    ).toBe(true);
    expect(store.requests.length).toBeGreaterThan(initial);
    // Both inputs carry their values.
    expect(byTestId("logs-filter-level-trigger")?.textContent).toContain("Error");
    expect(byTestId("logs-filter-source-trigger")?.textContent).toContain("Canva");
    expect(byTestId("logs-filter-level-clear")).not.toBeNull();
    expect(byTestId("logs-filter-source-clear")).not.toBeNull();
    // Fresh request never uses Radix sentinels or empty values.
    for (const url of store.requests) {
      expect(url).not.toContain("level=ALL");
      expect(url).not.toContain("source=&");
      expect(url).not.toContain("=&");
    }
  });

  test("combobox ARIA, keyboard open, arrow navigation, Escape focus return and Tab trap", async () => {
    await mountLogsPage(EVENTS);
    expect(await waitFor(() => byTestId("logs-filter-level-trigger") !== null)).toBe(true);
    const trigger = byTestId("logs-filter-level-trigger")!;
    expect(trigger.getAttribute("role")).toBe("combobox");
    expect(trigger.getAttribute("aria-haspopup")).toBe("listbox");
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(trigger.getAttribute("aria-label")).toBe("Filter by level");

    // Keyboard open with ArrowDown; focus lands on the selected (All) option.
    await act(async () => {
      trigger.focus();
      trigger.dispatchEvent(new window.KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    });
    await settle();
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    expect(trigger.getAttribute("aria-controls")).toBe("logs-filter-panel-level");
    expect(byTestId("logs-filter-level-listbox")?.getAttribute("aria-label")).toBe("Level");
    expect(document.activeElement).toBe(byTestId("logs-filter-option-level-all"));

    // ArrowDown moves focus through options (wrapping).
    await act(async () => {
      document.activeElement!.dispatchEvent(
        new window.KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
      );
    });
    await settle();
    expect(document.activeElement).toBe(byTestId("logs-filter-option-level-error"));

    // Tab traps focus inside the panel (reaches Reset/Apply and wraps).
    const seen = new Set<HTMLElement>();
    for (let i = 0; i < 12; i++) {
      await act(async () => {
        document.activeElement!.dispatchEvent(
          new window.KeyboardEvent("keydown", { key: "Tab", bubbles: true }),
        );
      });
      seen.add(document.activeElement as HTMLElement);
      expect(byTestId("logs-filter-level-panel")!.contains(document.activeElement)).toBe(true);
    }
    expect(seen.has(byTestId("logs-filter-level-reset")!)).toBe(true);
    expect(seen.has(byTestId("logs-filter-level-apply")!)).toBe(true);

    // Escape closes and returns focus to the input.
    await act(async () => {
      document.activeElement!.dispatchEvent(
        new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
    await settle();
    expect(byTestId("logs-filter-level-panel")).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // Clear button is separately named and resets only its axis.
    await click("logs-filter-source-trigger");
    await click("logs-filter-option-source-server:srv-canva");
    await click("logs-filter-source-apply");
    await click("logs-filter-level-trigger");
    await click("logs-filter-option-level-error");
    await click("logs-filter-level-apply");
    expect(trigger.getAttribute("aria-label")).toBe("Filter by level: Error");
    expect(byTestId("logs-filter-level-clear")?.getAttribute("aria-label")).toBe(
      "Clear level filter",
    );
    await click("logs-filter-level-trigger");
    await click("logs-filter-level-reset");
    expect(byTestId("logs-filter-level-clear")).toBeNull();
    expect(byTestId("logs-filter-source-trigger")?.textContent).toContain("Canva");
  });

  test("account menu lists frozen labels/counts from facets and applies account_id", async () => {
    const store = await mountLogsPage(EVENTS);
    expect(await waitFor(() => byTestId("logs-filter-account-trigger") !== null)).toBe(true);
    await click("logs-filter-account-trigger");
    const options = levelPanelOptions("account");
    const labels = options.map((o) => o.getAttribute("aria-label"));
    expect(labels).toContain("All accounts, 5 events, selected");
    expect(labels).toContain("Canva work, 2 events");
    expect(labels).toContain("Canva personal, 1 event");
    expect(labels).toContain("Notion work, 2 events");
    expect(byTestId("logs-filter-account-total")?.textContent).toBe("5 events");

    await click("logs-filter-option-account-acct-canva-work");
    await click("logs-filter-account-apply");
    expect(
      await waitFor(() =>
        store.requests.some((url) => url.includes("account_id=acct-canva-work")),
      ),
    ).toBe(true);
    expect(byTestId("logs-filter-account-trigger")?.textContent).toContain("Canva work");
    expect(
      await waitFor(
        () =>
          document.querySelectorAll(
            '[data-testid="logs-table"] [data-testid="log-row"]',
          ).length === 2,
      ),
    ).toBe(true);
  });

  test("options render from the envelope facets, never constants", async () => {
    const serverKey: EventView = {
      ...LIFECYCLE_ROW,
      id: 2,
      virtual_key_id: "key-new",
      virtual_key_display_id: "fmk_0000-0000-0000-0000-000000001234",
      level: "info",
      message: "tools/list",
    };
    await mountLogsPage([LIFECYCLE_ROW, serverKey]);
    expect(await waitFor(() => byTestId("logs-filter-key-trigger") !== null)).toBe(true);

    await click("logs-filter-key-trigger");
    const keyOptions = levelPanelOptions("key");
    expect(keyOptions.length).toBe(2);
    expect(keyOptions[0].getAttribute("aria-label")).toBe("All keys, 1 event, selected");
    expect(keyOptions[1].getAttribute("aria-label")).toBe(
      "fmk_" + "•".repeat(12) + "1234, 1 event",
    );
    // Facet label is turned into the shared keyMask format.
    expect(keyOptions[1].textContent).toContain("fmk_" + "•".repeat(12) + "1234");
    expect(document.body.textContent).not.toContain("000000001234");
  });
});
