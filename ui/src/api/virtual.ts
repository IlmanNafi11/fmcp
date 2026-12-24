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
 *   `{ tools: [...], stale_by_server: { server_id: bool } }`; the map
 *   covers member servers that contribute zero rows (no snapshot), whose
 *   staleness no per-tool flag could carry. Resolved server-side through
 *   the same matcher the inbound MCP path uses.
 *
 * Pure mapping helpers (`toVmcpInput`, `keyStatusLabel`, and the
 * grant/rule group mappers) are exported for unit tests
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
  enabled: boolean;
  /** `<public_base_url>/mcp/<slug>` when configured, else null. */
  base_url: string | null;
  server_count: number;
  tools_exposed: number;
  tools_total: number;
  tools: VmcpToolRule[];
}

/**
 * POST/PUT body for a VMCP (contracts §13). Optional fields are
 * OMITTED when absent so an edit without a slug/name leaves the stored
 * value untouched (the update handler only applies `Some` fields).
 * `tools` present replaces the full rule set; absent keeps it; `[]`
 * clears it. `enabled` absent keeps the stored flag.
 */
export interface VmcpInput {
  slug?: string;
  name?: string;
  description?: string;
  enabled?: boolean;
  tools?: VmcpToolInput[];
}

/** One attached server's read-only breakdown (`GET /:id/view`). */
export interface VmcpServerView {
  server_id: string;
  server_slug: string;
  server_name: string;
  status: "ready" | "unavailable";
  tools_total: number;
  included: string[];
  excluded: string[];
}

/** `GET /api/virtual-mcp/:id/view` envelope for the View dialog. */
export interface VmcpDetailView {
  vmcp: VmcpView;
  servers: VmcpServerView[];
}

/** Minimal server shape a VMCP rules editor needs (id + display label). */
export interface VmcpServerOption {
  id: string;
  slug: string;
  name: string;
  /** Tools known from the server list status; undefined when not connected. */
  toolCount?: number;
  /** VMCP options only: member server ids from the VMCP's rules. */
  memberServerIds?: string[];
}

/** `PUT /api/virtual-mcp/:id/tools` body element. */
export interface VmcpToolInput {
  server_id: string;
  tool_pattern: string;
  mode: VmcpRuleMode;
}

/** One `GET /api/virtual-mcp/:id/preview-tools` tool row. */
export interface PreviewTool {
  exposed_name: string;
  server_slug: string;
  /** Originating upstream server id (D2) — group tools by this, never by slug. */
  server_id: string;
  tool: string;
  /** Origin snapshot is stale (server not connected); drives the Stale badge. */
  stale: boolean;
}

/**
 * `GET /api/virtual-mcp/:id/preview-tools` envelope: visible tools plus
 * per-server staleness for EVERY member server named by a rule —
 * including servers contributing zero rows, which the per-tool flag
 * cannot represent.
 */
export interface PreviewResponse {
  tools: PreviewTool[];
  stale_by_server: Record<string, boolean>;
}

/** Server-computed key status (contracts §16); never recomputed in the UI. */
export type VirtualKeyStatus = "active" | "expired" | "revoked";

/** The four Straye Expires choices; `null` on a legacy custom-expiry key. */
export type ExpiryPreset = "30d" | "90d" | "1y" | "never";

/** Distinct granted targets plus the count of scoped grant rows. */
export interface GrantSummary {
  server_ids: string[];
  vmcp_ids: string[];
  scoped_rows: number;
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
  status: VirtualKeyStatus;
  expiry_preset: ExpiryPreset | null;
  created_by_email: string | null;
  rotation_count: number;
  rotated_from_id: string | null;
  grants_summary: GrantSummary;
}

/** `POST /api/virtual-keys` response: the view plus the one-time token. */
export interface CreatedKey extends VirtualKeyView {
  token: string;
}

