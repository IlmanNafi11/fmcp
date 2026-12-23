// Reset-password three-step route tests (U6): email step posts and moves to
// the sent step with the address chip; sent step's resend is disabled with a
// counting-down label; change step validates match + policy, toggles the two
// fields independently, posts confirm, and returns to email with a notice on
// an expired token.
// bun + happy-dom harness (shared dom-harness); components load after
// installDom().
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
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

type Reply = { status: number; body: unknown };

function stubFetch(handler: (url: string, init?: RequestInit) => Reply): {
  calls: { url: string; body: string | null }[];
} {
  const calls: { url: string; body: string | null }[] = [];
  Object.defineProperty(globalThis, "fetch", {
    value: async (input: unknown, init?: RequestInit) => {
      const url = typeof input === "string" ? input : "";
      calls.push({ url, body: init?.body ? String(init.body) : null });
      const reply = handler(url, init);
      return {
        status: reply.status,
        ok: reply.status >= 200 && reply.status < 300,
        text: async () => JSON.stringify(reply.body),
      };
    },
    configurable: true,
    writable: true,
  });
  return { calls };
}

async function renderReset(entry: string): Promise<void> {
  const { ResetPassword } = await import("./ResetPassword.tsx");
  await render(
    mounted,
    <MemoryRouter initialEntries={[entry]}>
      <Routes>
        <Route path="/reset-password" element={<ResetPassword />} />
        <Route path="/reset-password/sent" element={<ResetPassword />} />
        <Route path="/reset-password/change" element={<ResetPassword />} />
        <Route path="/login" element={<div data-testid="login-stub">login</div>} />
      </Routes>
    </MemoryRouter>,
  );
}

describe("ResetPassword email step", () => {
  test("renders the email step copy and controls", async () => {
    stubFetch(() => ({ status: 202, body: { status: "accepted" } }));
    await renderReset("/reset-password");
    expect(document.querySelector("h1")?.textContent).toBe("Reset your password");
    expect(byTestId("reset-email-input")).not.toBeNull();
    expect(byTestId("reset-send-button")?.textContent).toContain("Send reset link");
    expect(byTestId("auth-backdrop")).not.toBeNull();
  });

  test("posts the address and moves to the sent step echoing it", async () => {
    const { calls } = stubFetch(() => ({ status: 202, body: { status: "accepted" } }));
    await renderReset("/reset-password");
    await typeInto("reset-email-input", "admin@example.invalid");
    const form = byTestId("reset-email-form") as HTMLFormElement;
    await act(async () => {
      form.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
      const { promise, resolve } = Promise.withResolvers<void>();
      setTimeout(resolve, 40);
      await promise;
    });
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/password-reset/request");
    expect(JSON.parse(calls[0].body ?? "{}")).toEqual({
      email: "admin@example.invalid",
    });
    expect(byTestId("reset-sent-address")?.textContent).toBe("admin@example.invalid");
    expect(document.querySelector("h1")?.textContent).toBe("Check your inbox");
  });
});

describe("ResetPassword sent step", () => {
  test("disables resend with a counting-down label", async () => {
    stubFetch(() => ({ status: 202, body: { status: "accepted" } }));
    await renderReset("/reset-password/sent?email=admin%40example.invalid");
    const resend = byTestId("reset-resend-button") as HTMLButtonElement;
    expect(resend.disabled).toBe(true);
    expect(resend.textContent).toBe("Resend in 45s");
    await settle(1100);
    expect(resend.textContent).toBe("Resend in 44s");
  });

  test("links back to the email step with the address filled", async () => {
    stubFetch(() => ({ status: 202, body: { status: "accepted" } }));
    await renderReset("/reset-password/sent?email=admin%40example.invalid");
    const link = document.querySelector(".auth-footer a") as HTMLAnchorElement;
    expect(link.getAttribute("href")).toBe(
      "/reset-password?email=admin%40example.invalid",
    );
    expect(link.textContent).toBe("Use a different email");
  });
});

