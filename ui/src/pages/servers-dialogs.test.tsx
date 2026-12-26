// Catalogs dialog + Create server dialog (`docs/design/specs/servers-catalog.md`,
// `servers.md` → Validation): a picked card prefills and writes nothing, a
// duplicate slug lands under the Slug field with the contract's sentence, a
// bad icon lands under the picker with the spec's one sentence, and the row
// menu shows only what the record supports. bun + happy-dom; modules under
// test import after installDom() (the repo harness exception: Radix and
// React read DOM globals at module load).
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

function qc() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

const CATALOG_ENTRY = {
  slug: "linear",
  name: "Linear",
  description: "Issues and projects",
  transport: "streamable_http",
  url: "https://mcp.linear.example/mcp",
  command: null,
  args: [],
  auth_mode: "oauth2_code",
  category: "issues",
  auth_detail: "OAuth 2.1 · DCR, per user",
  endpoint: "https://mcp.linear.example/mcp",
  doc_url: "https://example.com/linear",
  verified_at: "2026-12-09T00:00:00Z",
  configured: false,
};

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
    status: { status: "disabled" },
    base_url: "https://pub.example.com/mcp/canva",
    icon_url: null,
    ...overrides,
  };
}

interface Calls {
  creates: unknown[];
}

/** Stub the page's reads and record any create attempt. */
function stubFetch(options: {
  servers?: unknown[];
  catalog?: unknown[];
  createStatus?: number;
  createBody?: unknown;
}): Calls {
  const calls: Calls = { creates: [] };
  const fetchStub = async (input: unknown, init?: RequestInit) => {
    const url = typeof input === "string" ? input : "";
    if (url.startsWith("/api/me")) {
      return {
        status: 200,
        ok: true,
        text: async () => JSON.stringify({ email: "a@b.c", public_base_url: "https://pub.example.com" }),
      };
    }
    if (url === "/api/mcp-servers" && init?.method === "POST") {
      calls.creates.push(init.body ? JSON.parse(String(init.body)) : null);
      return {
        status: options.createStatus ?? 200,
        ok: (options.createStatus ?? 200) < 400,
        text: async () => JSON.stringify(options.createBody ?? serverView({})),
      };
    }
    if (url.startsWith("/api/mcp-servers")) {
      return { status: 200, ok: true, text: async () => JSON.stringify(options.servers ?? []) };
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
  return calls;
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

async function mountPage(options: Parameters<typeof stubFetch>[0]): Promise<Calls> {
  const calls = stubFetch(options);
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
  return calls;
}

async function clickByLabel(label: string): Promise<void> {
  const el = document.querySelector(`[aria-label="${label}"]`) as HTMLElement | null;
  expect(el).not.toBeNull();
  await act(async () => {
    el!.click();
  });
  await settle(60);
}

/** Radix menus open on pointerdown, not click (primitives-smoke pattern). */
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

async function click(id: string): Promise<void> {
  const el = byTestId(id);
  expect(el).not.toBeNull();
  await act(async () => {
    el!.click();
  });
  await settle(60);
}

describe("Catalogs dialog", () => {
  test("Add opens Create server prefilled and writes nothing", async () => {
    const calls = await mountPage({ catalog: [CATALOG_ENTRY] });
    await click("servers-add-from-catalog");
    expect(await waitFor(() => byTestId("catalog-modal-panel") !== null)).toBe(true);
    expect(byTestId("catalog-list")?.textContent).toContain("Issues");

    await click("catalog-pick");
    expect(await waitFor(() => byTestId("server-form-modal-panel") !== null)).toBe(true);
    expect(byTestId("catalog-modal-panel")).toBeNull();
    expect((byTestId("server-form-name") as HTMLInputElement).value).toBe("Linear");
    expect((byTestId("server-form-slug") as HTMLInputElement).value).toBe("linear");
    expect((byTestId("server-form-url") as HTMLInputElement).value).toBe(
      "https://mcp.linear.example/mcp",
    );
    // Picking is a form fill, not a write.
    expect(calls.creates).toEqual([]);
  });

  test("search narrows the grid and the reset restores it", async () => {
    await mountPage({ catalog: [CATALOG_ENTRY] });
    await click("servers-add-from-catalog");
    expect(await waitFor(() => byTestId("catalog-search") !== null)).toBe(true);
    await typeInto("catalog-search", "zzz");
    await settle(60);
    expect(byTestId("catalog-no-match")).not.toBeNull();
    expect(byTestId("catalog-list")).toBeNull();
    await click("catalog-clear-search");
    expect(byTestId("catalog-list")).not.toBeNull();
  });

  test("Escape-close leaves the page with no dialog and no write", async () => {
    const calls = await mountPage({ catalog: [CATALOG_ENTRY] });
    await click("servers-add-from-catalog");
    expect(await waitFor(() => byTestId("catalog-modal-panel") !== null)).toBe(true);
    await click("catalog-close");
    expect(byTestId("catalog-modal-panel")).toBeNull();
    expect(calls.creates).toEqual([]);
  });
});

describe("Create server dialog", () => {
  test("a duplicate slug shows the contract sentence under Slug and no banner", async () => {
    await mountPage({
      createStatus: 409,
      createBody: { error: { code: "conflict", message: "slug taken" } },
    });
    await click("servers-add");
    expect(await waitFor(() => byTestId("server-form-name") !== null)).toBe(true);
    await typeInto("server-form-name", "Canva");
    await typeInto("server-form-url", "https://mcp.canva.example/mcp");
    await act(async () => {
      document
        .querySelector("form")!
        .dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
    });
    await settle(80);
    const body = document.body.textContent ?? "";
    expect(body).toContain("`canva` is already used by another server.");
    // Field-level copy, not the dialog banner.
    expect(byTestId("server-form-error")).toBeNull();
  });

  test("validation blocks the submit and focuses the first invalid field", async () => {
    const calls = await mountPage({});
    await click("servers-add");
    expect(await waitFor(() => byTestId("server-form-name") !== null)).toBe(true);
    await typeInto("server-form-name", "Canva");
    // Slug is derived, the URL is still blank.
    await act(async () => {
      document
        .querySelector("form")!
        .dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
    });
    await settle(60);
    expect(calls.creates).toEqual([]);
    expect(document.body.textContent).toContain("Enter the full upstream URL, including https://.");
    expect(document.activeElement).toBe(byTestId("server-form-url"));
    // Error copy carries the accessible prefix the field points at.
    const alert = document.querySelector('[data-testid="server-form-url"]')?.getAttribute(
      "aria-describedby",
    );
    expect(alert).not.toBeNull();
    expect(document.getElementById(alert!)?.textContent).toContain(
      "Error: Enter the full upstream URL",
    );
  });

  test("a refused icon shows the spec sentence under the picker", async () => {
    await mountPage({
      createStatus: 400,
      createBody: {
        error: {
          code: "validation_error",
          message: "validation error: icon: must be a square SVG, PNG or ICO up to 64 KB (not square)",
        },
      },
    });
    await click("servers-add");
    expect(await waitFor(() => byTestId("server-form-name") !== null)).toBe(true);
    await typeInto("server-form-name", "Canva");
    await typeInto("server-form-url", "https://mcp.canva.example/mcp");
    await act(async () => {
      document
        .querySelector("form")!
        .dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
    });
    await settle(80);
    expect(byTestId("server-form-icon-error")?.textContent).toContain(
      "Use a square image up to 64 KB.",
    );
    expect(byTestId("server-form-error")).toBeNull();
  });

  test("a non-icon validation failure stays a dialog banner", async () => {
    await mountPage({
      createStatus: 400,
      createBody: {
        error: { code: "validation_error", message: "validation error: slug: reserved" },
      },
    });
    await click("servers-add");
    expect(await waitFor(() => byTestId("server-form-name") !== null)).toBe(true);
    await typeInto("server-form-name", "Canva");
    await typeInto("server-form-url", "https://mcp.canva.example/mcp");
    await act(async () => {
      document
        .querySelector("form")!
        .dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
    });
    await settle(80);
    expect(byTestId("server-form-icon-error")).toBeNull();
    expect(byTestId("server-form-error")?.textContent).toContain("reserved");
  });

  test("closing a dirty create form asks before discarding", async () => {
    const calls = await mountPage({});
    await click("servers-add");
    expect(await waitFor(() => byTestId("server-form-name") !== null)).toBe(true);
    await typeInto("server-form-name", "Typed");
    // The shell's Close (X) is the non-submit exit of the form dialog.
    await clickByLabel("Close");
    // Still open, with the discard question; nothing written.
    expect(byTestId("server-form-modal-panel")).not.toBeNull();
    expect(byTestId("server-form-discard")).not.toBeNull();
    await click("server-form-discard");
    expect(byTestId("server-form-modal-panel")).toBeNull();
    expect(calls.creates).toEqual([]);
  });

  test("row menu offers the full set for an enabled OAuth server", async () => {
    await mountPage({
      servers: [serverView({ id: "oauth", auth_mode: "oauth2_code", enabled: true })],
    });
    await openMenu("server-actions-oauth");
    expect(await waitFor(() => byTestId("server-edit") !== null)).toBe(true);
    expect(byTestId("server-toggle-enabled")?.textContent).toBe("Disable server");
    expect(byTestId("server-tools")).not.toBeNull();
    expect(byTestId("server-authorize")).not.toBeNull();
    expect(byTestId("server-disconnect")).not.toBeNull();
    expect(byTestId("server-delete")).not.toBeNull();
  });

  test("row menu hides Tools when disabled and Authorize/Disconnect without a credential", async () => {
    await mountPage({
      servers: [
        serverView({
          id: "plain",
          slug: "echo",
          name: "Echo",
          auth_mode: "none",
          enabled: false,
          status: { status: "disabled" },
        }),
      ],
    });
    await openMenu("server-actions-plain");
    expect(await waitFor(() => byTestId("server-edit") !== null)).toBe(true);
    expect(byTestId("server-toggle-enabled")?.textContent).toBe("Enable server");
    expect(byTestId("server-tools")).toBeNull();
    expect(byTestId("server-authorize")).toBeNull();
    expect(byTestId("server-disconnect")).toBeNull();
    expect(byTestId("server-delete")).not.toBeNull();
  });
});

