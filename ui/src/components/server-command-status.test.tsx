// STDIO command-status UI (plan Task 7): ServerForm debounced probe
// gating + Servers parked-row reason. bun + happy-dom harness.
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
} from "./dom-harness";

let mounted: Mounted;

beforeEach(() => {
  installDom();
  mounted = mount();
});

const realFetch = globalThis.fetch;

afterEach(() => {
  // Every test stubs `globalThis.fetch`; restore the real one so a
  // leaked stub cannot poison later files sharing this process.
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

async function settle(ms = 30): Promise<void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

/** Poll until `check` passes or the budget expires (avoids fixed-sleep flakes). */
async function waitFor(check: () => boolean, timeoutMs = 3000): Promise<boolean> {
  const started = Date.now();
  while (Date.now() - started < timeoutMs) {
    if (check()) return true;
    await settle(25);
  }
  return check();
}

interface ProbeCall {
  url: string;
  body: { transport?: string; command?: string } | null;
}

function stubFetch(serversBody: unknown, probeCalls: ProbeCall[]): void {
  const fetchStub = async (input: unknown, init?: RequestInit) => {
    const url =
      typeof input === "string"
        ? input
        : input !== null && typeof input === "object" && "url" in input && typeof input.url === "string"
          ? input.url
          : "";
    if (url.startsWith("/api/mcp-servers/command-status")) {
      probeCalls.push({
        url,
        body: init?.body ? JSON.parse(String(init.body)) : null,
      });
      return {
        status: 200,
        ok: true,
        text: async () =>
          JSON.stringify({
            status: "missing",
            detail: "`npx` not on PATH; managed node 26.15.0 will download on first connect",
          }),
      };
    }
    if (url.startsWith("/api/me")) {
      return {
        status: 200,
        ok: true,
        text: async () =>
          JSON.stringify({ email: "a@b.c", public_base_url: "https://pub.example.com" }),
      };
    }
    if (url.startsWith("/api/mcp-servers")) {
      return { status: 200, ok: true, text: async () => JSON.stringify(serversBody) };
    }
    if (url.startsWith("/api/catalog")) {
      return { status: 200, ok: true, text: async () => JSON.stringify([]) };
    }
    return {
      status: 404,
      ok: false,
      text: async () => JSON.stringify({ error: { code: "not_found", message: "no stub" } }),
    };
  };
  Object.defineProperty(globalThis, "fetch", { value: fetchStub, configurable: true, writable: true });
}

function qc() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

/** Type per character the way React's value tracker accepts (ToolPicker pattern). */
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

describe("ServerForm command-status probe", () => {
  test("stdio: debounced probe coalesces typing, renders ok line with curated detail", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const calls: ProbeCall[] = [];
    stubFetch([], calls);
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm
          initial={blankForm({ transport: "stdio", command: "" })}
          submitLabel="Create server"
          pending={false}
          onSubmit={() => {}}
        />
      </QueryClientProvider>,
    );
    // Type before the 300 ms debounce fires: only the final value probes.
    await typeInto("server-form-command", "uvx");
    expect(await waitFor(() => calls.length === 1)).toBe(true);
    expect(calls[0].body).toEqual({ transport: "stdio", command: "uvx" });
    const line = byTestId("server-form-command-status");
    expect(line).not.toBeNull();
    expect(line?.textContent).toContain("will download on first connect");
    expect(line?.getAttribute("data-tone")).toBe("ok");
  });

  test("non-stdio and empty command never probe and render no line", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const calls: ProbeCall[] = [];
    stubFetch([], calls);
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm
          initial={blankForm({ transport: "streamable_http", url: "https://example.com/mcp", command: "npx" })}
          submitLabel="Create server"
          pending={false}
          onSubmit={() => {}}
        />
      </QueryClientProvider>,
    );
    await settle(450);
    expect(calls.length).toBe(0);
    expect(byTestId("server-form-command-status")).toBeNull();

    // STDIO with an empty command also probes nothing (server would 400).
    unmount(mounted);
    mounted = mount();
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm
          initial={blankForm({ transport: "stdio", command: "" })}
          submitLabel="Create server"
          pending={false}
          onSubmit={() => {}}
        />
      </QueryClientProvider>,
    );
    await settle(450);
    expect(calls.length).toBe(0);
    expect(byTestId("server-form-command-status")).toBeNull();
  });
});

