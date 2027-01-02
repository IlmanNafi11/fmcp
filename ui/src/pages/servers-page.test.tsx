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

function jsonResponse(status: number, body: unknown): {
  status: number;
  ok: boolean;
  text: () => Promise<string>;
} {
  return {
    status,
    ok: status >= 200 && status < 300,
    text: async () => JSON.stringify(body),
  };
}

function accountView(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: "acc-1",
    server_id: "srv-1",
    name: "Canva work",
    handle: "k7m2p9x4",
    email: "work@example.com",
    is_primary: true,
    enabled: true,
    status: "connected",
    oauth: {
      configured: true,
      client_id: "canva-client-1",
      has_client_secret: true,
      authorize_url: null,
      token_url: null,
      scopes: [],
    },
    created_at: "2027-01-01T08:00:00Z",
    updated_at: "2027-01-01T08:00:00Z",
    ...overrides,
  };
}

interface AccountsCalls {
  creates: { serverId: string; body: Record<string, unknown> }[];
  updates: { serverId: string; accountId: string; body: Record<string, unknown> }[];
  deletes: string[];
  authorizes: string[];
  completes: string[];
  /** Refetch the accounts query, as the dialog's 5 s poll does. */
  refetchAccounts: (serverId: string) => Promise<void>;
  /** Replace one stored account row the next GET serves. */
  setAccountRow: (serverId: string, row: Record<string, unknown>) => void;
}

function stubAccountsFetch(options: {
  servers: unknown[];
  accounts: Record<string, Record<string, unknown>[]>;
}): AccountsCalls {
  const stores = new Map<string, Record<string, unknown>[]>(
    Object.entries(options.accounts).map(([serverId, rows]) => [
      serverId,
      rows.map((row) => ({ ...row })),
    ]),
  );
  const calls: AccountsCalls = {
    creates: [],
    updates: [],
    deletes: [],
    authorizes: [],
    completes: [],
    refetchAccounts: async () => {},
    setAccountRow: (serverId, row) => {
      const store = stores.get(serverId) ?? [];
      const index = store.findIndex((existing) => existing.id === row.id);
      if (index >= 0) store[index] = { ...store[index], ...row };
      else store.push({ ...row });
    },
  };
  const fetchStub = async (input: unknown, init?: RequestInit) => {
    const url = typeof input === "string" ? input : "";
    const method = init?.method ?? "GET";
    const body =
      typeof init?.body === "string" && init.body.length > 0
        ? (JSON.parse(init.body) as Record<string, unknown>)
        : {};
    if (url.startsWith("/api/me")) {
      return jsonResponse(200, {
        email: "a@b.c",
        public_base_url: "https://pub.example.com",
      });
    }
    if (url === "/api/oauth/complete" && method === "POST") {
      calls.completes.push(String(body.url ?? ""));
      return jsonResponse(200, { status: "complete", account_id: "acc-1" });
    }
    const authorize = url.match(
      /^\/api\/mcp-servers\/([^/]+)\/accounts\/([^/]+)\/oauth\/authorize$/,
    );
    if (authorize && method === "POST") {
      calls.authorizes.push(`${authorize[1]}/${authorize[2]}`);
      return jsonResponse(200, {
        authorize_url: `https://auth.example/authorize?account=${authorize[2]}`,
        account_id: authorize[2],
      });
    }
    const collection = url.match(/^\/api\/mcp-servers\/([^/]+)\/accounts$/);
    if (collection) {
      const serverId = collection[1];
      const store = stores.get(serverId) ?? [];
      stores.set(serverId, store);
      if (method === "GET") return jsonResponse(200, store);
      if (method === "POST") {
        calls.creates.push({ serverId, body });
        const index = store.length + 1;
        const oauthInput = (body.auth as Record<string, unknown> | undefined)?.oauth2 as
          | Record<string, unknown>
          | null
          | undefined;
        const created: Record<string, unknown> = {
          id: `acc-${index}`,
          server_id: serverId,
          name: body.name,
          handle: `newh${index}`,
          email: body.email ?? null,
          is_primary: false,
          enabled: body.enabled ?? true,
          status: "connecting",
          oauth: oauthInput
            ? {
                configured: true,
                client_id: oauthInput.client_id ?? null,
                has_client_secret: Boolean(oauthInput.client_secret),
                authorize_url: oauthInput.authorize_url ?? null,
                token_url: oauthInput.token_url ?? null,
                scopes: oauthInput.scopes ?? [],
              }
            : null,
          created_at: "2027-01-01T08:00:00Z",
          updated_at: "2027-01-01T08:00:00Z",
        };
        store.push(created);
        return jsonResponse(201, created);
      }
    }
    const detail = url.match(/^\/api\/mcp-servers\/([^/]+)\/accounts\/([^/]+)$/);
    if (detail) {
      const serverId = detail[1];
      const accountId = detail[2];
      const store = stores.get(serverId) ?? [];
      stores.set(serverId, store);
      const existing = store.find((row) => row.id === accountId);
      if (!existing) return jsonResponse(404, { error: { code: "not_found", message: "no account" } });
      if (method === "PUT") {
        calls.updates.push({ serverId, accountId, body });
        existing.name = body.name ?? existing.name;
        if ("email" in body) existing.email = body.email;
        existing.enabled = body.enabled ?? existing.enabled;
        const oauthInput = (body.auth as Record<string, unknown> | undefined)?.oauth2 as
          | Record<string, unknown>
          | null
          | undefined;
        if (oauthInput) {
          existing.oauth = {
            configured: true,
            client_id: oauthInput.client_id ?? null,
            has_client_secret: Boolean(oauthInput.client_secret),
            authorize_url: oauthInput.authorize_url ?? null,
            token_url: oauthInput.token_url ?? null,
            scopes: oauthInput.scopes ?? [],
          };
        }
        existing.updated_at = "2027-01-01T09:00:00Z";
        return jsonResponse(200, existing);
      }
      if (method === "DELETE") {
        stores.set(
          serverId,
          store.filter((row) => row.id !== accountId),
        );
        calls.deletes.push(accountId);
        return jsonResponse(204, null);
      }
    }
    if (url === "/api/mcp-servers") {
      return jsonResponse(200, options.servers);
    }
    if (url.startsWith("/api/catalog")) {
      return jsonResponse(200, []);
    }
    return jsonResponse(404, { error: { code: "not_found", message: "no stub" } });
  };
  Object.defineProperty(globalThis, "fetch", {
    value: fetchStub,
    configurable: true,
    writable: true,
  });
  return calls;
}

