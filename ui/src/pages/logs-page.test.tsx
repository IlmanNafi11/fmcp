// Logs page (`design-project/docs/design/specs/logs.md`, contracts §23):
// empty default, the 5-column table with four level badges and the masked
// key, client-side search within filters, the no-match state and actions,
// and the paused Live tail counting new rows without moving the list.
// bun + happy-dom; modules under test import after installDom().
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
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

let mounted: Mounted;

beforeEach(() => {
  installDom();
  mounted = mount();
});

const realFetch = globalThis.fetch;
let queryClient: QueryClient;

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

function allTestId(id: string): HTMLElement[] {
  return Array.from(document.querySelectorAll(`[data-testid="${id}"]`)) as HTMLElement[];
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

/** Open a filter input, pick an option and press Apply. */
async function applyFilter(
  axis: "level" | "source" | "account" | "key",
  optionValue: string,
): Promise<void> {
  await click(`logs-filter-${axis}-trigger`);
  await click(`logs-filter-option-${axis}-${optionValue || "all"}`);
  await click(`logs-filter-${axis}-apply`);
}

async function typeSearch(text: string): Promise<void> {
  const input = byTestId("logs-search") as HTMLInputElement;
  input.focus();
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")?.set;
  await act(async () => {
    if (setter) setter.call(input, "");
    else input.value = "";
    input.dispatchEvent(new window.InputEvent("input", { bubbles: true }));
  });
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

function json(status: number, body: unknown) {
  return { status, ok: status >= 200 && status < 300, text: async () => JSON.stringify(body) };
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

const KEYS = [
  { id: "key-1", display_id: "fmk_0000-0000-0000-0000-000000004f2a", status: "active" },
  { id: "key-2", display_id: "fmk_0000-0000-0000-0000-000000008b21", status: "revoked" },
  { id: "key-3", display_id: "fmk_0000-0000-0000-0000-00000000c3d4", status: "active" },
  { id: "key-4", display_id: "fmk_0000-0000-0000-0000-00000000e5f6", status: "expired" },
];

function fullKey(overrides: Record<string, unknown>): Record<string, unknown> {
  return {
    id: String(overrides.id),
    name: `Key ${String(overrides.id)}`,
    display_id: String(overrides.display_id),
    created_at: "2026-12-12T08:00:00Z",
    expires_at: "2027-03-12T08:00:00Z",
    revoked_at: null,
    last_used_at: null,
    status: String(overrides.status),
    expiry_preset: "90d",
    created_by_email: "alan@example.com",
    rotation_count: 0,
    rotated_from_id: null,
    grants_summary: { server_ids: ["srv-canva"], vmcp_ids: [], scoped_rows: 0 },
  };
}

/** The Straye Logs fixture: 10 events, levels 2+2+4+2, sources 3+2+3+2, keys 5+2+2+1. */
function fixtureEvents(): EventView[] {
  const base = (index: number): Pick<EventView, "id" | "at" | "message"> => ({
    id: 100 - index,
    at: `2026-12-25T14:${String(9 - index).padStart(2, "0")}:31Z`,
    message: "",
  });
  const gateway = (
    index: number,
    overrides: Partial<EventView>,
  ): EventView => ({
    ...base(index),
    level: "info",
    kind: "gateway",
    server_id: null,
    vmcp_id: null,
    endpoint: "union",
    virtual_key_id: null,
    virtual_key_display_id: null,
    account_id: null,
    account_label: null,
    duration_ms: 40 + index,
    outcome: "ok",
    detail: null,
    ...overrides,
  });

  return [
    // error 2, key-1 x2, canva x1, notion x1
    gateway(0, {
      level: "error",
      server_id: "srv-canva",
      endpoint: "server",
      outcome: "error",
      virtual_key_id: "key-1",
      virtual_key_display_id: KEYS[0].display_id,
      message: "tools/call failed: upstream returned 502",
    }),
    gateway(1, {
      level: "error",
      server_id: "srv-notion",
      endpoint: "server",
      outcome: "error",
      virtual_key_id: "key-1",
      virtual_key_display_id: KEYS[0].display_id,
      message: "tools/call failed: upstream timed out",
    }),
    // warn 2: linear x1, vm-design x1; key-1, key-2
    gateway(2, {
      level: "warn",
      server_id: "srv-linear",
      endpoint: "server",
      virtual_key_id: "key-1",
      virtual_key_display_id: KEYS[0].display_id,
      message: "tools/call excluded by rules: linear_create",
    }),
    gateway(3, {
      level: "warn",
      vmcp_id: "vm-design",
      endpoint: "vmcp",
      virtual_key_id: "key-2",
      virtual_key_display_id: KEYS[1].display_id,
      message: "forbidden: key is not granted this virtual MCP",
    }),
    // info 4: canva x1, linear x1, vm-design x1, union x1; key-1, key-2, key-3, key-3
    gateway(4, {
      server_id: "srv-canva",
      endpoint: "server",
      virtual_key_id: "key-1",
      virtual_key_display_id: KEYS[0].display_id,
      message: "tools/call canva_design completed",
    }),
    gateway(5, {
      server_id: "srv-linear",
      endpoint: "server",
      virtual_key_id: "key-2",
      virtual_key_display_id: KEYS[1].display_id,
      message: "tools/call linear_list completed",
    }),
    gateway(6, {
      vmcp_id: "vm-design",
      endpoint: "vmcp",
      virtual_key_id: "key-3",
      virtual_key_display_id: KEYS[2].display_id,
      message: "tools/call design_search completed",
    }),
    gateway(7, {
      endpoint: "union",
      virtual_key_id: "key-3",
      virtual_key_display_id: KEYS[2].display_id,
      message: "initialize completed",
    }),
    // debug 2: canva x1, notion x1; key-1, key-4
    gateway(8, {
      level: "debug",
      server_id: "srv-canva",
      endpoint: "server",
      virtual_key_id: "key-1",
      virtual_key_display_id: KEYS[0].display_id,
      message: "tools/list (12 tools)",
    }),
    gateway(9, {
      level: "debug",
      server_id: "srv-notion",
      endpoint: "server",
      virtual_key_id: "key-4",
      virtual_key_display_id: KEYS[3].display_id,
      message: "tools/list (9 tools)",
    }),
  ];
}

// A lifecycle row without a key, to check the `—` cell and that rows with
// no key are excluded from the key facet options.
function accountEvents(): EventView[] {
  const events = fixtureEvents();
  events[0] = { ...events[0], account_id: "acct-work", account_label: "Canva work" };
  events[4] = { ...events[4], account_id: "acct-work", account_label: "Canva work" };
  events[8] = { ...events[8], account_id: "acct-personal", account_label: "Canva personal" };
  return events;
}

function lifecycleRow(): EventView {
  return {
    id: 50,
    at: "2026-12-25T13:00:00Z",
    level: "warn",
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
    message: "connection lost: stream closed",
    detail: null,
  };
}

interface Store {
  events: EventView[];
  calls: string[];
}

/** Server-side semantics of §23: filter items, totals, cross-filtered facets. */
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

  const levelCounts = { debug: 0, info: 0, warn: 0, error: 0 } as Record<string, number>;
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

  const facets: EventFacets = {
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
  };

  return {
    day: "2026-12-25",
    total: events.length,
    filtered_total: items.length,
    items,
    facets,
  };
}

function stubFetch(options: { events?: EventView[]; holdEvents?: EventView[] }): Store {
  const store: Store = { events: options.events ?? [], calls: [] };
  let currentEvents = store.events;
  Object.defineProperty(store, "events", {
    get: () => currentEvents,
    set: (value: EventView[]) => {
      currentEvents = value;
    },
    enumerable: true,
  });
  // Later arrivals for the paused live-tail test.
  (store as Store & { arrive?: EventView[] }).arrive = options.holdEvents;

  const fetchStub = async (input: unknown) => {
    const url = typeof input === "string" ? input : String(input);
    store.calls.push(url);
    if (url === "/api/mcp-servers") {
      return json(200, [
        serverView("srv-canva", "canva", "Canva"),
        serverView("srv-notion", "notion", "Notion"),
        serverView("srv-linear", "linear", "Linear"),
      ]);
    }
    if (url === "/api/virtual-mcp") {
      return json(200, [vmcpView("vm-design", "design", "Design and docs")]);
    }
    if (url === "/api/virtual-keys") {
      return json(200, KEYS.map(fullKey));
    }
    if (url.startsWith("/api/events")) {
      const parsed = new URL(url, "http://localhost");
      const data = (store as Store & { arrive?: EventView[] }).arrive;
      if (data !== undefined) {
        store.events = [...eventsForStub, ...data];
      }
      return json(200, envelopeFor(store.events, parsed.searchParams));
    }
    return json(404, { error: { code: "not_found", message: `no stub ${url}` } });
  };
  const eventsForStub = store.events;
  Object.defineProperty(globalThis, "fetch", {
    value: fetchStub,
    configurable: true,
    writable: true,
  });
  return store;
}

async function mountPage(options: Parameters<typeof stubFetch>[0]): Promise<Store> {
  const store = stubFetch(options);
  const { Logs } = await import("./Logs.tsx");
  queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await render(
    mounted,
    <QueryClientProvider client={queryClient}>
      <Logs />
    </QueryClientProvider>,
  );
  await settle(60);
  return store;
}

function desktopRows(): HTMLElement[] {
  return Array.from(
    document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]'),
  ) as HTMLElement[];
}

function rowCells(row: HTMLElement): string[] {
  return Array.from(row.querySelectorAll("td")).map(
    (cell) => cell.textContent?.replace(/\s+/g, " ").trim() ?? "",
  );
}

describe("Logs page", () => {
  test("empty database renders the empty state, no table head and 0 of 0", async () => {
    await mountPage({ events: [] });
    expect(await waitFor(() => byTestId("logs-empty") !== null)).toBe(true);
    expect(byTestId("logs-table")).toBeNull();
    expect(byTestId("logs-table-head")).toBeNull();
    expect(document.body.textContent).toContain("No events yet");
    expect(document.body.textContent).toContain("Logs are kept for 30 days, then dropped.");
    expect(byTestId("logs-count")?.textContent?.trim()).toBe("0 of 0");
    expect(byTestId("logs-count-badge")?.textContent).toBe("0");
    // Inputs are still present and usable.
    expect(byTestId("logs-filter-level")).not.toBeNull();
    expect(byTestId("logs-filter-source")).not.toBeNull();
    expect(byTestId("logs-filter-account")).not.toBeNull();
    expect(byTestId("logs-filter-key")).not.toBeNull();
  });

  test("10 fixture rows show the five columns, badges, sources, masks and 10 of 10", async () => {
    await mountPage({ events: fixtureEvents() });
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);
    const rows = desktopRows();
    expect(rows.length).toBe(10);
    expect(byTestId("logs-count")?.textContent?.trim()).toBe("10 of 10");
    expect(byTestId("logs-count-badge")?.textContent).toBe("10");

    const heads = Array.from(
      document.querySelectorAll('[data-testid="logs-table-head"] th'),
    ).map((th) => th.textContent?.trim());
    expect(heads).toEqual(["Time", "Level", "Server · Account", "Message", "Virtual key"]);

    // Five cells per row, 48px row class.
    for (const row of rows) {
      expect(rowCells(row).length).toBe(5);
      expect(row.className).toContain("h-12");
    }

    const text = document.body.textContent ?? "";
    // Badge words present in the DOM (the word is in the tree; CSS hides it below 640px).
    for (const word of ["ERROR", "WARN", "INFO", "DEBUG"]) {
      expect(text).toContain(word);
    }
    // Source cells: names plus `/mcp/<slug>` and the Union/Gateway fallbacks.
    expect(text).toContain("Canva");
    expect(text).toContain("/mcp/canva");
    expect(text).toContain("Design and docs");
    expect(text).toContain("/mcp/design");

    // Masked key via keyMask; exact display_id and tail never leak.
    const maskText = "fmk_" + "•".repeat(12) + "4f2a";
    expect(text).toContain(maskText);
    expect(text).not.toContain(KEYS[0].display_id);
    expect(text).not.toContain("000000004f2a");
    // No copy control on rows.
    expect(document.querySelector('[data-testid="log-row"] button')).toBeNull();
  });

  test("search narrows within the filters and keeps the filter applied", async () => {
    const store = await mountPage({ events: fixtureEvents() });
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);

    await typeSearch("502");
    expect(desktopRows().length).toBe(1);
    expect(byTestId("logs-count")?.textContent?.trim()).toBe("1 of 10");
    expect(byTestId("logs-count-badge")?.textContent).toBe("1");
    expect(desktopRows()[0].textContent).toContain("502");
    // No new server call for client-side search.
    expect(store.calls.filter((url) => url.startsWith("/api/events")).length).toBe(1);

    await typeSearch("no-such-message");
    expect(desktopRows().length).toBe(0);
    expect(byTestId("logs-no-match")).not.toBeNull();
    expect(byTestId("logs-table-head")).toBeNull();
    expect(byTestId("logs-no-match-description")?.textContent).toContain("10 events today");
  });

  test("no-match state repeats the active filters and total, both actions work", async () => {
    const store = await mountPage({ events: fixtureEvents() });
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);

    // Level = Error → 2 rows.
    await applyFilter("level", "error");
    expect(
      await waitFor(
        () =>
          desktopRows().length === 2 &&
          byTestId("logs-count")?.textContent?.trim() === "2 of 10",
      ),
    ).toBe(true);
    expect(byTestId("logs-count-badge")?.textContent).toBe("2");

    // Server = Design and docs → 0 rows → no-match.
    await applyFilter("source", "vmcp:vm-design");
    expect(await waitFor(() => byTestId("logs-no-match") !== null)).toBe(true);
    expect(byTestId("logs-table-head")).toBeNull();
    expect(document.body.textContent).toContain("No events match these filters");
    const description = byTestId("logs-no-match-description")?.textContent ?? "";
    expect(description).toContain("Level Error");
    expect(description).toContain("Server Design and docs");
    expect(description).toContain("10 events today");
    expect(byTestId("logs-count")?.textContent?.trim()).toBe("0 of 10");

    // Search messages instead: clears filters, refetches all, focuses search.
    const beforeCalls = store.calls.filter((url) => url.startsWith("/api/events")).length;
    await click("logs-no-match-search");
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);
    expect(
      store.calls.filter((url) => url.startsWith("/api/events")).length,
    ).toBeGreaterThan(beforeCalls);
    expect(document.activeElement).toBe(byTestId("logs-search"));
    expect(byTestId("logs-filter-level-trigger")?.textContent).toContain("Level");
    expect(byTestId("logs-filter-source-trigger")?.textContent).toContain("Server");

    // Apply Level = Error again, then Clear filters.
    await applyFilter("level", "error");
    expect(await waitFor(() => desktopRows().length === 2)).toBe(true);
    await typeSearch("nothing matches this");
    expect(await waitFor(() => byTestId("logs-no-match") !== null)).toBe(true);
    await click("logs-no-match-clear");
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);
    expect((byTestId("logs-search") as HTMLInputElement).value).toBe("");
  });

  test("clear × on a filter input resets only that axis", async () => {
    await mountPage({ events: fixtureEvents() });
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);
    await applyFilter("level", "error");
    expect(await waitFor(() => desktopRows().length === 2)).toBe(true);
    await applyFilter("source", "server:srv-notion");
    expect(await waitFor(() => desktopRows().length === 1)).toBe(true);

    await click("logs-filter-level-clear");
    expect(await waitFor(() => desktopRows().length === 2)).toBe(true);
    expect(byTestId("logs-filter-source-trigger")?.textContent).toContain("Notion");
    expect(byTestId("logs-filter-level-clear")).toBeNull();

    await click("logs-filter-source-clear");
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);
  });

  test("paused tail freezes the list and counts new rows in a chip and live region", async () => {
    const store = await mountPage({ events: fixtureEvents() });
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);
    const before = desktopRows().map((row) =>
      row.querySelector('[data-testid="log-row-time"]')?.textContent,
    );

    // Turn Live off → Paused.
    await click("logs-live");
    expect(byTestId("logs-live")?.textContent?.trim()).toBe("Paused");
    expect(byTestId("logs-live")?.getAttribute("aria-pressed")).toBe("false");

    // New rows arrive server-side; polling continues and the frozen list holds.
    (store as Store & { arrive?: EventView[] }).arrive = [
      {
        ...fixtureEvents()[0],
        id: 200,
        at: "2026-12-25T14:10:00Z",
        level: "info",
        outcome: "ok",
        message: "tools/call canva_design completed again",
      },
    ];
    await act(async () => {
      await queryClient.refetchQueries({ queryKey: ["events"] });
    });
    await settle(60);

    expect(desktopRows().length).toBe(10);
    expect(
      desktopRows().map((row) => row.querySelector('[data-testid="log-row-time"]')?.textContent),
    ).toEqual(before);
    expect(byTestId("logs-new-chip")?.textContent?.replace(/\s+/g, " ").trim()).toBe("1 new");
    expect(byTestId("logs-live-region")?.textContent?.trim()).toBe("1 new event");

    // Resume Live → the new row appears and the chip goes.
    await click("logs-live");
    expect(await waitFor(() => desktopRows().length === 11)).toBe(true);
    expect(byTestId("logs-new-chip")).toBeNull();
    expect(byTestId("logs-live-region")?.textContent?.trim()).toBe("");
  });

  test("level menu counts sum to the day total and options stay listed with zero counts", async () => {
    await mountPage({ events: [...fixtureEvents(), lifecycleRow()] });
    expect(await waitFor(() => desktopRows().length === 11)).toBe(true);

    await click("logs-filter-level-trigger");
    const panel = byTestId("logs-filter-level-panel");
    expect(panel).not.toBeNull();
    expect(byTestId("logs-filter-level-listbox")?.getAttribute("role")).toBe("listbox");
    const options = Array.from(panel!.querySelectorAll('[role="option"]')) as HTMLElement[];
    // All levels + Error, Warn, Info, Debug.
    expect(options.length).toBe(5);
    expect(options.map((o) => o.getAttribute("aria-label"))).toEqual([
      "All levels, 11 events, selected",
      "Error, 2 events",
      "Warn, 3 events",
      "Info, 4 events",
      "Debug, 2 events",
    ]);
    expect(panel!.className).toContain("w-[224px]");
    expect(byTestId("logs-filter-level-total")?.textContent).toBe("11 events");

    // Pick Error and Apply → counts follow the other filters (level facet unchanged by level);
    // then open Server: its options follow Level = Error and keep zero counts.
    await click("logs-filter-option-level-error");
    await click("logs-filter-level-apply");
    expect(await waitFor(() => desktopRows().length === 2)).toBe(true);

    await click("logs-filter-source-trigger");
    const sourcePanel = byTestId("logs-filter-source-panel");
    const sourceOptions = Array.from(
      sourcePanel!.querySelectorAll('[role="option"]'),
    ) as HTMLElement[];
    const labels = sourceOptions.map((o) => o.getAttribute("aria-label"));
    expect(labels).toContain("All servers, 2 events, selected");
    expect(labels).toContain("Canva, 1 event");
    expect(labels).toContain("Notion, 1 event");
    expect(labels).toContain("Linear, 0 events");
    expect(labels).toContain("Design and docs, 0 events");
  });

  test("revoked/expired key rows are dimmed but still selectable; lifecycle row shows —", async () => {
    await mountPage({ events: [...fixtureEvents(), lifecycleRow()] });
    expect(await waitFor(() => desktopRows().length === 11)).toBe(true);
    const lifecycle = desktopRows().find((row) =>
      row.textContent?.includes("connection lost"),
    )!;
    expect(rowCells(lifecycle)[4]).toBe("—");

    await click("logs-filter-key-trigger");
    const keyPanel = byTestId("logs-filter-key-panel");
    const revoked = byTestId("logs-filter-option-key-key-2");
    expect(revoked).not.toBeNull();
    expect(keyPanel!.textContent).toContain("fmk_" + "•".repeat(12) + "8b21");
    expect(revoked!.className).toContain("opacity-50");
    await click("logs-filter-option-key-key-2");
    await click("logs-filter-key-apply");
    expect(await waitFor(() => desktopRows().length === 2)).toBe(true);
    expect(byTestId("logs-filter-key-trigger")?.textContent).toContain("8b21");
  });

  test("row accessible name reads cells in order and Escape returns focus to its input", async () => {
    await mountPage({ events: fixtureEvents() });
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);
    const first = desktopRows()[0];
    const aria = first.getAttribute("aria-label") ?? "";
    expect(aria).toContain("Error");
    expect(aria).toContain("Canva");
    expect(aria).toContain("tools/call failed: upstream returned 502");
    expect(aria).toContain("key ending 4f2a");

    const trigger = byTestId("logs-filter-level-trigger")!;
    await act(async () => {
      trigger.focus();
      trigger.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    await settle();
    expect(byTestId("logs-filter-level-panel")).not.toBeNull();
    expect(trigger.getAttribute("aria-expanded")).toBe("true");

    const panel = byTestId("logs-filter-level-listbox")!;
    await act(async () => {
      panel.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await settle();
    expect(byTestId("logs-filter-level-panel")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  test("server cell uses Union and Gateway fallbacks when no server or VMCP is set", async () => {
    const unionRow: EventView = {
      ...fixtureEvents()[7],
      id: 77,
    };
    const gatewayRow: EventView = {
      ...fixtureEvents()[7],
      id: 78,
      endpoint: null,
      server_id: null,
      vmcp_id: null,
      message: "forbidden: route rejected",
      level: "warn",
    };
    await mountPage({ events: [unionRow, gatewayRow] });
    expect(await waitFor(() => desktopRows().length === 2)).toBe(true);
    const servers = desktopRows().map(
      (row) => row.querySelector('[data-testid="log-row-server"]')?.textContent?.trim() ?? "",
    );
    expect(servers.some((cell) => cell.startsWith("Union"))).toBe(true);
    expect(servers.some((cell) => cell.startsWith("Gateway"))).toBe(true);
  });

  test("mobile rows render the same events as the two-line block", async () => {
    await mountPage({ events: fixtureEvents() });
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);
    const cards = allTestId("log-row").filter((row) => row.tagName === "DIV");
    expect(cards.length).toBe(10);
    const cardText = cards[0].textContent ?? "";
    expect(cardText).toContain("ERROR");
    expect(cardText).toContain("Canva");
    expect(cardText).toContain("502");
    expect(cardText).toContain("4f2a");
  });

  test("gateway rows show account identity next to the source; rows without an account render as before", async () => {
    await mountPage({ events: accountEvents() });
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);

    const withAccount = desktopRows().find((row) => row.textContent?.includes("502"))!;
    const serverCell = withAccount.querySelector('[data-testid="log-row-server"]')!;
    expect(serverCell.textContent).toContain("Canva");
    expect(serverCell.textContent).toContain("/mcp/canva");
    expect(serverCell.textContent).toContain("Canva work");
    expect(serverCell.querySelector('[data-testid="log-row-account"]')?.textContent).toBe(
      "Canva work",
    );

    const withoutAccount = desktopRows().find((row) => row.textContent?.includes("timed out"))!;
    const plainCell = withoutAccount.querySelector('[data-testid="log-row-server"]')!;
    expect(plainCell.textContent).toContain("Notion");
    expect(plainCell.textContent).toContain("/mcp/notion");
    expect(plainCell.querySelector('[data-testid="log-row-account"]')).toBeNull();

    const cards = allTestId("log-row").filter((row) => row.tagName === "DIV");
    const mobileAccount = cards.find((row) => row.textContent?.includes("502"))!;
    expect(mobileAccount.querySelector('[data-testid="log-row-account"]')?.textContent).toContain(
      "Canva work",
    );
    const mobilePlain = cards.find((row) => row.textContent?.includes("timed out"))!;
    expect(mobilePlain.querySelector('[data-testid="log-row-account"]')).toBeNull();
  });

  test("account filter options come from the envelope facets and narrow rows", async () => {
    const store = await mountPage({ events: accountEvents() });
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);

    await click("logs-filter-account-trigger");
    const options = Array.from(
      byTestId("logs-filter-account-panel")!.querySelectorAll('[role="option"]'),
    ) as HTMLElement[];
    expect(options.map((option) => option.getAttribute("aria-label"))).toEqual([
      "All accounts, 3 events, selected",
      "Canva personal, 1 event",
      "Canva work, 2 events",
    ]);

    await click("logs-filter-option-account-acct-work");
    await click("logs-filter-account-apply");
    expect(await waitFor(() => desktopRows().length === 2)).toBe(true);
    expect(store.calls.some((url) => url.includes("account_id=acct-work"))).toBe(true);
    expect(byTestId("logs-filter-account-trigger")?.textContent).toContain("Canva work");
    expect(
      desktopRows().every(
        (row) =>
          row.querySelector('[data-testid="log-row-account"]')?.textContent === "Canva work",
      ),
    ).toBe(true);

    // No-match description names the active account filter; Clear filters resets it.
    await applyFilter("level", "warn");
    expect(await waitFor(() => byTestId("logs-no-match") !== null)).toBe(true);
    expect(byTestId("logs-no-match-description")?.textContent).toContain(
      "Account Canva work",
    );
    await click("logs-no-match-clear");
    expect(await waitFor(() => desktopRows().length === 10)).toBe(true);
    expect(byTestId("logs-filter-account-trigger")?.textContent).toContain("Account");
    expect(byTestId("logs-filter-level-trigger")?.textContent).toContain("Level");
  });
});
