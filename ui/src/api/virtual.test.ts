import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  expiryPresetLabel,
  isExactToolName,
  keyMask,
  patchVmcpRow,
  toGrantInput,
  toVmcpInput,
  toVmcpToolInput,
  type GrantInput,
  type KeyDetailResponse,
  type KeyViewResponse,
  type StoredGrant,
  type UpdateKeyInput,
  type VirtualKeyView,
  type VmcpView,
} from "./virtual.ts";

function vmcpView(overrides: Partial<VmcpView> = {}): VmcpView {
  return {
    id: "vm-1",
    slug: "design",
    name: "Design and docs",
    description: "Docs and design tools",
    created_at: "2026-12-23T09:10:00Z",
    updated_at: "2026-12-23T09:10:00Z",
    enabled: true,
    base_url: "https://beta-fmcp.example/mcp/design",
    server_count: 2,
    account_count: 2,
    tools_exposed: 41,
    tools_total: 55,
    tools: [],
    ...overrides,
  };
}

/** Stored-grant factory (D1 readback shape): scoped VMCP include by default. */
function storedGrant(overrides: Partial<StoredGrant> = {}): StoredGrant {
  return {
    target: { Vmcp: "vm-1" },
    server_id: "srv-a",
    tool_pattern: "echo",
    mode: "include",
    ...overrides,
  };
}

describe("toVmcpInput", () => {
  test("create sends trimmed slug/name and omits blank description", () => {
    const body = toVmcpInput({ slug: " writing ", name: " Writing stack ", description: "  " });
    assert.deepEqual(body, { slug: "writing", name: "Writing stack" });
    assert.equal("description" in body, false);
  });

  test("create sends a non-blank description trimmed", () => {
    const body = toVmcpInput({ slug: "writing", name: "Writing", description: "  docs tools " });
    assert.deepEqual(body, { slug: "writing", name: "Writing", description: "docs tools" });
  });

  test("edit omits blank slug/name so unchanged fields survive", () => {
    const body = toVmcpInput({ slug: "  ", name: "", description: "new desc" }, "edit");
    assert.deepEqual(body, { description: "new desc" });
  });
});

describe("toGrantInput", () => {
  test("includes account_id when present (trimmed) for a multi-account target", () => {
    assert.deepEqual(
      toGrantInput({
        targetKind: "server",
        targetId: " srv-a ",
        accountId: " acc-b ",
        serverId: " srv-a ",
        toolPattern: " list_* ",
        mode: "include",
      }),
      {
        target_kind: "server",
        target_id: "srv-a",
        account_id: "acc-b",
        server_id: "srv-a",
        tool_pattern: "list_*",
        mode: "include",
      },
    );
  });

  test("omits account_id when null or blank (single-account implicit primary)", () => {
    for (const accountId of [undefined, null, "", "   "]) {
      const grant = toGrantInput({
        targetKind: "vmcp",
        targetId: "vm-1",
        accountId,
        mode: "all",
      });
      assert.equal("account_id" in grant, false);
      assert.equal("server_id" in grant, false);
      assert.equal("tool_pattern" in grant, false);
      assert.deepEqual(grant, { target_kind: "vmcp", target_id: "vm-1", mode: "all" });
    }
  });
});

describe("toVmcpToolInput", () => {
  test("includes account_id when present and can omit legacy server_id", () => {
    assert.deepEqual(
      toVmcpToolInput({
        accountId: " acc-b ",
        toolPattern: " * ",
        mode: "include",
      }),
      { account_id: "acc-b", tool_pattern: "*", mode: "include" },
    );
  });

  test("omits account_id when absent or blank (single-account implicit primary)", () => {
    for (const accountId of [undefined, null, "", "  "]) {
      assert.deepEqual(
        toVmcpToolInput({ serverId: "srv-a", accountId, toolPattern: "echo", mode: "exclude" }),
        { server_id: "srv-a", tool_pattern: "echo", mode: "exclude" },
      );
    }
  });
});

describe("isExactToolName", () => {
  test("plain name is exact", () => {
    assert.equal(isExactToolName("get_users"), true);
  });

  test("wildcard, question mark, and bracket patterns are not exact", () => {
    assert.equal(isExactToolName("get_*"), false);
    assert.equal(isExactToolName("get_?sers"), false);
    assert.equal(isExactToolName("a[b"), false);
    assert.equal(isExactToolName("*"), false);
  });

  test("empty string is not an exact tool name", () => {
    assert.equal(isExactToolName(""), false);
    assert.equal(isExactToolName("  "), false);
  });
});

describe("patchVmcpRow", () => {
  test("replaces only the matching row with the returned view", () => {
    const other = vmcpView({ id: "vm-2", slug: "writing", name: "Writing stack" });
    const before = vmcpView();
    const updated = vmcpView({
      enabled: false,
      tools_exposed: 0,
      tools_total: 0,
      updated_at: "2026-12-24T09:10:00Z",
    });
    const next = patchVmcpRow([before, other], updated);
    assert.deepEqual(next, [updated, other]);
    assert.equal(next[1], other);
  });
});

