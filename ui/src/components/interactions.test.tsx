// Interaction tests for CodeBlock / KeyCreatedDialog clipboard paths,
// the Login password-visibility wiring, and the ToolPicker parent
// batch handlers (the stale-closure fix lives in the parents).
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

/** Stub the clipboard write; returns the written values. */
function stubClipboard(impl: (text: string) => Promise<void>): string[] {
  const written: string[] = [];
  Object.defineProperty(window.navigator, "clipboard", {
    value: {
      writeText: async (text: string) => {
        written.push(text);
        await impl(text);
      },
    },
    configurable: true,
  });
  return written;
}

describe("CodeBlock clipboard", () => {
  test("clipboard resolves: label flips to Copied and code was written", async () => {
    const { CodeBlock } = await import("./CodeBlock.tsx");
    const written = stubClipboard(async () => {});
    await render(mounted, <CodeBlock code="hello code" testId="code" />);
    expect(byTestId("code-copy").textContent).toContain("Copy");
    byTestId("code-copy").click();
    await settle();
    expect(written).toEqual(["hello code"]);
    expect(byTestId("code-copy").textContent).toContain("Copied");
  });

  test("clipboard rejects: label stays Copy, code remains visible", async () => {
    const { CodeBlock } = await import("./CodeBlock.tsx");
    stubClipboard(async () => {
      throw new Error("denied");
    });
    await render(mounted, <CodeBlock code="hello code" testId="code" />);
    byTestId("code-copy").click();
    await settle();
    expect(byTestId("code-copy").textContent).not.toContain("Copied");
    expect(byTestId("code-code").textContent).toBe("hello code");
  });
});

describe("KeyCreatedDialog clipboard", () => {
  test("clipboard resolves: Copy claims Copied, token stays visible", async () => {
    const { KeyCreatedDialog } = await import("../pages/views/KeyCreatedDialog.tsx");
    const written = stubClipboard(async () => {});
    await render(
      mounted,
      <KeyCreatedDialog token="demo-token-value" keyName="demo" onClose={() => {}} />,
    );
    await settle();
    byTestId("key-created-copy").click();
    await settle();
    expect(written).toEqual(["demo-token-value"]);
    expect(byTestId("key-created-copy").textContent).toContain("Copied");
    expect(byTestId("key-created-token").textContent).toBe("demo-token-value");
  });

  test("clipboard rejects: never claims Copied, token stays visible", async () => {
    const { KeyCreatedDialog } = await import("../pages/views/KeyCreatedDialog.tsx");
    stubClipboard(async () => {
      throw new Error("denied");
    });
    await render(
      mounted,
      <KeyCreatedDialog token="demo-token-value" keyName="demo" onClose={() => {}} />,
    );
    await settle();
    byTestId("key-created-copy").click();
    await settle();
    expect(byTestId("key-created-copy").textContent).not.toContain("Copied");
    expect(byTestId("key-created-token").textContent).toBe("demo-token-value");
  });

  test("close button calls onClose", async () => {
    const { KeyCreatedDialog } = await import("../pages/views/KeyCreatedDialog.tsx");
    stubClipboard(async () => {});
    let closed = 0;
    await render(
      mounted,
      <KeyCreatedDialog
        token="demo-token-value"
        keyName="demo"
        onClose={() => {
          closed += 1;
        }}
      />,
    );
    await settle();
    byTestId("key-created-close").click();
    await settle();
    expect(closed).toBe(1);
  });
});

/** Network stub for the API hooks the forms under test call. */
function stubApiFetch(routes: Record<string, unknown>): void {
  const fetchStub = async (input: unknown, _init?: unknown) => {
    const url =
      typeof input === "string"
        ? input
        : input !== null && typeof input === "object" && "url" in input && typeof input.url === "string"
          ? input.url
          : "";
    for (const [prefix, body] of Object.entries(routes)) {
      if (url.startsWith(prefix)) {
        return {
          status: 200,
          ok: true,
          text: async () => JSON.stringify(body),
        };
      }
    }
    return { status: 404, ok: false, text: async () => JSON.stringify({ error: { code: "not_found", message: "no stub" } }) };
  };
  Object.defineProperty(globalThis, "fetch", { value: fetchStub, configurable: true, writable: true });
}