describe("ResetPassword change step", () => {
  test("the two visibility toggles act independently", async () => {
    stubFetch(() => ({ status: 200, body: { status: "password_updated" } }));
    await renderReset("/reset-password/change?token=tok");
    const first = byTestId("reset-password-input") as HTMLInputElement;
    const second = byTestId("reset-confirm-password-input") as HTMLInputElement;
    const firstToggle = byTestId("reset-password-toggle")!;
    const secondToggle = byTestId("reset-confirm-password-toggle")!;
    expect(first.type).toBe("password");
    expect(second.type).toBe("password");

    firstToggle.click();
    await settle();
    expect(first.type).toBe("text");
    expect(second.type).toBe("password");
    expect(firstToggle.getAttribute("aria-pressed")).toBe("true");
    expect(secondToggle.getAttribute("aria-pressed")).toBe("false");

    secondToggle.click();
    await settle();
    expect(second.type).toBe("text");
    expect(first.type).toBe("text");

    firstToggle.click();
    await settle();
    expect(first.type).toBe("password");
    expect(second.type).toBe("text");
    expect(secondToggle.getAttribute("aria-pressed")).toBe("true");
  });

  test("reports a mismatch on the re-type field without clearing either", async () => {
    const { calls } = stubFetch(() => ({ status: 200, body: { status: "password_updated" } }));
    await renderReset("/reset-password/change?token=tok");
    await typeInto("reset-password-input", "correct-horse-1!");
    await typeInto("reset-confirm-password-input", "correct-horse-2!");
    const form = byTestId("reset-change-form") as HTMLFormElement;
    await act(async () => {
      form.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
      await settle(20);
    });
    expect(calls).toHaveLength(0);
    expect(byTestId("reset-confirm-help")?.textContent).toBe("Passwords do not match.");
    expect(byTestId("reset-confirm-password-input")?.getAttribute("aria-invalid")).toBe(
      "true",
    );
    expect((byTestId("reset-password-input") as HTMLInputElement).value).toBe(
      "correct-horse-1!",
    );
    expect((byTestId("reset-confirm-password-input") as HTMLInputElement).value).toBe(
      "correct-horse-2!",
    );
  });

  test("rejects a weak password before any request", async () => {
    const { calls } = stubFetch(() => ({ status: 200, body: { status: "password_updated" } }));
    await renderReset("/reset-password/change?token=tok");
    await typeInto("reset-password-input", "short-1!");
    await typeInto("reset-confirm-password-input", "short-1!");
    const form = byTestId("reset-change-form") as HTMLFormElement;
    await act(async () => {
      form.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
      await settle(20);
    });
    expect(calls).toHaveLength(0);
    expect(byTestId("reset-password-help")?.textContent).toBe("Use at least 12 characters.");
  });

  test("posts the confirm payload and returns to login on success", async () => {
    const { calls } = stubFetch(() => ({ status: 200, body: { status: "password_updated" } }));
    await renderReset("/reset-password/change?token=tok-123");
    await typeInto("reset-password-input", "correct-horse-1!");
    await typeInto("reset-confirm-password-input", "correct-horse-1!");
    const form = byTestId("reset-change-form") as HTMLFormElement;
    await act(async () => {
      form.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
      const { promise, resolve } = Promise.withResolvers<void>();
      setTimeout(resolve, 40);
      await promise;
    });
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/password-reset/confirm");
    expect(JSON.parse(calls[0].body ?? "{}")).toEqual({
      token: "tok-123",
      password: "correct-horse-1!",
      confirm_password: "correct-horse-1!",
    });
    expect(byTestId("login-stub")).not.toBeNull();
  });

  test("returns to the email step with a notice when the token is expired", async () => {
    stubFetch((url) => {
      if (url === "/api/password-reset/confirm") {
        return {
          status: 400,
          body: {
            error: { code: "reset_token_invalid", message: "Invalid or expired link." },
          },
        };
      }
      return { status: 202, body: { status: "accepted" } };
    });
    await renderReset("/reset-password/change?token=stale");
    await typeInto("reset-password-input", "correct-horse-1!");
    await typeInto("reset-confirm-password-input", "correct-horse-1!");
    const form = byTestId("reset-change-form") as HTMLFormElement;
    await act(async () => {
      form.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
      const { promise, resolve } = Promise.withResolvers<void>();
      setTimeout(resolve, 40);
      await promise;
    });
    expect(byTestId("reset-email-form")).not.toBeNull();
    expect(byTestId("reset-notice")?.textContent).toBe(
      "That reset link has expired. Request a new one.",
    );
  });
});
