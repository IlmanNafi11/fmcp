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
  tool_pattern?: string;
  mode: GrantMode;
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