/** `POST /api/virtual-keys/:id/rotate` response: same token-bearing shape. */
export type RotateKeyResponse = CreatedKey;

/** Create-key body; `expires_at` omitted when the admin leaves it blank. */
export interface CreateKeyInput {
  name: string;
  expires_at?: string;
}

/** Create body sent by the new dialog (contracts §17). */
export interface CreateKeyWithGrantsInput {
  name: string;
  expiry_preset: ExpiryPreset;
  grants: GrantInput[];
}

/** Partial edit body (contracts §20): absent fields keep stored values. */
export interface UpdateKeyInput {
  name?: string;
  expiry_preset?: ExpiryPreset;
  grants?: GrantInput[];
}

/** `GET /api/virtual-keys/:id` response (§18): view plus stored grant rows. */
export interface KeyDetailResponse {
  key: VirtualKeyView;
  grants: StoredGrant[];
}

/** Reach of one granted target in View grants (`tools.all` = pattern-less all). */
export interface KeyViewTools {
  all: boolean;
  include: string[];
  exclude: string[];
}

/** One granted target for View grants; stale rows keep nulls + disabled. */
export interface KeyViewTarget {
  id: string;
  name: string | null;
  slug: string | null;
  enabled: boolean;
  tools: KeyViewTools;
}

/** `GET /api/virtual-keys/:id/view` response (§19); never writes. */
export interface KeyViewResponse {
  key: VirtualKeyView;
  servers: KeyViewTarget[];
  vmcps: KeyViewTarget[];
}

/** Straye Expires label for one preset; `null` (legacy) keeps the stored date. */
export function expiryPresetLabel(preset: ExpiryPreset | null): string {
  switch (preset) {
    case "30d":
      return "30 days";
    case "90d":
      return "90 days";
    case "1y":
      return "1 year";
    case "never":
      return "Never";
    case null:
      return "Keep current expiry";
  }
}

/**
 * Mask shown in the table: `fmk_` + 12 bullets + the last 4 characters of
 * the UUID-derived `display_id` (never a token fragment, ADR-008).
 */
export function keyMask(displayId: string): string {
  const tail = displayId.slice(-4);
  return `fmk_${"•".repeat(12)}${tail}`;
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

/** Badge label for a key row; revoked wins over expired. */
export function keyStatusLabel(key: Pick<VirtualKeyView, "revoked_at" | "expires_at">): string {
  if (key.revoked_at !== null) return "Revoked";
  if (key.expires_at !== null && Date.parse(key.expires_at) < Date.now()) return "Expired";
  return "Active";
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
    // Scope attaches BEFORE the all-branch: a scoped `all` group must
    // re-emit its server_id, or saving silently widens it to a
    // target-wide grant (/ship Critical).
    if (group.targetKind === "server") {
      base.server_id = targetId;
    } else if (group.serverId !== null && group.serverId.trim().length > 0) {
      base.server_id = group.serverId.trim();
    }
    if (group.all) {
      inputs.push(base);
      continue;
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
export function useVmcps(options: { refetchInterval?: number | false } = {}) {
  return useQuery<VmcpView[]>({
    queryKey: VMCPS_QUERY_KEY,
    queryFn: () => api<VmcpView[]>("/api/virtual-mcp"),
    refetchInterval: options.refetchInterval ?? false,
  });
}

/**
 * Replace one row in a cached VMCP list with the returned view. Pure so
 * the toggle patch is testable; other rows keep their identity.
 */
export function patchVmcpRow(rows: VmcpView[], updated: VmcpView): VmcpView[] {
  return rows.map((row) => (row.id === updated.id ? updated : row));
}

/**
 * Read-only View dialog data (`GET /api/virtual-mcp/:id/view`): per
 * attached server included/excluded tool lists plus the VMCP header.
 * Disabled until a VMCP is selected.
 */
export function useVmcpView(id: string | null) {
  return useQuery<VmcpDetailView>({
    queryKey: ["virtual-mcp-view", id] as const,
    queryFn: () =>
      api<VmcpDetailView>(`/api/virtual-mcp/${encodeURIComponent(id ?? "")}/view`),
    enabled: id !== null,
  });
}

/**
 * Flip a VMCP's `enabled` flag with a partial PUT `{"enabled": b}`.
 * On success only the matching cached list row is replaced from the
 * response — no invalidation, no refetch, no reload. On failure the
 * cache is left untouched so the caller restores its own state.
 */
export function useToggleVmcp() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ id, enabled }: { id: string; enabled: boolean }) =>
      api<VmcpView>(`/api/virtual-mcp/${encodeURIComponent(id)}`, {
        method: "PUT",
        body: JSON.stringify({ enabled }),
      }),
    onSuccess: (updated) => {
      queryClient.setQueryData<VmcpView[]>(VMCPS_QUERY_KEY, (prev) =>
        prev === undefined ? prev : patchVmcpRow(prev, updated),
      );
    },
  });
}