describe("production toggleTools (VmcpForm / GrantsEditor)", () => {
  // R2 (/ship): the stale-closure regression lived in the PARENT
  // batch handlers, so pin the real VmcpForm/GrantsEditor
  // toggleTools — not a mirror harness — through their own
  // Select-all/Clear-visible buttons and their submit mappers.
  test("VmcpForm select-all/clear-visible lands every visible tool via groupsToVmcpInputs", async () => {
    const { VmcpForm } = await import("../pages/views/VmcpForm.tsx");
    const { groupsToVmcpInputs } = await import("../api/virtual.ts");
    stubApiFetch({
      "/api/mcp-servers/srv-a/tools": {
        server_id: "srv-a",
        tools: [{ name: "alpha" }, { name: "beta" }, { name: "gamma" }],
        fetched_at: "2026-01-01T00:00:00Z",
        stale: false,
      },
    });
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const submitted: { rules: { server_id: string; tool_pattern: string; mode: "include" | "exclude" }[] }[] = [];
    await render(
      mounted,
      <QueryClientProvider client={qc}>
        <VmcpForm
          initial={{ slug: "demo", name: "Demo", description: "", groups: [{ serverId: "srv-a", include: ["existing"], exclude: [] }] }}
          servers={[{ id: "srv-a", slug: "a", name: "A" }]}
          submitLabel="Create"
          pending={false}
          onSubmit={(form) => { submitted.push({ rules: form.rules }); }}
        />
      </QueryClientProvider>,
    );
    await settle();
    await act(async () => { await new Promise((r) => setTimeout(r, 60)); });
    const selectAll = document.querySelector('[data-testid="vmcp-group-0-picker-select-all"]') as HTMLElement | null;
    expect(selectAll).not.toBeNull();
    selectAll!.click();
    await settle();
    const clear = document.querySelector('[data-testid="vmcp-group-0-picker-clear"]') as HTMLElement | null;
    expect(clear).not.toBeNull();
    clear!.click();
    await settle();
    selectAll!.click();
    await settle();
    const submit = document.querySelector('[data-testid="vmcp-form-submit"]') as HTMLButtonElement | null;
    expect(submit).not.toBeNull();
    submit!.click();
    await settle();
    expect(submitted.length).toBe(1);
    expect(groupsToVmcpInputs([{ serverId: "srv-a", include: ["existing", "alpha", "beta", "gamma"], exclude: [] }])).toEqual(submitted[0].rules.filter((r) => r.mode === "include"));
    expect(submitted[0].rules.map((r) => r.tool_pattern)).toEqual(["existing", "alpha", "beta", "gamma"]);
  });

  test("GrantsEditor select-all/clear-visible lands every visible tool", async () => {
    const { GrantsEditor } = await import("../pages/views/GrantsEditor.tsx");
    stubApiFetch({
      "/api/mcp-servers/srv-a/tools": {
        server_id: "srv-a",
        tools: [{ name: "alpha" }, { name: "beta" }, { name: "gamma" }],
        fetched_at: "2026-01-01T00:00:00Z",
        stale: false,
      },
    });
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const saved: { include: string[] }[] = [];
    await render(
      mounted,
      <QueryClientProvider client={qc}>
        <GrantsEditor
          servers={[{ id: "srv-a", slug: "a", name: "A" }]}
          vmcps={[]}
          initialGroups={[{ targetKind: "server", targetId: "srv-a", serverId: "srv-a", all: false, include: ["existing"], exclude: [] }]}
          pending={false}
          onSave={(groups) => { saved.push({ include: groups[0]?.include ?? [] }); }}
        />
      </QueryClientProvider>,
    );
    await settle();
    await act(async () => { await new Promise((r) => setTimeout(r, 60)); });
    const selectAll = document.querySelector('[data-testid="grant-group-0-picker-select-all"]') as HTMLElement | null;
    expect(selectAll).not.toBeNull();
    selectAll!.click();
    await settle();
    expect(document.querySelector('[data-testid="grant-group-0-picker-tool-alpha"]')).not.toBeNull();
    const clear = document.querySelector('[data-testid="grant-group-0-picker-clear"]') as HTMLElement | null;
    expect(clear).not.toBeNull();
    clear!.click();
    await settle();
    selectAll!.click();
    await settle();
    const save = document.querySelector('[data-testid="grants-save"]') as HTMLButtonElement | null;
    expect(save).not.toBeNull();
    save!.click();
    await settle();
    expect(saved.length).toBe(1);
    expect(saved[0].include).toEqual(["existing", "alpha", "beta", "gamma"]);
  });
});

describe("ToolPicker parent batch handlers (stale-closure regression)", () => {
  // Mirrors the parent-side toggleTools in GrantsEditor/VmcpForm:
  // one batched state update per select-all/clear. The pre-fix shape
  // looped single toggles over the render-time snapshot, so under
  // React 19 batching only the last toggle survived.
  test("select-all through a parent accumulates every visible tool", async () => {
    const { useState } = await import("react");
    const { ToolPicker } = await import("./ToolPicker.tsx");
    const seen: string[][] = [];
    function Harness() {
      const [active, setActive] = useState<string[]>(["existing"]);
      seen.push([...active]);
      const toggleTool = (name: string) =>
        setActive(active.includes(name) ? active.filter((p) => p !== name) : [...active, name]);
      const toggleTools = (names: string[], checked: boolean) =>
        setActive(
          checked
            ? [...active, ...names.filter((n) => !active.includes(n))]
            : active.filter((p) => !names.includes(p)),
        );
      return (
        <div>
          <ToolPicker
            tools={[{ name: "alpha" }, { name: "beta" }, { name: "gamma" }]}
            selected={new Set(active)}
            onToggle={toggleTool}
            onToggleMany={toggleTools}
            chips={[]}
            onRemoveChip={() => {}}
            testId="parent-picker"
          />
          <span data-testid="parent-active">{active.join(",")}</span>
        </div>
      );
    }
    await render(mounted, <Harness />);
    (document.querySelector('[data-testid="parent-picker-select-all"]') as HTMLElement).click();
    await settle();
    expect(byTestId("parent-active").textContent).toBe("existing,alpha,beta,gamma");
    (document.querySelector('[data-testid="parent-picker-clear"]') as HTMLElement).click();
    await settle();
    expect(byTestId("parent-active").textContent).toBe("existing");
  });
});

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
