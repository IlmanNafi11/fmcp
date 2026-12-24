import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  expiryPresetLabel,
  grantWireToGroups,
  groupsToGrantInputs,
  groupsToVmcpInputs,
  isExactToolName,
  keyMask,
  keyStatusLabel,
  patchVmcpRow,
  rulesToGroups,
  toVmcpInput,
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

describe("grant groups round-trip (wire -> groups -> inputs)", () => {
  test("scoped VMCP grant with mixed include+exclude survives untouched", () => {
    const stored: StoredGrant[] = [
      { target: { Vmcp: "vm-1" }, server_id: "srv-a", tool_pattern: "get_users", mode: "include" },
      { target: { Vmcp: "vm-1" }, server_id: "srv-a", tool_pattern: "delete_*", mode: "exclude" },
      { target: { Vmcp: "vm-1" }, server_id: "srv-b", tool_pattern: "*", mode: "include" },
    ];
    const inputs = groupsToGrantInputs(grantWireToGroups(stored));
    assert.deepEqual(inputs, [
      {
        target_kind: "vmcp",
        target_id: "vm-1",
        server_id: "srv-a",
        tool_pattern: "get_users",
        mode: "include",
      },
      {
        target_kind: "vmcp",
        target_id: "vm-1",
        server_id: "srv-a",
        tool_pattern: "delete_*",
        mode: "exclude",
      },
      {
        target_kind: "vmcp",
        target_id: "vm-1",
        server_id: "srv-b",
        tool_pattern: "*",
        mode: "include",
      },
    ]);
  });

  test("unscoped legacy grant stays unscoped (server_id omitted, not 'null' or '')", () => {
    const stored: StoredGrant[] = [
      { target: { Vmcp: "vm-1" }, tool_pattern: "get_*", mode: "include" },
    ];
    const inputs = groupsToGrantInputs(grantWireToGroups(stored));
    assert.deepEqual(inputs, [
      { target_kind: "vmcp", target_id: "vm-1", tool_pattern: "get_*", mode: "include" },
    ]);
    assert.equal("server_id" in inputs[0], false);
  });

  test("all-mode grant becomes an all group and emits no pattern/server_id", () => {
    const stored: StoredGrant[] = [
      { target: { Vmcp: "vm-1" }, tool_pattern: null, mode: "all" },
    ];
    const groups = grantWireToGroups(stored);
    assert.deepEqual(groups, [
      { targetKind: "vmcp", targetId: "vm-1", serverId: null, all: true, include: [], exclude: [] },
    ]);
    assert.deepEqual(groupsToGrantInputs(groups), [
      { target_kind: "vmcp", target_id: "vm-1", mode: "all" },
    ]);
  });

  // /ship Critical regression: a scoped VMCP `all` grant must keep its
  // server_id through the editor round-trip — dropping it silently
  // widens the grant to every server in the VMCP.
  test("scoped VMCP all grant round-trips its server_id", () => {
    const stored: StoredGrant[] = [
      { target: { Vmcp: "vm-1" }, server_id: "srv-a", tool_pattern: null, mode: "all" },
    ];
    const groups = grantWireToGroups(stored);
    assert.deepEqual(groups, [
      { targetKind: "vmcp", targetId: "vm-1", serverId: "srv-a", all: true, include: [], exclude: [] },
    ]);
    assert.deepEqual(groupsToGrantInputs(groups), [
      { target_kind: "vmcp", target_id: "vm-1", server_id: "srv-a", mode: "all" },
    ]);
  });

  test("server-target all grant serializes server_id === targetId", () => {
    const stored: StoredGrant[] = [
      { target: { Server: "srv-9" }, server_id: "srv-9", tool_pattern: null, mode: "all" },
    ];
    assert.deepEqual(groupsToGrantInputs(grantWireToGroups(stored)), [
      { target_kind: "server", target_id: "srv-9", server_id: "srv-9", mode: "all" },
    ]);
  });

  test("server-target grant serializes server_id === targetId", () => {
    const stored: StoredGrant[] = [
      { target: { Server: "srv-9" }, server_id: "srv-9", tool_pattern: "echo", mode: "include" },
    ];
    const inputs = groupsToGrantInputs(grantWireToGroups(stored));
    assert.deepEqual(inputs, [
      {
        target_kind: "server",
        target_id: "srv-9",
        server_id: "srv-9",
        tool_pattern: "echo",
        mode: "include",
      },
    ]);
  });

  test("same tool name on two servers stays in separate groups (never merged)", () => {
    const stored: StoredGrant[] = [
      storedGrant({ tool_pattern: "get_users" }),
      storedGrant({ server_id: "srv-b", tool_pattern: "get_users" }),
    ];
    const groups = grantWireToGroups(stored);
    assert.equal(groups.length, 2);
    assert.deepEqual(
      groups.map((g) => g.serverId),
      ["srv-a", "srv-b"],
    );
    assert.equal(groupsToGrantInputs(groups).length, 2);
  });

  // Equivalence pins for the retired per-row mappers (`toGrantInput` /
  // `toGrantsInput`): the group mapper must keep their contract —
  // `all` omits the pattern, patterns are trimmed, blank target ids
  // are dropped, and an empty group list serializes to [] (revoke-all).
  test("all group ignores stray patterns and trims; blank target dropped; empty list revokes all", () => {
    assert.deepEqual(
      groupsToGrantInputs([
        {
          targetKind: "vmcp",
          targetId: " vm-1 ",
          serverId: null,
          all: false,
          include: ["  get_*  "],
          exclude: [],
        },
      ]),
      [{ target_kind: "vmcp", target_id: "vm-1", tool_pattern: "get_*", mode: "include" }],
    );
    assert.deepEqual(
      groupsToGrantInputs([
        { targetKind: "server", targetId: "srv-1", serverId: "srv-1", all: true, include: ["get_*"], exclude: [] },
        { targetKind: "server", targetId: "  ", serverId: null, all: false, include: ["*"], exclude: [] },
      ]),
      [{ target_kind: "server", target_id: "srv-1", server_id: "srv-1", mode: "all" }],
    );
    assert.deepEqual(groupsToGrantInputs([]), []);
    assert.deepEqual(
      groupsToGrantInputs([
        { targetKind: "server", targetId: "", serverId: null, all: false, include: ["*"], exclude: [] },
      ]),
      [],
    );
  });

  test("include-empty group emits no include rows; '*' include emits one '*' row", () => {
    assert.deepEqual(
      groupsToGrantInputs([
        { targetKind: "vmcp", targetId: "vm-1", serverId: "srv-a", all: false, include: [], exclude: ["x"] },
      ]),
      [
        {
          target_kind: "vmcp",
          target_id: "vm-1",
          server_id: "srv-a",
          tool_pattern: "x",
          mode: "exclude",
        },
      ],
    );
    assert.deepEqual(
      groupsToGrantInputs([
        { targetKind: "vmcp", targetId: "vm-1", serverId: "srv-a", all: false, include: ["*"], exclude: [] },
      ]),
      [
        {
          target_kind: "vmcp",
          target_id: "vm-1",
          server_id: "srv-a",
          tool_pattern: "*",
          mode: "include",
        },
      ],
    );
  });

  test("all group ignores stray patterns (defensive: emits exactly one all row)", () => {
    assert.deepEqual(
      groupsToGrantInputs([
        {
          targetKind: "server",
          targetId: "srv-1",
          serverId: "srv-1",
          all: true,
          include: ["stale"],
          exclude: [],
        },
      ]),
      // Server targets always serialize server_id === targetId (the
      // /ship Critical fix attaches scope before the all-branch).
      [{ target_kind: "server", target_id: "srv-1", server_id: "srv-1", mode: "all" }],
    );
  });

  test("duplicate patterns within a group are de-duplicated, order preserved", () => {
    const stored: StoredGrant[] = [
      storedGrant(),
      storedGrant(),
      storedGrant({ tool_pattern: "ping" }),
    ];
    assert.deepEqual(grantWireToGroups(stored)[0].include, ["echo", "ping"]);
  });

  test("blank pattern rows from the wire are dropped, never re-emitted as ''", () => {
    const stored: StoredGrant[] = [
      storedGrant({ tool_pattern: "" }),
      storedGrant(),
    ];
    assert.deepEqual(groupsToGrantInputs(grantWireToGroups(stored)), [
      {
        target_kind: "vmcp",
        target_id: "vm-1",
        server_id: "srv-a",
        tool_pattern: "echo",
        mode: "include",
      },
    ]);
  });
});