/** VMCP-only tool preview (same matcher as the inbound MCP path). */
export function useVmcpPreview(id: string | null) {
  return useQuery<PreviewResponse>({
    queryKey: ["virtual-mcp-preview", id] as const,
    queryFn: () =>
      api<PreviewResponse>(`/api/virtual-mcp/${encodeURIComponent(id ?? "")}/preview-tools`),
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

/** Virtual key list (token-free views only); polls every 5 s per §16. */
export function useVirtualKeys(options: { refetchInterval?: number | false } = {}) {
  return useQuery<VirtualKeyView[]>({
    queryKey: VIRTUAL_KEYS_QUERY_KEY,
    queryFn: () => api<VirtualKeyView[]>("/api/virtual-keys"),
    refetchInterval: options.refetchInterval ?? 5000,
  });
}

/** Atomic create (§17): name, expiry preset and grants in one request. */
export function useCreateKey() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: CreateKeyWithGrantsInput) =>
      api<CreatedKey>("/api/virtual-keys", {
        method: "POST",
        body: JSON.stringify(input),
      }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: VIRTUAL_KEYS_QUERY_KEY });
    },
  });
}

/** Key detail with stored grant rows (§18); seeds the Edit dialog. */
export function useKeyDetail(id: string | null) {
  return useQuery<KeyDetailResponse>({
    queryKey: ["virtual-key-detail", id] as const,
    queryFn: () =>
      api<KeyDetailResponse>(`/api/virtual-keys/${encodeURIComponent(id ?? "")}`),
    enabled: id !== null,
  });
}

/** Read-only View grants data (§19). */
export function useKeyView(id: string | null) {
  return useQuery<KeyViewResponse>({
    queryKey: ["virtual-key-view", id] as const,
    queryFn: () =>
      api<KeyViewResponse>(`/api/virtual-keys/${encodeURIComponent(id ?? "")}/view`),
    enabled: id !== null,
  });
}

/** Atomic edit (§20): optional name, preset and full grant replacement. */
export function useUpdateKey() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ id, input }: { id: string; input: UpdateKeyInput }) =>
      api<VirtualKeyView>(`/api/virtual-keys/${encodeURIComponent(id)}`, {
        method: "PUT",
        body: JSON.stringify(input),
      }),
    onSuccess: (_data, variables) => {
      void queryClient.invalidateQueries({ queryKey: VIRTUAL_KEYS_QUERY_KEY });
      void queryClient.invalidateQueries({
        queryKey: ["virtual-key-detail", variables.id],
      });
    },
  });
}

/** Rotate (§21): mints a replacement and revokes the old key at once. */
export function useRotateKey() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) =>
      api<RotateKeyResponse>(`/api/virtual-keys/${encodeURIComponent(id)}/rotate`, {
        method: "POST",
      }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: VIRTUAL_KEYS_QUERY_KEY });
    },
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
