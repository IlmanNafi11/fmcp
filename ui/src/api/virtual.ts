import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "./client.ts";

/**
 * Typed client for `/api/virtual-mcp` + `/api/virtual-keys` (plan 04 Task 3).
 *
 * Wire shapes mirror the Rust handlers exactly:
 * - VMCP view: flattened `Vmcp` fields plus `tools: VmcpToolRule[]`
 *   (`{ server_id, tool_pattern, mode: "include"|"exclude" }`).
 * - Key view: `VirtualKeyView` — never carries the plaintext token.
 *   The create response (`CreatedKey`) flattens the view and adds
 *   `token`, the only place the token ever appears.
 * - Grants PUT body: `{ grants: [{ target_kind, target_id, tool_pattern?, mode }] }`
 *   with `mode: "all"|"include"|"exclude"`; the response is the stored
 *   grant list in store shape (`{ target: { Server|Vmcp: id }, ... }`),
 *   which the editor treats as opaque read-back only (there is no GET
 *   grants endpoint, so an editor session starts from rows the user
 *   builds in-session rather than re-reading the store).
 * - Preview: `GET /api/virtual-mcp/:id/preview-tools` →
 *   `[{ exposed_name, server_slug, tool }]`, resolved server-side through
 *   the same matcher the inbound MCP path uses.
 *
 * Pure mapping helpers (`toGrantInput`, `toGrantsInput`, `toVmcpInput`,
 * `toVmcpToolsInput`, `keyStatusLabel`) are exported for unit tests
 * (`virtual.test.ts`, run with `node --test` like `servers.test.ts`).
 * They follow the servers.ts omission rule: blank/irrelevant fields are
 * omitted, never sent as empty strings — the server validates patterns
 * and targets, and an empty pattern would shadow a pattern-less grant.
 */

/** Rule mode of a VMCP tool filter (`include` beats `exclude`). */
export type VmcpRuleMode = "include" | "exclude";

/** One VMCP tool rule as stored (`virtual_mcp_tools` row). */
export interface VmcpToolRule {
  server_id: string;
  tool_pattern: string;
  mode: VmcpRuleMode;
}

/** `GET/POST/PUT /api/virtual-mcp` element: VMCP fields + its rules. */
export interface VmcpView {
  id: string;
  slug: string;
  name: string;
  description: string | null;
  created_at: string;
  updated_at: string;
  tools: VmcpToolRule[];
}

/**
 * POST/PUT body for a VMCP. Optional fields are OMITTED when blank so an
 * edit without a slug/name leaves the stored value untouched (the update
 * handler only applies `Some` fields).
 */
export interface VmcpInput {
  slug?: string;
  name?: string;
  description?: string;
}

/** `PUT /api/virtual-mcp/:id/tools` body element. */
export interface VmcpToolInput {
  server_id: string;
  tool_pattern: string;
  mode: VmcpRuleMode;
}

/** `GET /api/virtual-mcp/:id/preview-tools` element. */
export interface PreviewTool {
  exposed_name: string;
  server_slug: string;
  /** Originating upstream server id (D2) — group tools by this, never by slug. */
  server_id: string;
  tool: string;
  /** Origin snapshot is stale (server not connected); drives the Stale badge. */
  stale: boolean;
}

/** `GET /api/virtual-keys` element: never carries the plaintext token. */
export interface VirtualKeyView {
  id: string;
  name: string;
  display_id: string;
  created_at: string;
  expires_at: string | null;
  revoked_at: string | null;
  last_used_at: string | null;
}

/** `POST /api/virtual-keys` response: the view plus the one-time token. */
export interface CreatedKey extends VirtualKeyView {
  token: string;
}

/** Create-key body; `expires_at` omitted when the admin leaves it blank. */
export interface CreateKeyInput {
  name: string;
  expires_at?: string;
}

/** Grant target kind (`target_kind` on the wire). */
export type GrantTargetKind = "server" | "vmcp";

/** Grant mode over its target. */
export type GrantMode = "all" | "include" | "exclude";

/** `PUT /api/virtual-keys/:id/grants` body element. */
export interface GrantInput {
  target_kind: GrantTargetKind;
  target_id: string;
  /**
   * Upstream-server scope (D2). Server targets always serialize their
   * own id here (the server normalizes it); VMCP targets carry it only
   * when the grant is server-scoped — omitted means the legacy
   * target-wide grant, which must round-trip untouched.
   */
  server_id?: string;
  tool_pattern?: string;
  mode: GrantMode;
}

/**
 * One stored grant as read back by `GET /api/virtual-keys/:id/grants`
 * (D1). Mirrors the store's `Grant` wire shape exactly: `target` is
 * externally tagged, `server_id` is absent for unscoped legacy rows,
 * and `tool_pattern` is `null` for pattern-less (`all`) grants.
 */