describe("virtual key wire shapes (§16-21)", () => {
  const view: VirtualKeyView = {
    id: "k1",
    name: "Design ops",
    display_id: "fmk_…4f2a",
    created_at: "2026-12-10T08:00:00Z",
    expires_at: "2027-03-10T08:00:00Z",
    revoked_at: null,
    last_used_at: null,
    status: "active",
    expiry_preset: "90d",
    created_by_email: "alan@example.com",
    rotation_count: 0,
    rotated_from_id: null,
    grants_summary: {
      server_ids: ["srv-a"],
      vmcp_ids: ["vm-1"],
      account_ids: ["acc-a"],
      scoped_rows: 1,
    },
  };

  test("key view carries the server-computed status and grant summary", () => {
    // Round-trip through JSON as the API client parses it.
    const parsed = JSON.parse(JSON.stringify(view)) as VirtualKeyView;
    assert.equal(parsed.status, "active");
    assert.equal(parsed.expiry_preset, "90d");
    assert.equal(parsed.created_by_email, "alan@example.com");
    assert.equal(parsed.rotation_count, 0);
    assert.equal(parsed.rotated_from_id, null);
    assert.deepEqual(parsed.grants_summary, {
      server_ids: ["srv-a"],
      vmcp_ids: ["vm-1"],
      account_ids: ["acc-a"],
      scoped_rows: 1,
    });
  });

  test("detail response pairs the view with stored grants in store shape", () => {
    const detail: KeyDetailResponse = { key: view, grants: [storedGrant()] };
    assert.deepEqual(detail.grants, [
      {
        target: { Vmcp: "vm-1" },
        server_id: "srv-a",
        tool_pattern: "echo",
        mode: "include",
      },
    ]);
  });

  test("view response keeps a stale target with nulls and disabled", () => {
    const response: KeyViewResponse = {
      key: view,
      servers: [
        {
          id: "srv-a",
          name: null,
          slug: null,
          enabled: false,
          account_id: null,
          account_name: null,
          account_handle: null,
          tools: { all: true, include: [], exclude: [] },
        },
      ],
      vmcps: [],
    };
    assert.equal(response.servers[0].name, null);
    assert.equal(response.servers[0].enabled, false);
    assert.equal(response.servers[0].tools.all, true);
    assert.equal(response.servers[0].account_id, null);
  });

  test("view target carries account identity alongside its tools", () => {
    const response: KeyViewResponse = {
      key: view,
      servers: [
        {
          id: "srv-a",
          name: "Canva",
          slug: "canva",
          enabled: true,
          account_id: "acc-b",
          account_name: "Canva personal",
          account_handle: "q3w8r2t6",
          tools: { all: false, include: ["list_designs"], exclude: [] },
        },
      ],
      vmcps: [],
    };
    assert.equal(response.servers[0].account_id, "acc-b");
    assert.equal(response.servers[0].account_name, "Canva personal");
    assert.equal(response.servers[0].account_handle, "q3w8r2t6");
  });

  test("vmcp view carries account_count and per-account rules", () => {
    const parsed = JSON.parse(
      JSON.stringify(
        vmcpView({
          account_count: 2,
          tools: [
            { server_id: "srv-a", account_id: "acc-a", tool_pattern: "*", mode: "include" },
            { server_id: "srv-a", account_id: "acc-b", tool_pattern: "echo", mode: "exclude" },
          ],
        }),
      ),
    ) as VmcpView;
    assert.equal(parsed.account_count, 2);
    assert.equal(parsed.tools[0].account_id, "acc-a");
    assert.equal(parsed.tools[1].account_id, "acc-b");
  });

  test("update body omits absent fields and carries the full grant list when present", () => {
    const grants: GrantInput[] = [
      { target_kind: "server", target_id: "srv-a", server_id: "srv-a", mode: "all" },
    ];
    const input: UpdateKeyInput = { name: "Design ops (laptop)", expiry_preset: "1y", grants };
    assert.deepEqual(JSON.parse(JSON.stringify(input)), {
      name: "Design ops (laptop)",
      expiry_preset: "1y",
      grants: [{ target_kind: "server", target_id: "srv-a", server_id: "srv-a", mode: "all" }],
    });
    const partial: UpdateKeyInput = { expiry_preset: "never" };
    assert.deepEqual(Object.keys(partial), ["expiry_preset"]);
  });

  test("expiry preset labels match the four Straye options", () => {
    assert.equal(expiryPresetLabel("30d"), "30 days");
    assert.equal(expiryPresetLabel("90d"), "90 days");
    assert.equal(expiryPresetLabel("1y"), "1 year");
    assert.equal(expiryPresetLabel("never"), "Never");
    assert.equal(expiryPresetLabel(null), "Keep current expiry");
  });

  test("mask is fmk_ + 12 bullets + the display label tail", () => {
    assert.equal(keyMask("fmk_…4f2a"), "fmk_••••••••••••4f2a");
    assert.equal(keyMask("fmk_…4f2a").includes("•"), true);
  });
});