describe("Servers parked-row reason", () => {
  test("failed stdio row shows curated command_detail at server-row-status-detail", async () => {
    const { Servers } = await import("../pages/Servers.tsx");
    const auth = {
      auth_mode: "none",
      has_api_key: false,
      api_key_location: null,
      api_key_header: null,
      has_oauth_client_secret: false,
      oauth_client_id: null,
      header_names: [],
    };
    const failed = {
      id: "srv-failed",
      slug: "nope",
      name: "Nope",
      transport: "stdio",
      url: null,
      command: "npx",
      args: [],
      env_keys: [],
      auth_mode: "none",
      auth,
      enabled: true,
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
      verified_at: null,
      status: { status: "failed", last_error: "upstream_config_error" },
      command_status: "missing",
      command_detail: "`npx` not on PATH and managed node 26.15.0 is not cached (managed downloads disabled)",
    };
    const healthy = {
      ...failed,
      id: "srv-ok",
      slug: "ok",
      name: "Ok",
      transport: "streamable_http",
      command: null,
      url: "https://example.com/mcp",
      status: { status: "connected", tools: 2, since: "2026-01-01T00:00:00Z" },
      command_status: undefined,
      command_detail: undefined,
    };
    const calls: ProbeCall[] = [];
    stubFetch([failed, healthy], calls);
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <MemoryRouter initialEntries={["/servers"]}>
          <Servers />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await settle(80);
    const details = document.querySelectorAll('[data-testid="server-row-status-detail"]');
    expect(details.length).toBe(1);
    expect(details[0]?.textContent).toContain("managed downloads disabled");
    expect(details[0]?.textContent).not.toContain("upstream_config_error");
  });

  // The Catalogs dialog is the spec's picker: cards carry identity,
  // category, transport, auth detail and endpoint, and never a
  // verification date (servers-catalog.md → Gaps: no "last updated" on a
  // card; the stamp rides on the API for other surfaces).
  test("catalog card renders category, auth detail and endpoint, no verification date", async () => {
    const { Servers } = await import("../pages/Servers.tsx");
    const entries = [
      {
        slug: "trello",
        name: "Trello",
        description: "Boards and cards",
        transport: "streamable_http",
        url: "https://mcp.trello.example/mcp",
        command: null,
        args: [],
        auth_mode: "oauth2_code",
        category: "issues",
        auth_detail: "OAuth 2.0 · one workspace",
        endpoint: "https://mcp.trello.example/mcp",
        doc_url: "https://example.com/trello",
        verified_at: null,
        configured: false,
      },
      {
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
      },
    ];
    const fetchStub = async (input: unknown) => {
      const url = typeof input === "string" ? input : "";
      if (url.startsWith("/api/me")) {
        return {
          status: 200,
          ok: true,
          text: async () =>
            JSON.stringify({ email: "a@b.c", public_base_url: "https://pub.example.com" }),
        };
      }
      if (url.startsWith("/api/mcp-servers")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
      }
      if (url.startsWith("/api/catalog")) {
        return { status: 200, ok: true, text: async () => JSON.stringify(entries) };
      }
      return {
        status: 404,
        ok: false,
        text: async () => JSON.stringify({ error: { code: "not_found", message: "no stub" } }),
      };
    };
    Object.defineProperty(globalThis, "fetch", { value: fetchStub, configurable: true, writable: true });
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <MemoryRouter initialEntries={["/servers"]}>
          <Servers />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await settle(80);
    // Catalog entries render inside the add-from-catalog dialog.
    const openBtn = byTestId("servers-add-from-catalog");
    expect(openBtn).not.toBeNull();
    await act(async () => {
      openBtn?.dispatchEvent(new window.MouseEvent("click", { bubbles: true }));
    });
    await settle(80);
    const body = document.body.textContent ?? "";
    expect(body).toContain("Issues");
    expect(body).toContain("OAuth 2.0 · one workspace");
    expect(body).toContain("OAuth 2.1 · DCR, per user");
    expect(body).toContain("https://mcp.trello.example/mcp");
    expect(body).not.toContain("Verified");
  });
});