export interface StoredGrant {
  target: { Server: string } | { Vmcp: string };
  server_id?: string;
  tool_pattern: string | null;
  mode: GrantMode;
}

/**
 * Editor unit for key grants (D3): one (target, server scope)
 * partition carrying its include/exclude pattern sets. `all=true`
 * means a single pattern-less `all` grant and both sets are empty;
 * a VMCP target with `serverId: null` is the legacy target-wide
 * scope and must serialize without `server_id`.
 */
export interface GrantGroup {
  targetKind: GrantTargetKind;
  targetId: string;
  serverId: string | null;
  all: boolean;
  include: string[];
  exclude: string[];
}

/**
 * Editor unit for VMCP rules: VMCP rules are always scoped to one
 * upstream server, so a group is one server's include/exclude sets.
 */
export interface VmcpGroup {
  serverId: string;
  include: string[];
  exclude: string[];
}

/** Editor row for one grant: pattern is a free-text input ("" = none). */
export interface GrantRow {
  targetKind: GrantTargetKind;
  targetId: string;
  toolPattern: string;
  mode: GrantMode;
}

/** Editor row for one VMCP rule. */
export interface VmcpRuleRow {
  serverId: string;
  toolPattern: string;
  mode: VmcpRuleMode;
}

/** A key is unusable when revoked or past its expiry. */
export function isRevokedKey(key: Pick<VirtualKeyView, "revoked_at" | "expires_at">): boolean {
  if (key.revoked_at !== null) return true;
  return key.expires_at !== null && Date.parse(key.expires_at) < Date.now();
}

/** Badge label for a key row; revoked wins over expired. */
export function keyStatusLabel(key: Pick<VirtualKeyView, "revoked_at" | "expires_at">): string {
  if (key.revoked_at !== null) return "Revoked";
  if (key.expires_at !== null && Date.parse(key.expires_at) < Date.now()) return "Expired";
  return "Active";
}

/**
 * One editor grant row → wire input. `tool_pattern` is omitted for
 * `all` mode (a pattern on an `all` grant would narrow it) and whenever
 * the trimmed pattern is empty.
 */
export function toGrantInput(row: GrantRow): GrantInput {
  const pattern = row.toolPattern.trim();
  const input: GrantInput = {
    target_kind: row.targetKind,
    target_id: row.targetId.trim(),
    mode: row.mode,
  };
  if (row.mode !== "all" && pattern.length > 0) {
    input.tool_pattern = pattern;
  }
  return input;
}

/**
 * Editor rows → PUT body. Rows without a target are dropped (the server
 * would reject a blank `target_id` as unknown); an all-dropped set is a
 * valid empty grants list (the key then sees nothing).
 */
export function toGrantsInput(rows: GrantRow[]): { grants: GrantInput[] } {
  return {
    grants: rows
      .filter((row) => row.targetId.trim().length > 0)
      .map((row) => toGrantInput(row)),
  };
}

/**
 * Editor VMCP form → wire input. Create mode requires slug+name
 * (`required` on the inputs enforces that client-side); edit mode omits
 * blank slug/name so unchanged fields survive, and omits a blank
 * description so clearing the field does not wipe a stored one unless
 * the admin types a replacement.
 */
export function toVmcpInput(
  form: { slug: string; name: string; description: string },
  mode: "create" | "edit" = "create",
): VmcpInput {
  const input: VmcpInput = {};
  const slug = form.slug.trim();
  const name = form.name.trim();
  const description = form.description.trim();
  if (slug.length > 0) input.slug = slug;
  if (name.length > 0) input.name = name;
  if (description.length > 0) input.description = description;
  void mode;
  return input;
}

/**
 * Editor rule rows → PUT body. Rows with a blank server or blank
 * pattern are dropped: the server rejects an unknown `server_id` and an
 * invalid (empty) glob, so both would fail the whole replace.
 */
export function toVmcpToolsInput(rows: VmcpRuleRow[]): { tools: VmcpToolInput[] } {
  return {
    tools: rows
      .filter((row) => row.serverId.trim().length > 0 && row.toolPattern.trim().length > 0)
      .map((row) => ({
        server_id: row.serverId.trim(),
        tool_pattern: row.toolPattern.trim(),
        mode: row.mode,
      })),
  };
}

/**
 * True iff `pattern` names exactly one tool: non-blank and free of
 * glob metacharacters (`*`, `?`, `[`). The picker uses this to decide
 * checkbox-vs-chip: exact names can be checkboxes, anything else
 * (legacy globs, `*`, names absent from the snapshot) is a chip.
 */