async function mountAccountsPage(options: {
  servers: unknown[];
  accounts: Record<string, Record<string, unknown>[]>;
}): Promise<AccountsCalls> {
  const calls = stubAccountsFetch(options);
  const client = qc();
  calls.refetchAccounts = (serverId) =>
    client.invalidateQueries({ queryKey: ["mcp-server-accounts", serverId] });
  const { Servers } = await import("./Servers.tsx");
  await render(
    mounted,
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={["/servers"]}>
        <Servers />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await settle(60);
  return calls;
}

async function click(id: string): Promise<void> {
  const el = byTestId(id);
  expect(el).not.toBeNull();
  await act(async () => {
    el!.click();
  });
  await settle(60);
}

async function openRowMenu(id: string): Promise<void> {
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

async function selectMenuItem(id: string): Promise<void> {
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

async function openAccounts(serverId: string): Promise<void> {
  await openRowMenu(`server-actions-${serverId}`);
  expect(await waitFor(() => byTestId("server-accounts") !== null)).toBe(true);
  await selectMenuItem("server-accounts");
  expect(await waitFor(() => byTestId("accounts-dialog-panel") !== null)).toBe(true);
}

async function submitAccountForm(): Promise<void> {
  const form = byTestId("account-form");
  expect(form).not.toBeNull();
  await act(async () => {
    form!.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
  });
  await settle(80);
}

describe("Servers accounts dialog", () => {
  test("Accounts menu lists accounts with status, handle, primary badge and OAuth actions", async () => {
    const calls = await mountAccountsPage({
      servers: [
        serverView({
          id: "srv-canva",
          slug: "canva",
          name: "Canva",
          account_count: 2,
        }),
      ],
      accounts: {
        "srv-canva": [
          accountView({
            id: "acc-1",
            server_id: "srv-canva",
            name: "Canva work",
            handle: "k7m2p9x4",
            email: "work@example.com",
            is_primary: true,
            status: "connected",
          }),
          accountView({
            id: "acc-2",
            server_id: "srv-canva",
            name: "Canva client",
            handle: "m8n4v2s6",
            email: "studio@example.com",
            is_primary: false,
            status: "needs_reauth",
            oauth: {
              configured: true,
              client_id: "canva-client-2",
              has_client_secret: true,
              authorize_url: null,
              token_url: null,
              scopes: [],
            },
          }),
        ],
      },
    });
    await openAccounts("srv-canva");
    expect(await waitFor(() => byTestId("account-row-acc-1") !== null)).toBe(true);
    expect(byTestId("account-name-acc-1")?.textContent).toBe("Canva work");
    expect(byTestId("account-primary-acc-1")?.textContent).toBe("Primary");
    expect(byTestId("account-meta-acc-1")?.textContent).toContain("handle k7m2p9x4");
    expect(byTestId("account-meta-acc-1")?.textContent).toContain("work@example.com");
    expect(byTestId("account-status-acc-1")?.textContent).toContain("Connected");
    expect(byTestId("account-status-acc-2")?.textContent).toContain("Needs reauth");
    expect(byTestId("account-reauthorize-acc-2")?.textContent).toBe("Reauthorize");
    expect(byTestId("account-delete-acc-1")).toBeNull();
    expect(byTestId("account-delete-acc-2")).not.toBeNull();
    expect(byTestId("accounts-add")).not.toBeNull();
    // Mobile sheet geometry hooks: full-height panel, stacked rows at 390.
    expect(byTestId("accounts-dialog-panel")?.className).toContain("h-[100dvh]");
    expect(byTestId("accounts-dialog-panel")?.className).toContain("sm:max-w-[580px]");
    expect(byTestId("account-row-acc-1")?.className).toContain("sm:flex-row");

    await click("account-reauthorize-acc-2");
    expect(await waitFor(() => byTestId("servers-authorize-dialog-panel") !== null)).toBe(true);
    expect(calls.authorizes).toEqual(["srv-canva/acc-2"]);
    expect(byTestId("servers-authorize-open")?.getAttribute("href")).toContain("account=acc-2");
    await click("servers-authorize-cancel");
    expect(await waitFor(() => byTestId("accounts-dialog-panel") !== null)).toBe(true);
  });

  test("Add, edit and delete a second account updates the list through the account API", async () => {
    const calls = await mountAccountsPage({
      servers: [
        serverView({
          id: "srv-canva",
          slug: "canva",
          name: "Canva",
          account_count: 1,
        }),
      ],
      accounts: {
        "srv-canva": [
          accountView({
            id: "acc-1",
            server_id: "srv-canva",
            name: "Canva work",
            is_primary: true,
          }),
        ],
      },
    });
    await openAccounts("srv-canva");
    expect(await waitFor(() => byTestId("accounts-add") !== null)).toBe(true);
    await click("accounts-add");
    expect(await waitFor(() => byTestId("account-form-name") !== null)).toBe(true);
    expect(byTestId("account-form-modal-title")?.textContent).toBe("Add account");
    expect(byTestId("account-form-oauth-client-id")).not.toBeNull();
    await typeInto("account-form-name", "Canva personal");
    await typeInto("account-form-email", "me@example.com");
    await typeInto("account-form-oauth-client-id", "canva-client-2");
    await typeInto("account-form-oauth-client-secret", "s3cret");
    await submitAccountForm();

    expect(await waitFor(() => calls.creates.length === 1)).toBe(true);
    expect(calls.creates[0].body).toEqual({
      name: "Canva personal",
      email: "me@example.com",
      enabled: true,
      auth: {
        api_key: null,
        oauth2: {
          client_id: "canva-client-2",
          client_secret: "s3cret",
          scopes: [],
          authorize_url: null,
          token_url: null,
        },
        headers: {},
      },
    });
    expect(
      await waitFor(
        () => byTestId("accounts-dialog-panel") !== null && byTestId("account-row-acc-2") !== null,
      ),
    ).toBe(true);
    expect(byTestId("account-name-acc-2")?.textContent).toBe("Canva personal");

    await click("account-edit-acc-2");
    expect(await waitFor(() => byTestId("account-form-name") !== null)).toBe(true);
    expect(byTestId("account-form-modal-title")?.textContent).toBe("Edit account");
    expect((byTestId("account-form-name") as HTMLInputElement).value).toBe("Canva personal");
    expect(byTestId("account-form-oauth-summary")).not.toBeNull();
    expect(byTestId("account-form-reauthorize")).not.toBeNull();
    expect(byTestId("account-form-replace-client")).not.toBeNull();
    await typeInto("account-form-name", " (main)");
    await submitAccountForm();

    expect(await waitFor(() => calls.updates.length === 1)).toBe(true);
    expect(calls.updates[0].body).toEqual({
      name: "Canva personal (main)",
      email: "me@example.com",
      enabled: true,
    });
    expect(await waitFor(() => byTestId("accounts-dialog-panel") !== null)).toBe(true);
    expect(await waitFor(() => byTestId("account-name-acc-2")?.textContent === "Canva personal (main)")).toBe(true);

    await click("account-delete-acc-2");
    expect(await waitFor(() => byTestId("account-delete-confirm") !== null)).toBe(true);
    await click("account-delete-confirm");
    expect(await waitFor(() => calls.deletes.length === 1)).toBe(true);
    expect(calls.deletes).toEqual(["acc-2"]);
    expect(await waitFor(() => byTestId("account-row-acc-2") === null)).toBe(true);
  });

  test("open edit form follows the polled account, not the snapshot taken at openEdit", async () => {
    const calls = await mountAccountsPage({
      servers: [
        serverView({
          id: "srv-canva",
          slug: "canva",
          name: "Canva",
          account_count: 1,
        }),
      ],
      accounts: {
        "srv-canva": [
          accountView({
            id: "acc-1",
            server_id: "srv-canva",
            name: "Canva work",
            is_primary: true,
            status: "connected",
            oauth: {
              configured: true,
              client_id: "canva-client-1",
              has_client_secret: true,
              authorize_url: null,
              token_url: null,
              scopes: [],
            },
          }),
        ],
      },
    });
    await openAccounts("srv-canva");
    await click("account-edit-acc-1");
    expect(await waitFor(() => byTestId("account-form-oauth-summary-line") !== null)).toBe(true);
    expect(byTestId("account-form-oauth-summary-line")?.textContent).toContain("canva-client-1");

    // The 5 s poll serves a re-keyed row (an authorize completed elsewhere):
    // the open form must reflect the polled list, not the AccountView frozen
    // when the form opened.
    calls.setAccountRow("srv-canva", {
      id: "acc-1",
      name: "Canva work",
      oauth: {
        configured: true,
        client_id: "canva-client-2",
        has_client_secret: true,
        authorize_url: null,
        token_url: null,
        scopes: [],
      },
    });
    await calls.refetchAccounts("srv-canva");
    expect(
      await waitFor(
        () =>
          byTestId("account-form-oauth-summary-line")?.textContent?.includes("canva-client-2") ===
          true,
      ),
    ).toBe(true);
  });

  test("no-auth server hides Add account and keeps only the primary account", async () => {
    await mountAccountsPage({
      servers: [
        serverView({
          id: "srv-echo",
          slug: "echo",
          name: "Echo",
          auth_mode: "none",
          account_count: 1,
        }),
      ],
      accounts: {
        "srv-echo": [
          accountView({
            id: "acc-1",
            server_id: "srv-echo",
            name: "Echo primary",
            handle: "echo1",
            email: null,
            is_primary: true,
            oauth: null,
          }),
        ],
      },
    });
    await openAccounts("srv-echo");
    expect(await waitFor(() => byTestId("account-row-acc-1") !== null)).toBe(true);
    expect(byTestId("accounts-add")).toBeNull();
    expect(byTestId("accounts-no-add")?.textContent).toContain("single account");
    expect(byTestId("account-delete-acc-1")).toBeNull();
    expect(byTestId("account-reauthorize-acc-1")).toBeNull();
  });

  test("Edit account replaces a per-account OAuth client and preserves stored endpoints", async () => {
    const calls = await mountAccountsPage({
      servers: [
        serverView({
          id: "srv-canva",
          slug: "canva",
          name: "Canva",
          account_count: 2,
        }),
      ],
      accounts: {
        "srv-canva": [
          accountView({
            id: "acc-1",
            server_id: "srv-canva",
            is_primary: true,
          }),
          accountView({
            id: "acc-2",
            server_id: "srv-canva",
            name: "Canva personal",
            handle: "q3w8r2t6",
            email: "me@example.com",
            is_primary: false,
            status: "needs_reauth",
            oauth: {
              configured: true,
              client_id: "old-client",
              has_client_secret: true,
              authorize_url: "https://auth.example/authorize",
              token_url: "https://auth.example/token",
              scopes: ["read"],
            },
          }),
        ],
      },
    });
    await openAccounts("srv-canva");
    expect(await waitFor(() => byTestId("account-edit-acc-2") !== null)).toBe(true);
    await click("account-edit-acc-2");
    expect(await waitFor(() => byTestId("account-form-oauth-summary") !== null)).toBe(true);
    expect(byTestId("account-form-reauthorize")?.textContent).toBe("Reauthorize");
    await click("account-form-replace-client");
    expect(await waitFor(() => byTestId("account-form-oauth-client-id") !== null)).toBe(true);
    expect((byTestId("account-form-oauth-client-id") as HTMLInputElement).value).toBe(
      "old-client",
    );
    await typeInto("account-form-oauth-client-id", "-new");
    await typeInto("account-form-oauth-client-secret", "new-secret");
    await submitAccountForm();

    expect(await waitFor(() => calls.updates.length === 1)).toBe(true);
    expect(calls.updates[0].body).toEqual({
      name: "Canva personal",
      email: "me@example.com",
      enabled: true,
      auth: {
        api_key: null,
        oauth2: {
          client_id: "old-client-new",
          client_secret: "new-secret",
          scopes: ["read"],
          authorize_url: "https://auth.example/authorize",
          token_url: "https://auth.example/token",
        },
        headers: {},
      },
    });
  });
});

