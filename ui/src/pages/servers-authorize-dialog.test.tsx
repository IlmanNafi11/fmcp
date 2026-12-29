// Authorize dialog (Task 6): paste-URL completion + callback-URL copy.
// bun + happy-dom harness (shared dom-harness). The dialog component is
// extracted (AuthorizeDialog) so it can be tested without mounting the
// full Servers page (which needs router + more queries). This is the
// repo harness exception to static imports (dom-harness requires it):
// modules under test load only after installDom() reads DOM globals.
// The wiring
// contract — onComplete / onOpenSettings callbacks — is what is pinned.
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

let mounted: Mounted;

beforeEach(() => {
  installDom();
  mounted = mount();
});

const realFetch = globalThis.fetch;
const realClipboard = (navigator as Navigator | undefined)?.clipboard;

afterEach(() => {
  Object.defineProperty(globalThis, "fetch", {
    value: realFetch,
    configurable: true,
    writable: true,
  });
  Object.defineProperty(navigator, "clipboard", {
    value: realClipboard,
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

const PASTED = "https://pub.example.com/api/oauth/callback?code=mock-code&state=xyz";

describe("AuthorizeDialog", () => {
  test("shows the open link, global callback URL and paste field", async () => {
    const { AuthorizeDialog } = await import("./views/AuthorizeDialog.tsx");
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <AuthorizeDialog
          serverName="Linear"
          authorizeUrl="https://provider.example.com/authorize?client_id=fmcp-client"
          callbackUrl="https://pub.example.com/api/oauth/callback"
          onClose={() => {}}
          onComplete={() => {}}
        />
      </QueryClientProvider>,
    );
    await settle(60);
    expect(byTestId("servers-authorize-dialog-panel")).not.toBeNull();

    const open = byTestId("servers-authorize-open") as HTMLAnchorElement;
    expect(open).not.toBeNull();
    expect(open.getAttribute("href")).toBe(
      "https://provider.example.com/authorize?client_id=fmcp-client",
    );
    expect(open.getAttribute("target")).toBe("_blank");

    const callback = byTestId("servers-authorize-callback-url");
    expect(callback?.textContent).toContain("https://pub.example.com/api/oauth/callback");
    expect(byTestId("servers-authorize-paste-url")).not.toBeNull();
    expect(byTestId("servers-authorize-paste-submit")).not.toBeNull();
    // Failure-only surface must be absent on the happy path.
    expect(byTestId("servers-authorize-open-settings")).toBeNull();
  });

  test("copy callback writes the global URL to the clipboard", async () => {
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
    const { AuthorizeDialog } = await import("./views/AuthorizeDialog.tsx");
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <AuthorizeDialog
          serverName="Linear"
          authorizeUrl="https://provider.example.com/authorize"
          callbackUrl="https://pub.example.com/api/oauth/callback"
          onClose={() => {}}
          onComplete={() => {}}
        />
      </QueryClientProvider>,
    );
    await settle(60);
    byTestId("servers-authorize-copy-callback")!.click();
    await settle(60);
    expect(written).toEqual(["https://pub.example.com/api/oauth/callback"]);
  });

  test("paste submit posts to /api/oauth/complete and fires onComplete", async () => {
    const calls: { url: string; body: string | null }[] = [];
    Object.defineProperty(globalThis, "fetch", {
      value: async (input: unknown, init?: RequestInit) => {
        const url =
          typeof input === "string"
            ? input
            : input !== null && typeof input === "object" && "url" in input && typeof input.url === "string"
              ? input.url
              : "";
        calls.push({ url, body: init?.body ? String(init.body) : null });
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify({ status: "complete" }),
        };
      },
      configurable: true,
      writable: true,
    });
    let completed = 0;
    const { AuthorizeDialog } = await import("./views/AuthorizeDialog.tsx");
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <AuthorizeDialog
          serverName="Linear"
          authorizeUrl="https://provider.example.com/authorize"
          callbackUrl="https://pub.example.com/api/oauth/callback"
          onClose={() => {}}
          onComplete={() => {
            completed += 1;
          }}
        />
      </QueryClientProvider>,
    );
    await settle(60);
    await typeInto("servers-authorize-paste-url", PASTED);
    byTestId("servers-authorize-paste-submit")!.click();
    expect(await waitFor(() => completed === 1)).toBe(true);
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/oauth/complete");
    expect(JSON.parse(calls[0].body ?? "{}")).toEqual({ url: PASTED });
  });

  test("paste failure shows role=alert inline and keeps the dialog open", async () => {
    Object.defineProperty(globalThis, "fetch", {
      value: async () => ({
        status: 400,
        ok: false,
        text: async () =>
          JSON.stringify({
            error: {
              code: "validation_error",
              message: "Authorization expired or invalid. Start authorization again.",
            },
          }),
      }),
      configurable: true,
      writable: true,
    });
    let completed = 0;
    const { AuthorizeDialog } = await import("./views/AuthorizeDialog.tsx");
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <AuthorizeDialog
          serverName="Linear"
          authorizeUrl="https://provider.example.com/authorize"
          callbackUrl="https://pub.example.com/api/oauth/callback"
          onClose={() => {}}
          onComplete={() => {
            completed += 1;
          }}
        />
      </QueryClientProvider>,
    );
    await settle(60);
    await typeInto("servers-authorize-paste-url", PASTED);
    byTestId("servers-authorize-paste-submit")!.click();
    expect(
      await waitFor(() => document.body.textContent?.includes("Authorization expired") ?? false),
    ).toBe(true);
    expect(completed).toBe(0);
    const alert = document.querySelector('[role="alert"]');
    expect(alert).not.toBeNull();
    expect(alert?.textContent).toContain("Authorization expired");
    // Dialog still mounted: the paste field survives for a corrected retry.
    expect(byTestId("servers-authorize-paste-url")).not.toBeNull();
  });

  test("authorize failure offers open-settings instead of a dead end", async () => {
    let openedSettings = 0;
    const { AuthorizeDialog } = await import("./views/AuthorizeDialog.tsx");
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <AuthorizeDialog
          serverName="Linear"
          authorizeError="oauth provider does not support automatic client registration; enter a Client ID in server settings"
          callbackUrl="https://pub.example.com/api/oauth/callback"
          onClose={() => {}}
          onComplete={() => {}}
          onOpenSettings={() => {
            openedSettings += 1;
          }}
        />
      </QueryClientProvider>,
    );
    await settle(60);
    expect(await waitFor(() => byTestId("servers-authorize-open-settings") !== null)).toBe(true);
    // The actionable server message is shown verbatim, and the global
    // callback URL is on screen so manual registration can proceed.
    expect(document.body.textContent).toContain("enter a Client ID in server settings");
    expect(byTestId("servers-authorize-callback-url")?.textContent).toContain(
      "https://pub.example.com/api/oauth/callback",
    );
    // No sign-in link exists when there is no authorize URL.
    expect(byTestId("servers-authorize-open")).toBeNull();
    byTestId("servers-authorize-open-settings")!.click();
    expect(openedSettings).toBe(1);
  });

  // /ship blocker: the paste field must accept a bare query string
  // (cross-device flow). type="url" would block submit natively.
  test("paste accepts a raw query string (no URL wrapper)", async () => {
    const calls: { url: string; body: string | null }[] = [];
    Object.defineProperty(globalThis, "fetch", {
      value: async (input: unknown, init?: RequestInit) => {
        const url =
          typeof input === "string"
            ? input
            : input !== null && typeof input === "object" && "url" in input && typeof input.url === "string"
              ? input.url
              : "";
        calls.push({ url, body: init?.body ? String(init.body) : null });
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify({ status: "complete" }),
        };
      },
      configurable: true,
      writable: true,
    });
    let completed = 0;
    const { AuthorizeDialog } = await import("./views/AuthorizeDialog.tsx");
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <AuthorizeDialog
          serverName="Linear"
          authorizeUrl="https://provider.example.com/authorize"
          callbackUrl="https://pub.example.com/api/oauth/callback"
          onClose={() => {}}
          onComplete={() => {
            completed += 1;
          }}
        />
      </QueryClientProvider>,
    );
    await settle(60);
    const input = byTestId("servers-authorize-paste-url") as HTMLInputElement;
    expect(input.getAttribute("type")).toBe("text");
    await typeInto("servers-authorize-paste-url", "code=mock-code&state=xyz");
    byTestId("servers-authorize-paste-submit")!.click();
    expect(await waitFor(() => completed === 1)).toBe(true);
    expect(JSON.parse(calls[0].body ?? "{}")).toEqual({ url: "code=mock-code&state=xyz" });
  });

  // /ship optional: while `/api/me` is pending the dialog must still
  // render (paste works); only the callback block suppresses itself.
  test("renders without callbackUrl while /api/me is pending", async () => {
    const { AuthorizeDialog } = await import("./views/AuthorizeDialog.tsx");
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <AuthorizeDialog
          serverName="Linear"
          authorizeUrl="https://provider.example.com/authorize"
          onClose={() => {}}
          onComplete={() => {}}
        />
      </QueryClientProvider>,
    );
    await settle(60);
    expect(byTestId("servers-authorize-dialog-panel")).not.toBeNull();
    expect(byTestId("servers-authorize-paste-url")).not.toBeNull();
    expect(byTestId("servers-authorize-callback-url")).toBeNull();
  });
});

