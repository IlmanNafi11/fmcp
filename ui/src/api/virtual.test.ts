import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  isRevokedKey,
  keyStatusLabel,
  toGrantInput,
  toGrantsInput,
  toVmcpInput,
  toVmcpToolsInput,
  type GrantRow,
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

describe("keyStatusLabel / isRevokedKey", () => {
  const base = {
    id: "k1",
    name: "scoped",
    token_prefix: "fmk_ab12",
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