describe("ServerForm command-status ok/failure paths", () => {
  test("host probe renders ok-tone line with curated detail", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const calls: ProbeCall[] = [];
    // Override stub: probe answers host.
    const hostStub = async (input: unknown, init?: RequestInit) => {
      const url = typeof input === "string" ? input : "";
      if (url.startsWith("/api/mcp-servers/command-status")) {
        calls.push({ url, body: init?.body ? JSON.parse(String(init.body)) : null });
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify({ status: "host", detail: "`npx` found on host PATH" }),
        };
      }
      if (url.startsWith("/api/catalog")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
      }
      return { status: 404, ok: false, text: async () => JSON.stringify({ error: { code: "x", message: "no" } }) };
    };
    Object.defineProperty(globalThis, "fetch", { value: hostStub, configurable: true, writable: true });
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm initial={blankForm({ transport: "stdio", command: "npx" })} submitLabel="Create server" pending={false} onSubmit={() => {}} />
      </QueryClientProvider>,
    );
    expect(await waitFor(() => byTestId("server-form-command-status") !== null)).toBe(true);
    const line = byTestId("server-form-command-status");
    expect(line?.getAttribute("data-tone")).toBe("ok");
    expect(line?.textContent).toContain("found on host PATH");
  });

  test("failed probe hides the line and never shows raw error text", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const failStub = async (input: unknown, _init?: RequestInit) => {
      const url = typeof input === "string" ? input : "";
      if (url.startsWith("/api/mcp-servers/command-status")) {
        throw new Error("network exploded: SECRET-DETAIL");
      }
      if (url.startsWith("/api/catalog")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
      }
      return { status: 404, ok: false, text: async () => JSON.stringify({ error: { code: "x", message: "no" } }) };
    };
    Object.defineProperty(globalThis, "fetch", { value: failStub, configurable: true, writable: true });
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm initial={blankForm({ transport: "stdio", command: "npx" })} submitLabel="Create server" pending={false} onSubmit={() => {}} />
      </QueryClientProvider>,
    );
    await settle(600);
    expect(byTestId("server-form-command-status")).toBeNull();
    expect(document.body.textContent).not.toContain("SECRET-DETAIL");
  });
});

