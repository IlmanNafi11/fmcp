// Interaction tests for the Login password-visibility wiring.
// bun + happy-dom harness (see dom-harness.tsx). Components are
// imported dynamically AFTER the DOM is installed; only type
// imports are static.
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

afterEach(() => {
  unmount(mounted);
  uninstallDom();
});

function byTestId(id: string): HTMLElement {
  const el = document.querySelector(`[data-testid="${id}"]`) as HTMLElement | null;
  expect(el).not.toBeNull();
  return el as HTMLElement;
}

async function settle(): Promise<void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 10));
  });
}

describe("Login password visibility wiring", () => {
  test("toggle flips input type and aria-pressed together", async () => {
    const { Login } = await import("../pages/Login.tsx");
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    await render(
      mounted,
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/login"]}>
          <Login />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await settle();
    const input = byTestId("login-password-input") as HTMLInputElement;
    const toggle = byTestId("login-password-toggle");
    expect(input.type).toBe("password");
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    expect(toggle.getAttribute("aria-label")).toBe("Show password");
    toggle.click();
    await settle();
    expect(input.type).toBe("text");
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    expect(toggle.getAttribute("aria-label")).toBe("Hide password");
    toggle.click();
    await settle();
    expect(input.type).toBe("password");
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
  });
});