// Canva's shape: the server authorizes with a loopback redirect, so on a
// hosted deployment the sign-in tab lands on a URL the browser cannot
// open. The dialog must say that is expected, and only when the flow
// really carries a loopback redirect.
describe("AuthorizeDialog loopback redirect", () => {
  const loopbackAuthorizeUrl =
    "https://provider.example.com/authorize?client_id=fmcp-client" +
    "&redirect_uri=http%3A%2F%2F127.0.0.1%2Fapi%2Foauth%2Fcallback&state=s1";

  test("shows the paste-it-anyway hint for a loopback redirect", async () => {
    const { AuthorizeDialog } = await import("./views/AuthorizeDialog.tsx");
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <AuthorizeDialog
          serverName="Canva"
          authorizeUrl={loopbackAuthorizeUrl}
          callbackUrl="https://pub.example.com/api/oauth/callback"
          onClose={() => {}}
          onComplete={() => {}}
        />
      </QueryClientProvider>,
    );
    await settle(60);
    const hint = byTestId("servers-authorize-loopback-hint");
    expect(hint).not.toBeNull();
    expect(hint?.textContent).toContain("127.0.0.1");
    // The hint replaces nothing: paste still works.
    expect(byTestId("servers-authorize-paste-url")).not.toBeNull();
  });

  test("stays hidden for a deployment callback", async () => {
    const { AuthorizeDialog } = await import("./views/AuthorizeDialog.tsx");
    await render(
      mounted,
      <QueryClientProvider client={qc()}>
        <AuthorizeDialog
          serverName="Linear"
          authorizeUrl="https://provider.example.com/authorize?client_id=fmcp-client&redirect_uri=https%3A%2F%2Fpub.example.com%2Fapi%2Foauth%2Fcallback&state=s1"
          callbackUrl="https://pub.example.com/api/oauth/callback"
          onClose={() => {}}
          onComplete={() => {}}
        />
      </QueryClientProvider>,
    );
    await settle(60);
    expect(byTestId("servers-authorize-loopback-hint")).toBeNull();
  });
});