export function isExactToolName(pattern: string): boolean {
  const trimmed = pattern.trim();
  return trimmed.length > 0 && !/\*|\?|\[/.test(trimmed);
}

/** Push `pattern` onto `set` trimmed, de-duplicated, blanks dropped. */
function pushPattern(set: string[], pattern: string | null | undefined): void {
  if (pattern === null || pattern === undefined) return;
  const trimmed = pattern.trim();
  if (trimmed.length === 0 || set.includes(trimmed)) return;
  set.push(trimmed);
}

/**
 * Stored grants (D1 readback) → editor groups, keyed by
 * (target kind, target id, server scope) in first-seen order.
 * Same-named tools on different servers never merge: the server
 * scope is part of the key, so `get_users` scoped to server A and
 * `get_users` scoped to server B stay in separate groups (D2).
 * An `all` row marks its group `all` and contributes no patterns.
 */
export function grantWireToGroups(grants: StoredGrant[]): GrantGroup[] {
  const groups: GrantGroup[] = [];
  const byKey = new Map<string, GrantGroup>();
  for (const grant of grants) {
    let targetKind: GrantTargetKind;
    let targetId: string;
    if ("Server" in grant.target) {
      targetKind = "server";
      targetId = grant.target.Server;
    } else {
      targetKind = "vmcp";
      targetId = grant.target.Vmcp;
    }
    const serverId = grant.server_id ?? null;
    const key = `${targetKind}\u0000${targetId}\u0000${serverId ?? ""}`;
    let group = byKey.get(key);
    if (group === undefined) {
      group = {
        targetKind,
        targetId,
        serverId,
        all: false,
        include: [],
        exclude: [],
      };
      byKey.set(key, group);
      groups.push(group);
    }
    if (grant.mode === "all") {
      group.all = true;
    } else if (grant.mode === "include") {
      pushPattern(group.include, grant.tool_pattern);
    } else {
      pushPattern(group.exclude, grant.tool_pattern);
    }
  }
  return groups;
}

/**
 * Editor groups → PUT grant inputs. `all` groups emit exactly one
 * pattern-less `all` row (stray patterns are ignored: an `all` grant
 * already covers the whole scope). Server targets always carry
 * `server_id === targetId`; VMCP targets carry `server_id` only when
 * scoped, so legacy unscoped grants round-trip unscoped. Blank
 * patterns are dropped, duplicates de-duplicated, and include rows
 * precede exclude rows within a group.
 */
export function groupsToGrantInputs(groups: GrantGroup[]): GrantInput[] {
  const inputs: GrantInput[] = [];
  for (const group of groups) {
    const targetId = group.targetId.trim();
    if (targetId.length === 0) continue;
    const base: GrantInput = {
      target_kind: group.targetKind,
      target_id: targetId,
      mode: "all",
    };
    if (group.all) {
      inputs.push(base);
      continue;
    }
    if (group.targetKind === "server") {
      base.server_id = targetId;
    } else if (group.serverId !== null && group.serverId.trim().length > 0) {
      base.server_id = group.serverId.trim();
    }
    const seen = new Set<string>();
    const emit = (patterns: string[], mode: "include" | "exclude"): void => {
      for (const raw of patterns) {
        const pattern = raw.trim();
        if (pattern.length === 0 || seen.has(pattern)) continue;
        seen.add(pattern);
        inputs.push({ ...base, tool_pattern: pattern, mode });
      }
    };
    emit(group.include, "include");
    emit(group.exclude, "exclude");
  }
  return inputs;
}

/**
 * Stored VMCP rules → editor groups, one per upstream server in
 * first-seen order. VMCP rules are server-scoped by construction, so
 * grouping only merges rows that share a `server_id`.
 */
export function rulesToGroups(rules: VmcpToolRule[]): VmcpGroup[] {
  const groups: VmcpGroup[] = [];
  const byServer = new Map<string, VmcpGroup>();
  for (const rule of rules) {
    const serverId = rule.server_id.trim();
    if (serverId.length === 0) continue;
    let group = byServer.get(serverId);
    if (group === undefined) {
      group = { serverId, include: [], exclude: [] };
      byServer.set(serverId, group);
      groups.push(group);
    }
    if (rule.mode === "include") {
      pushPattern(group.include, rule.tool_pattern);
    } else {
      pushPattern(group.exclude, rule.tool_pattern);
    }
  }
  return groups;
}

/**
 * Editor VMCP groups → PUT tool inputs. Blank servers/patterns are
 * dropped (the server rejects both and would fail the whole
 * replace); duplicates are de-duplicated, include rows precede
 * exclude rows within a group.
 */
export function groupsToVmcpInputs(groups: VmcpGroup[]): VmcpToolInput[] {
  const inputs: VmcpToolInput[] = [];
  for (const group of groups) {
    const serverId = group.serverId.trim();
    if (serverId.length === 0) continue;
    const seen = new Set<string>();
    const emit = (patterns: string[], mode: VmcpRuleMode): void => {
      for (const raw of patterns) {
        const pattern = raw.trim();
        if (pattern.length === 0 || seen.has(pattern)) continue;
        seen.add(pattern);
        inputs.push({ server_id: serverId, tool_pattern: pattern, mode });
      }
    };
    emit(group.include, "include");
    emit(group.exclude, "exclude");
  }
  return inputs;
}

export const VMCPS_QUERY_KEY = ["virtual-mcp"] as const;
export const VIRTUAL_KEYS_QUERY_KEY = ["virtual-keys"] as const;

/** VMCP list (each element carries its rule set). */
export function useVmcps() {
  return useQuery<VmcpView[]>({
    queryKey: VMCPS_QUERY_KEY,
    queryFn: () => api<VmcpView[]>("/api/virtual-mcp"),
  });
}


/** VMCP-only tool preview (same matcher as the inbound MCP path). */
export function useVmcpPreview(id: string | null) {
  return useQuery<PreviewTool[]>({
    queryKey: ["virtual-mcp-preview", id] as const,
    queryFn: () =>
      api<PreviewTool[]>(`/api/virtual-mcp/${encodeURIComponent(id ?? "")}/preview-tools`),
    enabled: id !== null,
  });
}

export function useCreateVmcp() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: VmcpInput) =>
      api<VmcpView>("/api/virtual-mcp", { method: "POST", body: JSON.stringify(input) }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: VMCPS_QUERY_KEY });
    },
  });
}

