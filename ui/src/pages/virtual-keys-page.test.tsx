// Virtual Keys page cutover (`design-project/docs/design/specs/virtual-keys.md`,
// `docs/architecture/contracts.md` §16–22): empty default, atomic create with
// grants, edit prefilled from `GET /{id}` in one PUT, rotate behind a
// confirmation returning a replacement token, revoke marking the row.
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

function rows(): HTMLElement[] {
  return Array.from(
    document.querySelectorAll('[data-testid="virtual-keys-table"] [data-testid="virtual-key-row"]'),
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

async function click(id: string): Promise<void> {
  const el = byTestId(id);
  expect(el).not.toBeNull();
  await act(async () => {
    el!.click();
  });
  await settle();
}

async function typeInto(id: string, text: string): Promise<void> {
  const input = byTestId(id) as HTMLInputElement;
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

interface Recorded {
  method: string;
  url: string;
  body: unknown;
}

interface Store {
  keys: Record<string, unknown>[];
  grants: Record<string, unknown>[];
  calls: Recorded[];
}

function stubFetch(options: {
  keys?: Record<string, unknown>[];
  grantsByKey?: Record<string, Record<string, unknown>[]>;
}): Store {
  const store: Store = {
    keys: options.keys ?? [],
    grants: [],
    calls: [],
  };
  const grantsByKey = options.grantsByKey ?? {};
  const fetchStub = async (input: unknown, init?: RequestInit) => {
    const url = typeof input === "string" ? input : String(input);
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(String(init.body)) : null;
    store.calls.push({ method, url, body });

    if (url === "/api/mcp-servers" && method === "GET") {
      return json(200, [serverView("srv-canva", "canva", "Canva"), serverView("srv-linear", "linear", "Linear")]);
    }
    if (url === "/api/virtual-mcp" && method === "GET") {
      return json(200, [vmcpView("vm-design", "design", "Design and docs")]);
    }
    if (url === "/api/virtual-keys" && method === "GET") {
      return json(200, store.keys);
    }
    if (url === "/api/virtual-keys" && method === "POST") {
      const inputBody = body as {
        name: string;
        expiry_preset: string;
        grants: { target_kind: string; target_id: string; server_id?: string; mode: string }[];
      };
      const created = {
        id: "k-new",
        name: inputBody.name,
        display_id: "fmk_0000-0000-0000-0000-000000008b21",
        created_at: "2026-12-24T09:00:00Z",
        expires_at: inputBody.expiry_preset === "never" ? null : "2027-03-24T09:00:00Z",
        revoked_at: null,
        last_used_at: null,
        status: "active",
        expiry_preset: inputBody.expiry_preset,
        created_by_email: "alan@example.com",
        rotation_count: 0,
        rotated_from_id: null,
        grants_summary: {
          server_ids: inputBody.grants
            .filter((g) => g.target_kind === "server")
            .map((g) => g.target_id),
          vmcp_ids: inputBody.grants
            .filter((g) => g.target_kind === "vmcp")
            .map((g) => g.target_id),
          scoped_rows: 0,
        },
        token: "fmk_live_9f4c2b7a1e6d8345b0c7a2e5d1f8b3c6",
      };
      store.keys = [...store.keys, created];
      return json(201, created);
    }
    const detail = url.match(/^\/api\/virtual-keys\/([^/]+)$/);
    if (detail && method === "GET") {
      const id = detail[1];
      const key = store.keys.find((k) => k.id === id);
      if (!key) return json(404, { error: { code: "not_found", message: "no key" } });
      return json(200, { key, grants: grantsByKey[id] ?? [] });
    }
    if (detail && method === "PUT") {
      const id = detail[1];
      const current = store.keys.find((k) => k.id === id);
      if (!current) return json(404, { error: { code: "not_found", message: "no key" } });
      const inputBody = body as {
        name?: string;
        expiry_preset?: string;
        grants?: { target_kind: string; target_id: string }[];
      };
      const updated = {
        ...current,
        name: inputBody.name ?? current.name,
        expiry_preset: inputBody.expiry_preset ?? current.expiry_preset,
        grants_summary: {
          server_ids: (inputBody.grants ?? [])
            .filter((g) => g.target_kind === "server")
            .map((g) => g.target_id),
          vmcp_ids: (inputBody.grants ?? [])
            .filter((g) => g.target_kind === "vmcp")
            .map((g) => g.target_id),
          scoped_rows: 0,
        },
      };
      store.keys = store.keys.map((k) => (k.id === id ? updated : k));
      return json(200, updated);
    }
    if (detail && method === "DELETE") {
      const id = detail[1];
      store.keys = store.keys.map((k) =>
        k.id === id ? { ...k, status: "revoked", revoked_at: "2026-12-24T10:00:00Z" } : k,
      );
      return json(204, null);
    }
    const view = url.match(/^\/api\/virtual-keys\/([^/]+)\/view$/);
    if (view && method === "GET") {
      const key = store.keys.find((k) => k.id === view[1]);
      if (!key) return json(404, { error: { code: "not_found", message: "no key" } });
      return json(200, {
        key,
        servers: [
          {
            id: "srv-canva",
            name: "Canva",
            slug: "canva",
            enabled: true,
            tools: { all: true, include: [], exclude: [] },
          },
        ],
        vmcps: [],
      });
    }
    const rotate = url.match(/^\/api\/virtual-keys\/([^/]+)\/rotate$/);
    if (rotate && method === "POST") {
      const id = rotate[1];
      const old = store.keys.find((k) => k.id === id);
      if (!old) return json(404, { error: { code: "not_found", message: "no key" } });
      if (old.status !== "active") {
        return json(409, {
          error: {
            code: "key_not_active",
            message: "This key is expired or revoked; its expiry and grants cannot be edited.",
          },
        });
      }
      const revoked = { ...old, status: "revoked", revoked_at: "2026-12-24T11:00:00Z" };
      const replacement = {
        ...old,
        id: "k-rep",
        display_id: "fmk_0000-0000-0000-0000-000000001111",
        created_at: "2026-12-24T11:00:00Z",
        status: "active",
        revoked_at: null,
        rotation_count: Number(old.rotation_count ?? 0) + 1,
        rotated_from_id: old.id,
        token: "fmk_live_replacement000000000000000000000000000",
      };
      store.keys = store.keys.map((k) => (k.id === id ? revoked : k)).concat(replacement);
      return json(201, replacement);
    }
    return json(404, { error: { code: "not_found", message: `no stub ${method} ${url}` } });
  };
  Object.defineProperty(globalThis, "fetch", {
    value: fetchStub,
    configurable: true,
    writable: true,
  });
  return store;
}

function keyView(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: "k-1",
    name: "Design ops",
    display_id: "fmk_0000-0000-0000-0000-000000004f2a",
    created_at: "2026-12-12T08:00:00Z",
    expires_at: "2027-03-12T08:00:00Z",
    revoked_at: null,
    last_used_at: null,
    status: "active",
    expiry_preset: "90d",
    created_by_email: "alan@example.com",
    rotation_count: 0,
    rotated_from_id: null,
    grants_summary: { server_ids: ["srv-canva"], vmcp_ids: [], scoped_rows: 0 },
    ...overrides,
  };
}

async function mountPage(options: Parameters<typeof stubFetch>[0]): Promise<Store> {
  const store = stubFetch(options);
  const { VirtualKeys } = await import("./VirtualKeys.tsx");
  await render(
    mounted,
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={["/virtual-keys"]}>
        <VirtualKeys />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await settle(80);
  return store;
}

describe("Virtual Keys page", () => {
  test("empty DB shows the empty state and no table head", async () => {
    await mountPage({ keys: [] });
    expect(await waitFor(() => byTestId("virtual-keys-empty") !== null)).toBe(true);
    expect(byTestId("virtual-keys-table")).toBeNull();
    expect(document.querySelector("th")).toBeNull();
    expect(document.body.textContent).toContain("No virtual keys yet");
    expect(byTestId("virtual-keys-count")?.textContent?.replace(/\s+/g, " ").trim()).toBe("0 of 0");
  });

  test("create sends one POST with preset and grants, opens Created with the token and renders the row", async () => {
    const store = await mountPage({ keys: [] });
    expect(await waitFor(() => byTestId("virtual-keys-empty") !== null)).toBe(true);

    await click("virtual-keys-add");
    expect(await waitFor(() => byTestId("key-form-name") !== null)).toBe(true);
    expect(byTestId("key-form-modal-title")?.textContent).toBe("Create virtual key");

    await typeInto("key-form-name", "Design ops");
    // Expires defaults to 30 days; choose 90 days.
    await click("key-form-expires");
    await click("key-form-expires-90d");
    await click("key-form-grant-server-srv-canva");
    await click("key-form-grant-vmcp-vm-design");
    await click("key-form-submit");

    expect(await waitFor(() => byTestId("key-created-token") !== null)).toBe(true);
    expect(byTestId("key-created-token")?.textContent).toBe(
      "fmk_live_9f4c2b7a1e6d8345b0c7a2e5d1f8b3c6",
    );

    const posts = store.calls.filter((call) => call.method === "POST" && call.url === "/api/virtual-keys");
    expect(posts.length).toBe(1);
    expect(posts[0].body).toEqual({
      name: "Design ops",
      expiry_preset: "90d",
      grants: [
        { target_kind: "server", target_id: "srv-canva", server_id: "srv-canva", mode: "all" },
        { target_kind: "vmcp", target_id: "vm-design", mode: "all" },
      ],
    });
    expect(store.calls.some((call) => call.url.includes("/grants"))).toBe(false);

    await click("key-created-close");
    expect(await waitFor(() => rows().length === 1)).toBe(true);
    const row = rows()[0];
    expect(row.querySelector('[data-testid="virtual-key-row-mask"]')?.textContent).toBe(
      "fmk_••••••••••••8b21",
    );
    expect(row.querySelector('[data-testid="virtual-key-row-status"]')?.textContent).toBe("Active");
    expect(row.textContent).toContain("Canva");
    expect(row.textContent).toContain("Design and docs");
    expect(row.querySelector('[data-testid="virtual-key-row-meta"]')?.textContent).toBe(
      "alan@example.com · not rotated",
    );
  });

  test("edit is prefilled from GET /{id} and saves name, preset and grants in one PUT", async () => {
    const store = await mountPage({
      keys: [keyView()],
      grantsByKey: {
        "k-1": [
          { target: { Server: "srv-canva" }, server_id: "srv-canva", tool_pattern: null, mode: "all" },
        ],
      },
    });
    expect(await waitFor(() => rows().length === 1)).toBe(true);

    await openMenu("virtual-key-actions-k-1");
    await clickMenuItem("virtual-key-edit");
    expect(await waitFor(() => byTestId("key-form-name") !== null)).toBe(true);

    expect((byTestId("key-form-name") as HTMLInputElement).value).toBe("Design ops");
    expect(byTestId("key-form-grant-server-srv-canva")?.getAttribute("data-state")).toBe("checked");
    expect(store.calls.some((c) => c.method === "GET" && c.url === "/api/virtual-keys/k-1")).toBe(true);

    await typeInto("key-form-name", "Design ops (laptop)");
    await click("key-form-expires");
    await click("key-form-expires-1y");
    await click("key-form-grant-vmcp-vm-design");
    await click("key-form-submit");

    expect(await waitFor(() => byTestId("key-form-name") === null)).toBe(true);
    const puts = store.calls.filter((c) => c.method === "PUT" && c.url === "/api/virtual-keys/k-1");
    expect(puts.length).toBe(1);
    expect(puts[0].body).toEqual({
      name: "Design ops (laptop)",
      expiry_preset: "1y",
      grants: [
        { target_kind: "server", target_id: "srv-canva", server_id: "srv-canva", mode: "all" },
        { target_kind: "vmcp", target_id: "vm-design", mode: "all" },
      ],
    });
    expect(await waitFor(() => rows()[0]?.textContent?.includes("Design ops (laptop)") === true)).toBe(
      true,
    );
  });

  test("edit blocked by 409 key_not_active keeps the dialog open with the message and conflict offers", async () => {
    const store = await mountPage({
      keys: [keyView({ status: "expired", expires_at: "2026-07-18T08:00:00Z" })],
      grantsByKey: {
        "k-1": [
          { target: { Server: "srv-canva" }, server_id: "srv-canva", tool_pattern: null, mode: "all" },
        ],
      },
    });
    // The row's server status is what the page trusts; force the PUT to 409.
    const original = globalThis.fetch;
    Object.defineProperty(globalThis, "fetch", {
      value: async (input: unknown, init?: RequestInit) => {
        const url = typeof input === "string" ? input : String(input);
        if ((init?.method ?? "GET") === "PUT" && url === "/api/virtual-keys/k-1") {
          store.calls.push({ method: "PUT", url, body: null });
          return json(409, {
            error: {
              code: "key_not_active",
              message:
                "This key is expired or revoked; its expiry and grants cannot be edited.",
            },
          });
        }
        return original(input as never, init);
      },
      configurable: true,
      writable: true,
    });

    expect(await waitFor(() => rows().length === 1)).toBe(true);
    await openMenu("virtual-key-actions-k-1");
    await clickMenuItem("virtual-key-edit");
    expect(await waitFor(() => byTestId("key-form-name") !== null)).toBe(true);
    await typeInto("key-form-name", "Renamed");
    await click("key-form-submit");

    expect(
      await waitFor(() => byTestId("key-form-error") !== null),
    ).toBe(true);
    expect(byTestId("key-form-error")?.textContent).toBe(
      "This key is expired or revoked; its expiry and grants cannot be edited.",
    );
    expect(byTestId("key-form-modal-panel")).not.toBeNull();
    expect(byTestId("key-form-conflict-actions")).not.toBeNull();
    expect(byTestId("key-form-conflict-rotate")?.textContent).toBe("Rotate Renamed key");
    expect(byTestId("key-form-conflict-create")?.textContent).toBe("Create a new key");
  });

  test("rotate confirms naming the key, calls rotate once, revokes the old row and shows the replacement token", async () => {
    const store = await mountPage({ keys: [keyView()] });
    expect(await waitFor(() => rows().length === 1)).toBe(true);

    await openMenu("virtual-key-actions-k-1");
    expect(byTestId("virtual-key-rotate")?.textContent).toBe("Rotate Design ops key");
    await clickMenuItem("virtual-key-rotate");

    expect(await waitFor(() => byTestId("virtual-key-rotate-confirm") !== null)).toBe(true);
    expect(document.body.textContent).toContain("Rotate Design ops key?");
    expect(byTestId("virtual-key-rotate-confirm")?.textContent).toContain(
      "The old key stops working immediately.",
    );
    expect(store.calls.some((c) => c.url.endsWith("/rotate"))).toBe(false);

    await click("virtual-key-rotate-confirm-action");
    expect(await waitFor(() => byTestId("key-created-token") !== null)).toBe(true);
    expect(byTestId("key-created-token")?.textContent).toBe(
      "fmk_live_replacement000000000000000000000000000",
    );
    const rotates = store.calls.filter(
      (c) => c.method === "POST" && c.url === "/api/virtual-keys/k-1/rotate",
    );
    expect(rotates.length).toBe(1);

    await click("key-created-close");
    expect(await waitFor(() => rows().length === 2)).toBe(true);
    const statuses = rows().map(
      (row) => row.querySelector('[data-testid="virtual-key-row-status"]')?.textContent,
    );
    expect(statuses).toEqual(["Revoked", "Active"]);
    expect(rows()[1].textContent).toContain("Design ops");
    expect(rows()[1].querySelector('[data-testid="virtual-key-row-meta"]')?.textContent).toBe(
      "alan@example.com · rotated 1×",
    );
  });

  test("revoke confirms, calls DELETE once and marks the row Revoked", async () => {
    const store = await mountPage({ keys: [keyView()] });
    expect(await waitFor(() => rows().length === 1)).toBe(true);

    await openMenu("virtual-key-actions-k-1");
    await clickMenuItem("virtual-key-revoke");
    expect(await waitFor(() => byTestId("virtual-key-revoke-confirm") !== null)).toBe(true);
    expect(byTestId("virtual-key-revoke-confirm")?.textContent).toContain("Design ops");
    expect(byTestId("virtual-key-revoke-confirm")?.textContent).toContain(
      "will stop working immediately",
    );
    await click("virtual-key-revoke-confirm-action");

    expect(
      await waitFor(
        () =>
          rows()[0]?.querySelector('[data-testid="virtual-key-row-status"]')?.textContent ===
          "Revoked",
      ),
    ).toBe(true);
    const deletes = store.calls.filter(
      (c) => c.method === "DELETE" && c.url === "/api/virtual-keys/k-1",
    );
    expect(deletes.length).toBe(1);
  });

  test("view grants opens the read-only dialog with the view response", async () => {
    await mountPage({ keys: [keyView()] });
    expect(await waitFor(() => rows().length === 1)).toBe(true);
    await openMenu("virtual-key-actions-k-1");
    await clickMenuItem("virtual-key-grants");
    expect(await waitFor(() => byTestId("key-view-dialog") !== null)).toBe(true);
    expect(byTestId("key-view-reach-server-srv-canva")?.textContent).toContain("All tools");
    await click("key-view-close");
  });
});
