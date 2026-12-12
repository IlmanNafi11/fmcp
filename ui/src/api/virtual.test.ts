import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  grantWireToGroups,
  groupsToGrantInputs,
  groupsToVmcpInputs,
  isExactToolName,
  isRevokedKey,
  keyStatusLabel,
  rulesToGroups,
  toGrantInput,
  toGrantsInput,
  toVmcpInput,
  toVmcpToolsInput,
  type GrantRow,
  type StoredGrant,
  type VmcpRuleRow,
} from "./virtual.ts";

/** Shared fixtures: one server row + one vmcp rule row factory. */

function grantRow(overrides: Partial<GrantRow> = {}): GrantRow {
  return {
    targetKind: "server",
    targetId: "srv-1",
    toolPattern: "",
    mode: "all",
    ...overrides,
  };
}

function vmcpRule(overrides: Partial<VmcpRuleRow> = {}): VmcpRuleRow {
  return {
    serverId: "srv-1",
    toolPattern: "echo_*",
    mode: "exclude",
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

describe("toGrantInput", () => {
  test("all mode omits the pattern even when a stale value is present", () => {
    const input = toGrantInput(grantRow({ mode: "all", toolPattern: "get_*" }));
    assert.deepEqual(input, { target_kind: "server", target_id: "srv-1", mode: "all" });
    assert.equal("tool_pattern" in input, false);
  });

  test("include mode sends the trimmed pattern", () => {
    const input = toGrantInput(
      grantRow({ targetKind: "vmcp", targetId: "vm-1", mode: "include", toolPattern: "  get_*  " }),
    );
    assert.deepEqual(input, {
      target_kind: "vmcp",
      target_id: "vm-1",
      tool_pattern: "get_*",
      mode: "include",
    });
  });

  test("exclude mode sends the pattern", () => {
    const input = toGrantInput(grantRow({ mode: "exclude", toolPattern: "delete_*" }));
    assert.equal(input.tool_pattern, "delete_*");
    assert.equal(input.mode, "exclude");
  });

  test("blank pattern is omitted for include/exclude (never empty string)", () => {
    const input = toGrantInput(grantRow({ mode: "include", toolPattern: "   " }));
    assert.equal("tool_pattern" in input, false);
  });
});

describe("toGrantsInput", () => {
  test("drops rows with a blank target id", () => {
    const body = toGrantsInput([
      grantRow({ targetId: "srv-1" }),
      grantRow({ targetId: "  " }),
      grantRow({ targetKind: "vmcp", targetId: "vm-1", mode: "include", toolPattern: "*" }),
    ]);
    assert.deepEqual(body, {
      grants: [
        { target_kind: "server", target_id: "srv-1", mode: "all" },
        { target_kind: "vmcp", target_id: "vm-1", tool_pattern: "*", mode: "include" },
      ],
    });
  });

  test("empty rows produce an empty grants array (revokes all grants)", () => {
    assert.deepEqual(toGrantsInput([]), { grants: [] });
    assert.deepEqual(toGrantsInput([grantRow({ targetId: "" })]), { grants: [] });
  });
});

describe("toVmcpToolsInput", () => {
  test("drops rows with a blank server id or blank pattern", () => {
    const body = toVmcpToolsInput([
      vmcpRule(),
      vmcpRule({ serverId: "" }),
      vmcpRule({ toolPattern: "   " }),
      vmcpRule({ serverId: "srv-2", toolPattern: "get_*", mode: "include" }),
    ]);
    assert.deepEqual(body, {
      tools: [
        { server_id: "srv-1", tool_pattern: "echo_*", mode: "exclude" },
        { server_id: "srv-2", tool_pattern: "get_*", mode: "include" },
      ],
    });
  });

  test("trims the pattern", () => {
    const body = toVmcpToolsInput([vmcpRule({ toolPattern: "  echo_*  " })]);
    assert.equal(body.tools[0].tool_pattern, "echo_*");
  });
});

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
      [{ target_kind: "server", target_id: "srv-1", mode: "all" }],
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
});

describe("keyStatusLabel / isRevokedKey", () => {
  const base = {
    id: "k1",
    name: "scoped",
    display_id: "fmk_ab12",
    created_at: "2026-12-09T00:00:00Z",
    expires_at: null,
    revoked_at: null,
    last_used_at: null,
  };

  test("active key is not revoked", () => {
    assert.equal(isRevokedKey(base), false);
    assert.equal(keyStatusLabel(base), "Active");
  });

  test("revoked key shows revoked badge", () => {
    const revoked = { ...base, revoked_at: "2026-12-10T00:00:00Z" };
    assert.equal(isRevokedKey(revoked), true);
    assert.equal(keyStatusLabel(revoked), "Revoked");
  });

  test("expired key shows expired badge", () => {
    const expired = { ...base, expires_at: "2020-01-01T00:00:00Z" };
    assert.equal(isRevokedKey(expired), true);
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