describe("ServerForm probe freshness", () => {
  test("managed probe renders ok tone with cached detail", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const stub = async (input: unknown) => {
      const url = typeof input === "string" ? input : "";
      if (url.startsWith("/api/mcp-servers/command-status")) {
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify({ status: "managed", detail: "managed node 26.15.0 cached and ready" }),
        };
      }
      if (url.startsWith("/api/catalog")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
      }
      return { status: 404, ok: false, text: async () => JSON.stringify({ error: { code: "x", message: "no" } }) };
    };
    Object.defineProperty(globalThis, "fetch", { value: stub, configurable: true, writable: true });
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm initial={blankForm({ transport: "stdio", command: "npx" })} submitLabel="Create server" pending={false} onSubmit={() => {}} />
      </QueryClientProvider>,
    );
    expect(await waitFor(() => byTestId("server-form-command-status") !== null)).toBe(true);
    const line = byTestId("server-form-command-status");
    expect(line?.getAttribute("data-tone")).toBe("ok");
    expect(line?.textContent).toContain("cached and ready");
  });

  test("changing command clears the previous probe line immediately", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const calls: ProbeCall[] = [];
    stubFetch([], calls);
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm initial={blankForm({ transport: "stdio", command: "npx" })} submitLabel="Create server" pending={false} onSubmit={() => {}} />
      </QueryClientProvider>,
    );
    expect(await waitFor(() => byTestId("server-form-command-status") !== null)).toBe(true);
    await typeInto("server-form-command", "uvx");
    // Before the new debounce fires, the npx line must already be gone.
    expect(byTestId("server-form-command-status")).toBeNull();
    expect(await waitFor(() => byTestId("server-form-command-status") !== null)).toBe(true);
    expect(byTestId("server-form-command-status")?.textContent).toContain("will download");
  });

  test("slow stale probe never overwrites the current command line", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    let resolveSlow: ((v: unknown) => void) | null = null;
    const stub = async (input: unknown, init?: RequestInit) => {
      const url = typeof input === "string" ? input : "";
      if (url.startsWith("/api/mcp-servers/command-status")) {
        const body = JSON.parse(String(init?.body ?? "{}")) as { command?: string };
        if (body.command === "npx") {
          return new Promise((resolve) => {
            resolveSlow = resolve as (v: unknown) => void;
          });
        }
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify({ status: "host", detail: "`uvx` found on host PATH" }),
        };
      }
      if (url.startsWith("/api/catalog")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
      }
      return { status: 404, ok: false, text: async () => JSON.stringify({ error: { code: "x", message: "no" } }) };
    };
    Object.defineProperty(globalThis, "fetch", { value: stub, configurable: true, writable: true });
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm initial={blankForm({ transport: "stdio", command: "npx" })} submitLabel="Create server" pending={false} onSubmit={() => {}} />
      </QueryClientProvider>,
    );
    // Slow npx probe is in flight (after debounce); switch to uvx.
    expect(await waitFor(() => resolveSlow !== null)).toBe(true);
    await typeInto("server-form-command", "uvx");
    expect(await waitFor(() => byTestId("server-form-command-status")?.textContent.includes("uvx") ?? false)).toBe(true);
    // The stale npx response lands late; it must not overwrite.
    resolveSlow!({
      status: 200,
      ok: true,
      text: async () => JSON.stringify({ status: "missing", detail: "`npx` STALE-DETAIL" }),
    });
    await settle(150);
    expect(document.body.textContent).not.toContain("STALE-DETAIL");
    expect(byTestId("server-form-command-status")?.textContent).toContain("uvx");
  });

  test("missing that cannot run renders warn tone through the form", async () => {
    // A `missing` WITHOUT the will-download suffix cannot run at
    // all — downloads disabled / no asset for this host. The unit
    // mapper (`servers.test.ts`) pins the tone logic; this pins it
    // end-to-end through the real `ServerForm`, including the
    // warn styling branch (`data-tone="warn"`).
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const stub = async (input: unknown) => {
      const url = typeof input === "string" ? input : "";
      if (url.startsWith("/api/mcp-servers/command-status")) {
        return {
          status: 200,
          ok: true,
          text: async () =>
            JSON.stringify({
              status: "missing",
              detail: "`npx` not on PATH and managed downloads are disabled",
            }),
        };
      }
      if (url.startsWith("/api/catalog")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
      }
      return { status: 404, ok: false, text: async () => JSON.stringify({ error: { code: "x", message: "no" } }) };
    };
    Object.defineProperty(globalThis, "fetch", { value: stub, configurable: true, writable: true });
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm initial={blankForm({ transport: "stdio", command: "npx" })} submitLabel="Create server" pending={false} onSubmit={() => {}} />
      </QueryClientProvider>,
    );
    expect(await waitFor(() => byTestId("server-form-command-status") !== null)).toBe(true);
    const line = byTestId("server-form-command-status");
    expect(line?.getAttribute("data-tone")).toBe("warn");
    expect(line?.textContent).toContain("downloads are disabled");
  });

  test("switching transport stdio -> http clears the probe line", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const calls: ProbeCall[] = [];
    stubFetch([], calls);
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm initial={blankForm({ transport: "stdio", command: "npx" })} submitLabel="Create server" pending={false} onSubmit={() => {}} />
      </QueryClientProvider>,
    );
    expect(await waitFor(() => byTestId("server-form-command-status") !== null)).toBe(true);
    // Transport is the spec's segmented radiogroup: the HTTP segment is
    // its own button, no menu to open.
    const option = byTestId("server-form-transport-streamable_http") as HTMLElement;
    expect(option).not.toBeNull();
    await act(async () => {
      option.click();
    });
    await settle(80);
    expect(byTestId("server-form-command-status")).toBeNull();
  });
});