describe("grantWireToGroups grouping", () => {
  test("groups are keyed by (target, server scope) and keep first-seen order", () => {
    const stored: StoredGrant[] = [
      { target: { Vmcp: "vm-1" }, server_id: "srv-b", tool_pattern: "b1", mode: "include" },
      { target: { Vmcp: "vm-1" }, server_id: "srv-a", tool_pattern: "a1", mode: "include" },
      { target: { Vmcp: "vm-1" }, server_id: "srv-b", tool_pattern: "b2", mode: "exclude" },
    ];
    const groups = grantWireToGroups(stored);
    assert.deepEqual(
      groups.map((g) => [g.serverId, g.include, g.exclude]),
      [
        ["srv-b", ["b1"], ["b2"]],
        ["srv-a", ["a1"], []],
      ],
    );
  });

  test("pattern-less include/exclude rows (null) contribute no pattern", () => {
    const stored: StoredGrant[] = [
      { target: { Vmcp: "vm-1" }, server_id: "srv-a", tool_pattern: null, mode: "include" },
    ];
    const groups = grantWireToGroups(stored);
    assert.equal(groups.length, 1);
    assert.equal(groups[0].all, false);
    assert.deepEqual(groups[0].include, []);
  });
});

describe("VMCP rule groups round-trip", () => {
  test("duplicate server rule rows merge into one group, globs preserved", () => {
    const rules = [
      { server_id: "srv-a", tool_pattern: "get_users", mode: "include" as const },
      { server_id: "srv-a", tool_pattern: "delete_*", mode: "exclude" as const },
      { server_id: "srv-b", tool_pattern: "*", mode: "include" as const },
      { server_id: "srv-a", tool_pattern: "get_*", mode: "include" as const },
    ];
    const groups = rulesToGroups(rules);
    assert.deepEqual(groups, [
      { serverId: "srv-a", include: ["get_users", "get_*"], exclude: ["delete_*"] },
      { serverId: "srv-b", include: ["*"], exclude: [] },
    ]);
    assert.deepEqual(groupsToVmcpInputs(groups), [
      { server_id: "srv-a", tool_pattern: "get_users", mode: "include" },
      { server_id: "srv-a", tool_pattern: "get_*", mode: "include" },
      { server_id: "srv-a", tool_pattern: "delete_*", mode: "exclude" },
      { server_id: "srv-b", tool_pattern: "*", mode: "include" },
    ]);
  });

  test("empty rule set round-trips to empty", () => {
    assert.deepEqual(rulesToGroups([]), []);
    assert.deepEqual(groupsToVmcpInputs([]), []);
  });

  test("blank server or blank pattern rows are dropped on serialize", () => {
    assert.deepEqual(
      groupsToVmcpInputs([
        { serverId: "  ", include: ["echo"], exclude: [] },
        { serverId: "srv-a", include: ["", "  "], exclude: [] },
      ]),
      [],
    );
  });

  // Equivalence pins for the retired `toVmcpToolsInput`: blank server
  // ids / blank patterns are dropped, patterns are trimmed.
  test("patterns are trimmed on serialize", () => {
    assert.deepEqual(
      groupsToVmcpInputs([{ serverId: "srv-1", include: ["  echo_*  "], exclude: [] }]),
      [{ server_id: "srv-1", tool_pattern: "echo_*", mode: "include" }],
    );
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

describe("keyStatusLabel", () => {
  const base = {
    id: "k1",
    name: "scoped",
    display_id: "fmk_ab12",
    created_at: "2026-12-09T00:00:00Z",
    expires_at: null,
    revoked_at: null,
    last_used_at: null,
  };

  test("active key shows active badge", () => {
    assert.equal(keyStatusLabel(base), "Active");
  });

  test("revoked key shows revoked badge", () => {
    const revoked = { ...base, revoked_at: "2026-12-10T00:00:00Z" };
    assert.equal(keyStatusLabel(revoked), "Revoked");
  });

  test("expired key shows expired badge", () => {
    const expired = { ...base, expires_at: "2020-01-01T00:00:00Z" };
    assert.equal(keyStatusLabel(expired), "Expired");
  });

  test("revoked wins over expired", () => {
    const both = {
      ...base,
      expires_at: "2020-01-01T00:00:00Z",
      revoked_at: "2026-12-10T00:00:00Z",
    };
    assert.equal(keyStatusLabel(both), "Revoked");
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
    grants_summary: { server_ids: ["srv-a"], vmcp_ids: ["vm-1"], scoped_rows: 1 },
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
      scoped_rows: 1,
    });
  });

  test("detail response pairs the view with stored grants", () => {
    const detail: KeyDetailResponse = { key: view, grants: [storedGrant()] };
    assert.deepEqual(grantWireToGroups(detail.grants), [
      {
        targetKind: "vmcp",
        targetId: "vm-1",
        serverId: "srv-a",
        all: false,
        include: ["echo"],
        exclude: [],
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
          tools: { all: true, include: [], exclude: [] },
        },
      ],
      vmcps: [],
    };
    assert.equal(response.servers[0].name, null);
    assert.equal(response.servers[0].enabled, false);
    assert.equal(response.servers[0].tools.all, true);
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
