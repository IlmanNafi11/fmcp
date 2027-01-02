import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "./client.ts";
import type { AccountSummary } from "./servers.ts";

/**
 * Typed client for `/api/virtual-mcp` + `/api/virtual-keys` (plan 04 Task 3).
 *
 * Wire shapes mirror the Rust handlers exactly:
 * - VMCP view: flattened `Vmcp` fields plus `tools: VmcpToolRule[]`
 *   (`{ server_id, tool_pattern, mode: "include"|"exclude" }`).
 * - Key view: `VirtualKeyView` — never carries the plaintext token.
 *   The create/rotate response (`CreatedKey`) flattens the view and adds
 *   `token`, the only place the token ever appears.
 * - Key write bodies carry `{ name, expiry_preset, grants }` (contracts
 *   §17/§20); stored grants come back in store shape (`{ target: { Server|Vmcp: id }, ... }`)
 *   from `GET /api/virtual-keys/:id` (§18).
 * - Preview: `GET /api/virtual-mcp/:id/preview-tools` →
 *   `{ tools: [...], stale_by_server: { server_id: bool } }`; the map
 *   covers member servers that contribute zero rows (no snapshot), whose
 *   staleness no per-tool flag could carry. Resolved server-side through
 *   the same matcher the inbound MCP path uses.
 *
 * Pure mapping helpers (`toVmcpInput`, `isExactToolName`, and the
 * VMCP rule group mappers) are exported for unit tests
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
  account_id?: string;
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
  account_count: number;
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
  account_id: string;
  account_name: string;
  account_handle: string;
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

/** Secret-free account row shown by grant/rule pickers (mirrors `ServerView.accounts`). */
export type AccountOption = AccountSummary;

/** Minimal server shape a VMCP rules editor needs (id + display label). */
export interface VmcpServerOption {
  id: string;
  slug: string;
  name: string;
  /** Tools known from the server list status; undefined when not connected. */
  toolCount?: number;
  /** Accounts available for per-account rules, in server order. */
  accounts?: AccountOption[];
  /** VMCP options only: member server ids from the VMCP's rules. */
  memberServerIds?: string[];
}

/** `PUT /api/virtual-mcp/:id/tools` body element; `account_id` preferred, legacy `server_id` resolves the primary. */
export interface VmcpToolInput {
  account_id?: string;
  server_id?: string;
  tool_pattern: string;
  mode: VmcpRuleMode;
}

/** Server-computed key status (contracts §16); never recomputed in the UI. */
export type VirtualKeyStatus = "active" | "expired" | "revoked";

/** The four Straye Expires choices; `null` on a legacy custom-expiry key. */
export type ExpiryPreset = "30d" | "90d" | "1y" | "never";

/** Distinct granted targets plus the count of scoped grant rows. */
export interface GrantSummary {
  server_ids: string[];
  vmcp_ids: string[];
  account_ids: string[];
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

/** Create body sent by the Key Create dialog (contracts §17). */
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

/** One granted target+account for View grants; stale rows keep nulls + disabled. */
export interface KeyViewTarget {
  id: string;
  name: string | null;
  slug: string | null;
  enabled: boolean;
  account_id: string | null;
  account_name: string | null;
  account_handle: string | null;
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

/** One grant in a key create (§17) or edit (§20) body. */
export interface GrantInput {
  target_kind: GrantTargetKind;
  target_id: string;
  /**
   * Granted account (Q5). Required for a multi-account server/VMCP member;
   * omitted when the single-account server resolves its primary implicitly.
   */
  account_id?: string;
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
 * One stored grant as read back by `GET /api/virtual-keys/:id` (§18).
 * Mirrors the store's `Grant` wire shape exactly: `target` is
 * externally tagged, `server_id` is absent for unscoped legacy rows,
 * and `tool_pattern` is `null` for pattern-less (`all`) grants.
 */
export interface StoredGrant {
  target: { Server: string } | { Vmcp: string };
  server_id?: string;
  account_id?: string;
  tool_pattern: string | null;
  mode: GrantMode;
}

/**
 * Build one grant entry: trim ids/pattern and omit blank optional fields so
 * a single-account server keeps its implicit primary grant untouched.
 */
export function toGrantInput(input: {
  targetKind: GrantTargetKind;
  targetId: string;
  accountId?: string | null;
  serverId?: string | null;
  toolPattern?: string | null;
  mode: GrantMode;
}): GrantInput {
  const grant: GrantInput = {
    target_kind: input.targetKind,
    target_id: input.targetId.trim(),
    mode: input.mode,
  };
  const accountId = input.accountId?.trim() ?? "";
  if (accountId.length > 0) grant.account_id = accountId;
  const serverId = input.serverId?.trim() ?? "";
  if (serverId.length > 0) grant.server_id = serverId;
  const toolPattern = input.toolPattern?.trim() ?? "";
  if (toolPattern.length > 0) grant.tool_pattern = toolPattern;
  return grant;
}

/**
 * Build one VMCP rule: `account_id` is included when present and omitted
 * when a single-account server relies on its implicit primary.
 */
export function toVmcpToolInput(input: {
  accountId?: string | null;
  serverId?: string | null;
  toolPattern: string;
  mode: VmcpRuleMode;
}): VmcpToolInput {
  const rule: VmcpToolInput = {
    tool_pattern: input.toolPattern.trim(),
    mode: input.mode,
  };
  const accountId = input.accountId?.trim() ?? "";
  if (accountId.length > 0) rule.account_id = accountId;
  const serverId = input.serverId?.trim() ?? "";
  if (serverId.length > 0) rule.server_id = serverId;
  return rule;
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