// /ship test gap M3: the ServerForm OAuth section (global callback URL
// from `/api/me` + copy, explicit Clear OAuth client) had no component
// test — only the pure helpers were pinned.
describe("ServerForm OAuth section", () => {
  test("oauth2_code shows the global callback URL and copies it", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const calls: ProbeCall[] = [];
    stubFetch([], calls);
    const written: string[] = [];
    Object.defineProperty(navigator, "clipboard", {
      value: {
        writeText: async (text: string) => {
          written.push(text);
        },
      },
      configurable: true,
      writable: true,
    });
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <ServerForm
          initial={blankForm({ transport: "streamable_http", url: "https://example.com/mcp", authMode: "oauth2_code" })}
          submitLabel="Create server"
          pending={false}
          onSubmit={() => {}}
        />
      </QueryClientProvider>,
    );
    expect(
      await waitFor(() => byTestId("server-form-oauth-callback-url") !== null),
    ).toBe(true);
    expect(byTestId("server-form-oauth-callback-url")?.textContent).toContain(
      "https://pub.example.com/api/oauth/callback",
    );
    byTestId("server-form-oauth-copy-callback")!.click();
    await settle(60);
    expect(written).toEqual(["https://pub.example.com/api/oauth/callback"]);
    // Create mode: no stored client, so no Clear action.
    expect(byTestId("server-form-oauth-clear")).toBeNull();
  });

  test("edit with a stored client offers Clear and arms the clear flag", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const calls: ProbeCall[] = [];
    stubFetch([], calls);
    let submitted: unknown = null;
    await render(
      mounted,
      <MemoryRouter>
        <QueryClientProvider client={qc()}>
          <ServerForm
            initial={blankForm({
              name: "Example",
              slug: "example",
              transport: "streamable_http",
              url: "https://example.com/mcp",
              authMode: "oauth2_code",
              oauthClientId: "client-123",
            })}
            existing={{ hasApiKey: false, hasOauthSecret: true, hasOauthClientId: true, envKeys: [], headerNames: [] }}
            submitLabel="Save changes"
            pending={false}
            onSubmit={(form) => {
              submitted = form;
            }}
          />
        </QueryClientProvider>
      </MemoryRouter>,
    );
    await settle(60);
    const clear = byTestId("server-form-oauth-clear") as HTMLButtonElement;
    expect(clear).not.toBeNull();
    clear.click();
    await settle(60);
    expect(document.body.textContent).toContain("will be cleared on save");
    // Submit through the form so the armed flag reaches onSubmit.
    // (happy-dom button clicks do not fire form submit; dispatch it.)
    const formEl = document.querySelector("form");
    expect(formEl).not.toBeNull();
    await act(async () => {
      formEl!.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
    });
    await settle(60);
    expect((submitted as { oauthClearClient?: boolean } | null)?.oauthClearClient).toBe(true);
  });

  // Ship#7 recommended fix: Clear OAuth client is authorize-time UX.
  // In client-credentials mode the client must always exist (the
  // server rejects an incomplete config), so the button must not
  // render there.
  test("clear button is absent in client-credentials mode", async () => {
    const { ServerForm, blankForm } = await import("../pages/views/ServerForm.tsx");
    const calls: ProbeCall[] = [];
    stubFetch([], calls);
    await render(
      mounted,
      <MemoryRouter>
        <QueryClientProvider client={qc()}>
          <ServerForm
            initial={blankForm({ transport: "streamable_http", url: "https://example.com/mcp", authMode: "oauth2_client_credentials" })}
            existing={{ hasApiKey: false, hasOauthSecret: true, hasOauthClientId: true, envKeys: [], headerNames: [] }}
            submitLabel="Save changes"
            pending={false}
            onSubmit={() => {}}
          />
        </QueryClientProvider>
      </MemoryRouter>,
    );
    await settle(60);
    expect(byTestId("server-form-oauth-clear")).toBeNull();
  });
});

