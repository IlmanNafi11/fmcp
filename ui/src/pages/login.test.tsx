// Login screen (U5): providers gate on the Google button, the auth_error
// inline message, and the preserved test ids the browser harness drives.
// bun + happy-dom harness (shared dom-harness); components load after
// installDom().
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router";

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

async function settle(ms = 20): Promise<void> {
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
    await settle(20);
  }
  return check();
}

/** Type per character the way React's value tracker accepts (dom-harness pattern). */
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

function stubFetch(google: boolean): void {
  Object.defineProperty(globalThis, "fetch", {
    value: async (input: unknown) => {
      const url = typeof input === "string" ? input : "";
      const body = url === "/api/auth/providers" ? { google } : {};
      return {
        status: 200,
        ok: true,
        text: async () => JSON.stringify(body),
      };
    },
    configurable: true,
    writable: true,
  });
}

async function renderLogin(entry = "/login"): Promise<void> {
  const { Login } = await import("./Login.tsx");
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await render(
    mounted,
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[entry]}>
        <Routes>
          <Route path="/login" element={<Login />} />
          <Route path="/" element={<div data-testid="home-stub">home</div>} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("Login", () => {
  test("renders the artboard composition with the preserved test ids", async () => {
    stubFetch(false);
    await renderLogin();
    expect(byTestId("auth-screen")).not.toBeNull();
    expect(byTestId("auth-backdrop")).not.toBeNull();
    expect(byTestId("auth-logo")).not.toBeNull();
    expect(byTestId("login-email-input")).not.toBeNull();
    expect(byTestId("login-password-input")).not.toBeNull();
    expect(byTestId("login-submit-button")).not.toBeNull();
    expect(byTestId("login-password-toggle")).not.toBeNull();
    expect(document.querySelector("h1")?.textContent).toBe("Log in to Design Portal");
    expect(byTestId("login-submit-button")?.textContent).toContain("Log In");
  });

  test("hides the Google button when providers report google:false", async () => {
    stubFetch(false);
    await renderLogin();
    await settle(40);
    expect(byTestId("login-google-button")).toBeNull();
  });

  test("shows the Google link with the sanitized next target when enabled", async () => {
    stubFetch(true);
    await renderLogin("/login?next=%2Fservers");
    expect(
      await waitFor(() => byTestId("login-google-button") !== null),
    ).toBe(true);
    const google = byTestId("login-google-button") as HTMLAnchorElement;
    expect(google.tagName).toBe("A");
    expect(google.getAttribute("href")).toBe(
      "/api/auth/google/start?next=%2Fservers",
    );
    expect(google.textContent).toContain("Log in with Google");
  });

  test("turns an off-app next into home in the Google link", async () => {
    stubFetch(true);
    await renderLogin("/login?next=https%3A%2F%2Fevil.example%2F");
    expect(
      await waitFor(() => byTestId("login-google-button") !== null),
    ).toBe(true);
    const google = byTestId("login-google-button") as HTMLAnchorElement;
    expect(google.getAttribute("href")).toBe("/api/auth/google/start?next=%2F");
  });

  test("renders the generic Google failure inline from auth_error=google", async () => {
    stubFetch(false);
    await renderLogin("/login?auth_error=google");
    const alert = byTestId("login-error");
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toBe("Could not sign in with Google. Try again.");
  });

  test("posts the credentials to /api/login", async () => {
    const calls: { url: string; body: string | null }[] = [];
    Object.defineProperty(globalThis, "fetch", {
      value: async (input: unknown, init?: RequestInit) => {
        const url = typeof input === "string" ? input : "";
        calls.push({ url, body: init?.body ? String(init.body) : null });
        if (url === "/api/auth/providers") {
          return { status: 200, ok: true, text: async () => JSON.stringify({ google: false }) };
        }
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify({ email: "admin@example.invalid" }),
        };
      },
      configurable: true,
      writable: true,
    });
    await renderLogin();
    await typeInto("login-email-input", "admin@example.invalid");
    await typeInto("login-password-input", "verify-password-1234");
    const form = byTestId("login-form") as HTMLFormElement;
    await act(async () => {
      form.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
      const { promise, resolve } = Promise.withResolvers<void>();
      setTimeout(resolve, 40);
      await promise;
    });
    const login = calls.find((c) => c.url === "/api/login");
    expect(login).toBeDefined();
    expect(JSON.parse(login?.body ?? "{}")).toEqual({
      email: "admin@example.invalid",
      password: "verify-password-1234",
    });
  });
});