export function useUpdateVmcp() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ id, input }: { id: string; input: VmcpInput }) =>
      api<VmcpView>(`/api/virtual-mcp/${encodeURIComponent(id)}`, {
        method: "PUT",
        body: JSON.stringify(input),
      }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: VMCPS_QUERY_KEY });
    },
  });
}

export function useDeleteVmcp() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) =>
      api<unknown>(`/api/virtual-mcp/${encodeURIComponent(id)}`, { method: "DELETE" }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: VMCPS_QUERY_KEY });
    },
  });
}

/** Replace a VMCP's rule set. */
export function useSetVmcpTools() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ id, input }: { id: string; input: { tools: VmcpToolInput[] } }) =>
      api<VmcpView>(`/api/virtual-mcp/${encodeURIComponent(id)}/tools`, {
        method: "PUT",
        body: JSON.stringify(input),
      }),
    onSuccess: (_data, variables) => {
      void queryClient.invalidateQueries({ queryKey: VMCPS_QUERY_KEY });
      void queryClient.invalidateQueries({ queryKey: ["virtual-mcp-preview", variables.id] });
    },
  });
}

/** Virtual key list (token-free views only). */
export function useVirtualKeys() {
  return useQuery<VirtualKeyView[]>({
    queryKey: VIRTUAL_KEYS_QUERY_KEY,
    queryFn: () => api<VirtualKeyView[]>("/api/virtual-keys"),
  });
}

/** Create a key; the response carries the plaintext token exactly once. */
export function useCreateVirtualKey() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: CreateKeyInput) =>
      api<CreatedKey>("/api/virtual-keys", { method: "POST", body: JSON.stringify(input) }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: VIRTUAL_KEYS_QUERY_KEY });
    },
  });
}

/** Revoke a key in place (the record stays for audit; badge updates). */
export function useRevokeVirtualKey() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) =>
      api<unknown>(`/api/virtual-keys/${encodeURIComponent(id)}`, { method: "DELETE" }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: VIRTUAL_KEYS_QUERY_KEY });
    },
  });
}

export const KEY_GRANTS_QUERY_KEY = ["virtual-key-grants"] as const;

/**
 * Stored grants for one key (D1 readback), so the editor seeds from
 * reality — scoped grants and legacy patterns included — instead of
 * starting blank. Disabled until a key is selected.
 */
export function useKeyGrants(keyId: string | null) {
  return useQuery<StoredGrant[]>({
    queryKey: [...KEY_GRANTS_QUERY_KEY, keyId] as const,
    queryFn: () =>
      api<StoredGrant[]>(`/api/virtual-keys/${encodeURIComponent(keyId ?? "")}/grants`),
    enabled: keyId !== null,
  });
}

/** Replace a key's grant set. */
export function useSetGrants() {
  return useMutation({
    mutationFn: ({ id, input }: { id: string; input: { grants: GrantInput[] } }) =>
      api<unknown>(`/api/virtual-keys/${encodeURIComponent(id)}/grants`, {
        method: "PUT",
        body: JSON.stringify(input),
      }),
  });
}