// Ship#2 test gap: the pending-/api/me claim lives in Servers.tsx
// (dialog mounts on authorizeState alone; only the callback block
// waits for me.data). A leaf-prop test cannot catch a re-added
// me.data gate — mount the page with /api/me hanging forever.
describe("Servers authorize while /api/me is pending", () => {
  test("dialog opens with paste field and no callback block", async () => {
    const { Servers } = await import("../pages/Servers.tsx");
    const auth = {
      auth_mode: "oauth2_code",
      has_api_key: false,
      api_key_location: null,
      api_key_header: null,
      has_oauth_client_secret: false,
      oauth_client_id: null,
      header_names: [],
    };
    const needsReauth = {
      id: "srv-reauth",
      slug: "reauthy",
      name: "Reauthy",
      transport: "streamable_http",
      url: "https://example.com/mcp",
      command: null,
      args: [],
      env_keys: [],
      auth_mode: "oauth2_code",
      auth,
      enabled: true,
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
      verified_at: null,
      status: { status: "needs_reauth" },
    };
    const fetchStub = async (input: unknown, init?: RequestInit) => {
      const url = typeof input === "string" ? input : "";
      if (url.startsWith("/api/me")) {
        // Never resolves: /api/me stays pending for the whole test.
        return new Promise(() => {});
      }
      if (url.startsWith("/api/mcp-servers/srv-reauth/oauth/authorize")) {
        return {
          status: 200,
          ok: true,
          text: async () =>
            JSON.stringify({ authorize_url: "https://idp.example.com/authorize?state=s1" }),
        };
      }
      if (url.startsWith("/api/mcp-servers")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([needsReauth]) };
      }
      if (url.startsWith("/api/catalog")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
      }
      void init;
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
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <MemoryRouter initialEntries={["/servers"]}>
          <Servers />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(await waitFor(() => byTestId("server-actions-srv-reauth") !== null)).toBe(true);
    // Radix menus open on pointerdown, not click (primitives-smoke pattern).
    const trigger = byTestId("server-actions-srv-reauth")!;
    trigger.click();
    await settle(80);
    trigger.dispatchEvent(new window.PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", button: 0 }));
    await settle(80);
    expect(await waitFor(() => byTestId("server-authorize") !== null)).toBe(true);
    const item = byTestId("server-authorize")!;
    item.dispatchEvent(new window.PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", button: 0 }));
    await settle(80);
    item.dispatchEvent(new window.PointerEvent("pointerup", { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", button: 0 }));
    item.click();
    await settle(80);
    expect(await waitFor(() => byTestId("servers-authorize-dialog-panel") !== null)).toBe(true);
    expect(byTestId("servers-authorize-paste-url")).not.toBeNull();
    expect(byTestId("servers-authorize-callback-url")).toBeNull();
    expect(byTestId("servers-authorize-open")).not.toBeNull();
  });

  test("callback saved_not_applied shows the reconnect warning", async () => {
    const { Servers } = await import("../pages/Servers.tsx");
    const fetchStub = async (input: unknown) => {
      const url = typeof input === "string" ? input : "";
      if (url.startsWith("/api/me")) {
        return {
          status: 200,
          ok: true,
          text: async () =>
            JSON.stringify({ email: "a@b.c", public_base_url: "https://pub.example.com" }),
        };
      }
      if (url.startsWith("/api/mcp-servers")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
      }
      if (url.startsWith("/api/catalog")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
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
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <MemoryRouter initialEntries={["/servers?reauth=saved_not_applied"]}>
          <Servers />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(await waitFor(() => byTestId("servers-reauth-saved-not-applied") !== null)).toBe(true);
    expect(byTestId("servers-reauth-ok")).toBeNull();
    await act(async () => {
      byTestId("servers-reauth-saved-not-applied-dismiss")!.click();
    });
    expect(await waitFor(() => byTestId("servers-reauth-saved-not-applied") === null)).toBe(true);
  });

  test("reauthorization completes through paste and confirms on the Servers page", async () => {
    const { Servers } = await import("../pages/Servers.tsx");
    const auth = {
      auth_mode: "oauth2_code",
      has_api_key: false,
      api_key_location: null,
      api_key_header: null,
      has_oauth_client_secret: false,
      oauth_client_id: null,
      header_names: [],
    };
    const needsReauth = {
      id: "srv-reauth",
      slug: "reauthy",
      name: "Reauthy",
      transport: "streamable_http",
      url: "https://example.com/mcp",
      command: null,
      args: [],
      env_keys: [],
      auth_mode: "oauth2_code",
      auth,
      enabled: true,
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
      verified_at: null,
      status: { status: "needs_reauth" },
    };
    const calls: { url: string; method: string; body: string | null }[] = [];
    let serverLoads = 0;
    const fetchStub = async (input: unknown, init?: RequestInit) => {
      const url = typeof input === "string" ? input : "";
      const method = init?.method ?? "GET";
      calls.push({ url, method, body: init?.body ? String(init.body) : null });
      if (url.startsWith("/api/me")) {
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify({ email: "a@b.c", public_base_url: "https://pub.example.com" }),
        };
      }
      if (url.startsWith("/api/mcp-servers/srv-reauth/oauth/authorize")) {
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify({ authorize_url: "https://idp.example.com/authorize?state=s1" }),
        };
      }
      if (url === "/api/oauth/complete") {
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify({ status: "complete" }),
        };
      }
      if (url.startsWith("/api/mcp-servers")) {
        serverLoads += 1;
        return { status: 200, ok: true, text: async () => JSON.stringify([needsReauth]) };
      }
      if (url.startsWith("/api/catalog")) {
        return { status: 200, ok: true, text: async () => JSON.stringify([]) };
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
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <MemoryRouter initialEntries={["/servers"]}>
          <Servers />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    expect(await waitFor(() => byTestId("server-actions-srv-reauth") !== null)).toBe(true);
    const trigger = byTestId("server-actions-srv-reauth")!;
    await act(async () => {
      trigger.click();
    });
    await settle(80);
    await act(async () => {
      trigger.dispatchEvent(new window.PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", button: 0 }));
    });
    await settle(80);
    expect(await waitFor(() => byTestId("server-authorize") !== null)).toBe(true);
    const authorize = byTestId("server-authorize")!;
    await act(async () => {
      authorize.dispatchEvent(new window.PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", button: 0 }));
    });
    await settle(80);
    await act(async () => {
      authorize.dispatchEvent(new window.PointerEvent("pointerup", { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", button: 0 }));
      authorize.click();
    });

    expect(await waitFor(() => byTestId("servers-authorize-dialog-panel") !== null)).toBe(true);
    expect((byTestId("servers-authorize-open") as HTMLAnchorElement).href).toBe(
      "https://idp.example.com/authorize?state=s1",
    );
    expect(await waitFor(() => byTestId("servers-authorize-callback-url") !== null)).toBe(true);
    const redirectUrl = "https://pub.example.com/api/oauth/callback?code=code1&state=s1";
    await typeInto("servers-authorize-paste-url", redirectUrl);
    const form = byTestId("servers-authorize-paste-submit")!.closest("form");
    expect(form).not.toBeNull();
    await act(async () => {
      form!.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
    });

    expect(await waitFor(() => byTestId("servers-reauth-ok") !== null)).toBe(true);
    expect(byTestId("servers-authorize-dialog-panel")).toBeNull();
    const completion = calls.find((call) => call.url === "/api/oauth/complete");
    expect(completion?.method).toBe("POST");
    expect(JSON.parse(completion?.body ?? "null")).toEqual({ url: redirectUrl });
    expect(await waitFor(() => serverLoads > 1)).toBe(true);
  });
});

// --- Disconnect account (credential lifecycle) -----------------------------

/** OAuth server view fixture; `status` overrides the supervisor status. */
function oauthServer(id: string, status: unknown) {
  return {
    id,
    slug: id,
    name: `Name ${id}`,
    transport: "streamable_http",
    url: "https://example.com/mcp",
    command: null,
    args: [],
    env_keys: [],
    auth_mode: "oauth2_code",
    auth: {
      has_api_key: false,
      api_key_location: null,
      api_key_header: null,
      has_oauth2: true,
      oauth_client_id: "fmcp-client",
      has_oauth_secret: false,
      oauth_scopes: ["read"],
      header_names: [],
    },
    enabled: true,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    verified_at: null,
    status,
  };
}

/** Stub the API for a one-server list; `onDisconnect` records the call. */
function stubDisconnectFetch(
  server: unknown,
  calls: { disconnect: number },
  disconnectResponse?: { status: number; body: unknown },
): void {
  const fetchStub = async (input: unknown, init?: RequestInit) => {
    const url = typeof input === "string" ? input : "";
    if (url.startsWith("/api/me")) {
      return {
        status: 200,
        ok: true,
        text: async () =>
          JSON.stringify({ email: "a@b.c", public_base_url: "https://pub.example.com" }),
      };
    }
    if (url.endsWith("/disconnect") && init?.method === "POST") {
      calls.disconnect += 1;
      const resp = disconnectResponse ?? { status: 200, body: server };
      return {
        status: resp.status,
        ok: resp.status >= 200 && resp.status < 300,
        text: async () => JSON.stringify(resp.body),
      };
    }
    if (url.startsWith("/api/mcp-servers")) {
      return { status: 200, ok: true, text: async () => JSON.stringify([server]) };
    }
    if (url.startsWith("/api/catalog")) {
      return { status: 200, ok: true, text: async () => JSON.stringify([]) };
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

/** Open the row's dropdown and fire the Radix pointer sequence on `itemId`. */
async function openMenuAndPress(serverId: string, itemId: string): Promise<void> {
  const trigger = byTestId(`server-actions-${serverId}`)!;
  trigger.click();
  await settle(80);
  trigger.dispatchEvent(
    new window.PointerEvent("pointerdown", {
      bubbles: true,
      cancelable: true,
      pointerId: 1,
      pointerType: "mouse",
      button: 0,
    }),
  );
  await settle(80);
  expect(await waitFor(() => byTestId(itemId) !== null)).toBe(true);
  const item = byTestId(itemId)!;
  for (const type of ["pointerdown", "pointerup"]) {
    item.dispatchEvent(
      new window.PointerEvent(type, {
        bubbles: true,
        cancelable: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
      }),
    );
  }
  item.click();
  await settle(80);
}

test("disconnect action confirms, calls the endpoint, and closes", async () => {
  const { Servers } = await import("../pages/Servers.tsx");
  const server = oauthServer("srv-disc", { status: "needs_reauth" });
  const calls = { disconnect: 0 };
  stubDisconnectFetch(server, calls);
  await render(
    mounted,
    <QueryClientProvider client={qc()}>
      <MemoryRouter initialEntries={["/servers"]}>
        <Servers />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  expect(await waitFor(() => byTestId("server-actions-srv-disc") !== null, 15000)).toBe(true);
  await openMenuAndPress("srv-disc", "server-disconnect");
  // The confirm dialog opens with its copy; nothing is called yet.
  expect(await waitFor(() => byTestId("server-disconnect-confirm") !== null, 15000)).toBe(true);
  expect(calls.disconnect).toBe(0);
  expect(document.body.textContent).toContain("not signed out");
  byTestId("server-disconnect-confirm")!.click();
  expect(await waitFor(() => calls.disconnect === 1, 15000)).toBe(true);
  expect(byTestId("servers-action-error")).toBeNull();
  await settle(400);
  expect(calls.disconnect).toBe(1);
});

test("disconnect failure surfaces at servers-action-error", async () => {
  const { Servers } = await import("../pages/Servers.tsx");
  const server = oauthServer("srv-fail", { status: "connected", tools: 1, since: "t" });
  const calls = { disconnect: 0 };
  stubDisconnectFetch(server, calls, {
    status: 500,
    body: { error: { code: "internal_error", message: "disconnect exploded" } },
  });
  await render(
    mounted,
    <QueryClientProvider client={qc()}>
      <MemoryRouter initialEntries={["/servers"]}>
        <Servers />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  expect(await waitFor(() => byTestId("server-actions-srv-fail") !== null)).toBe(true);
  await openMenuAndPress("srv-fail", "server-disconnect");
  expect(await waitFor(() => byTestId("server-disconnect-confirm") !== null, 15000)).toBe(true);
  byTestId("server-disconnect-confirm")!.click();
  expect(await waitFor(() => byTestId("servers-action-error") !== null)).toBe(true);
});

test("authorize is available for a connected oauth2_code server", async () => {
  const { Servers } = await import("../pages/Servers.tsx");
  const server = oauthServer("srv-live", { status: "connected", tools: 1, since: "t" });
  const calls = { disconnect: 0 };
  stubDisconnectFetch(server, calls);
  await render(
    mounted,
    <QueryClientProvider client={qc()}>
      <MemoryRouter initialEntries={["/servers"]}>
        <Servers />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  expect(await waitFor(() => byTestId("server-actions-srv-live") !== null, 15000)).toBe(true);
  const trigger = byTestId("server-actions-srv-live")!;
  trigger.click();
  await settle(80);
  trigger.dispatchEvent(
    new window.PointerEvent("pointerdown", {
      bubbles: true,
      cancelable: true,
      pointerId: 1,
      pointerType: "mouse",
      button: 0,
    }),
  );
  await settle(80);
  expect(await waitFor(() => byTestId("server-authorize") !== null, 15000)).toBe(true);
});
