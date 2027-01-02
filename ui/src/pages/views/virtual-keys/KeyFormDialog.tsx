import { useState, type ReactNode } from "react";
import type {
  AccountOption,
  ExpiryPreset,
  GrantInput,
  StoredGrant,
  VirtualKeyView,
} from "../../../api/virtual";
import { expiryPresetLabel, toGrantInput } from "../../../api/virtual";
import type { AuthMode, Transport } from "../../../api/servers";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { DialogShell } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { ServerIcon } from "../servers/ServerIcon";
import { authLabel, transportLabel } from "../servers/display";
import { cn } from "@/lib/utils";

/**
 * Create/Edit dialog (`design-project/docs/design/specs/virtual-keys.md`
 * → Create surface): 560px, Name (1–60), Expires select with exactly
 * `30 days`, `90 days`, `1 year`, `Never` (plus `Keep current expiry`
 * on a legacy key), two grant blocks (MCP servers, Virtual MCPs) with
 * tri-state Select all, counts and the live reach summary, and the
 * footer Cancel + Create key/Save changes. Name, preset and grants are
 * one payload (ADR-010): create emits `all` for ticked targets, edit
 * preserves the stored scoped rows of a kept target and emits `all`
 * only for newly ticked targets.
 */

/** What the dialog needs to know about one MCP server row. */
export interface KeyServerOption {
  id: string;
  slug: string;
  name: string;
  enabled: boolean;
  iconUrl: string | null;
  transport: Transport;
  authMode: AuthMode;
  /** Cached tool count; undefined when the server is not connected. */
  toolCount?: number;
  /** Accounts for a multi-account server; a single account stays implicit. */
  accounts?: AccountOption[];
}

/** What the dialog needs to know about one virtual MCP row. */
export interface KeyVmcpOption {
  id: string;
  slug: string;
  name: string;
  enabled: boolean;
  /** Tools the endpoint exposes (`VmcpView.tools_exposed`). */
  toolCount?: number;
}

/** `keep` is only offered on an edit of a legacy `expiry_preset: null` key. */
export type ExpiryChoice = ExpiryPreset | "keep";

/** Selected account and its raw per-account include/exclude tool patterns. */
export interface KeyAccountGrant {
  accountId: string;
  include: string;
  exclude: string;
}

export interface KeyFormValues {
  name: string;
  expiry: ExpiryChoice;
  serverIds: string[];
  vmcpIds: string[];
  /** Selected accounts and tool rules per multi-account server. */
  accountGrants?: Record<string, KeyAccountGrant[]>;
}

export type KeyFormPayload = {
  name: string;
  expiry_preset?: ExpiryPreset;
  grants: GrantInput[];
};

const NAME_MAX = 60;
const EMPTY_GRANTS_MESSAGE = "Grant at least one server or virtual MCP.";

function pushUnique(list: string[], value: string): void {
  if (value.length > 0 && !list.includes(value)) list.push(value);
}

/** Initial dialog state for a new key: conservative 30-day expiry. */
export function blankKeyForm(): KeyFormValues {
  return { name: "", expiry: "30d", serverIds: [], vmcpIds: [], accountGrants: {} };
}

/** Initial dialog state from `GET /api/virtual-keys/{id}` (detail). */
export function keyFormFromDetail(key: VirtualKeyView, grants: StoredGrant[]): KeyFormValues {
  const serverIds: string[] = [];
  const vmcpIds: string[] = [];
  const accountGrants: Record<string, KeyAccountGrant[]> = {};
  for (const grant of grants) {
    if ("Server" in grant.target) {
      const serverId = grant.target.Server;
      pushUnique(serverIds, serverId);
      const accountId = grant.account_id;
      if (accountId === undefined || accountId.length === 0) continue;
      const list = accountGrants[serverId] ?? [];
      let entry = list.find((item) => item.accountId === accountId);
      if (entry === undefined) {
        entry = { accountId, include: "", exclude: "" };
        list.push(entry);
      }
      if (grant.tool_pattern !== null && grant.mode !== "all") {
        const field: "include" | "exclude" = grant.mode === "exclude" ? "exclude" : "include";
        const current = entry[field];
        const patterns = current.length > 0 ? current.split(/,\s*/) : [];
        if (!patterns.includes(grant.tool_pattern)) patterns.push(grant.tool_pattern);
        entry[field] = patterns.join(", ");
      }
      accountGrants[serverId] = list;
    } else {
      pushUnique(vmcpIds, grant.target.Vmcp);
    }
  }
  return {
    name: key.name,
    expiry: key.expiry_preset ?? "keep",
    serverIds,
    vmcpIds,
    accountGrants,
  };
}

/**
 * Stored grant row → wire input, unchanged: a pattern-less `all` row
 * omits `tool_pattern`, a scoped row keeps `server_id` and its pattern.
 */
function storedGrantToInput(
  grant: StoredGrant,
  options: { omitAccountId?: boolean } = {},
): GrantInput {
  const input: GrantInput = {
    target_kind: "Server" in grant.target ? "server" : "vmcp",
    target_id: "Server" in grant.target ? grant.target.Server : grant.target.Vmcp,
    mode: grant.mode,
  };
  if (grant.server_id !== undefined && grant.server_id.length > 0) {
    input.server_id = grant.server_id;
  }
  if (
    options.omitAccountId !== true &&
    grant.account_id !== undefined &&
    grant.account_id.length > 0
  ) {
    input.account_id = grant.account_id;
  }
  if (grant.tool_pattern !== null) input.tool_pattern = grant.tool_pattern;
  return input;
}

/** Split comma/whitespace-separated tool patterns, keeping first-seen order. */
function splitPatterns(text: string): string[] {
  const out: string[] = [];
  for (const part of text.split(/[,\s]+/)) {
    const pattern = part.trim();
    if (pattern.length > 0 && !out.includes(pattern)) out.push(pattern);
  }
  return out;
}

/**
 * Dialog state → one POST/PUT payload. Create mode writes `all` for
 * every ticked target. Edit mode keeps every stored row of a still
 * checked target (stale targets are not in the checkboxes, so their rows
 * drop) and writes `all` for newly ticked targets.
 */
export function keyFormToPayload(
  values: KeyFormValues,
  mode: "create" | "edit",
  storedGrants: StoredGrant[] = [],
  servers: KeyServerOption[] = [],
): KeyFormPayload {
  const grants: GrantInput[] = [];
  const preserve = mode === "edit" ? storedGrants : [];
  const serverById = new Map(servers.map((server) => [server.id, server]));
  for (const id of values.serverIds) {
    const accounts = serverById.get(id)?.accounts ?? [];
    if (accounts.length > 1) {
      const rules = values.accountGrants?.[id] ?? [];
      for (const account of accounts) {
        const rule = rules.find((item) => item.accountId === account.id);
        if (rule === undefined) continue;
        const include = splitPatterns(rule.include);
        const exclude = splitPatterns(rule.exclude);
        if (include.length === 0 && exclude.length === 0) {
          grants.push(
            toGrantInput({
              targetKind: "server",
              targetId: id,
              accountId: account.id,
              serverId: id,
              mode: "all",
            }),
          );
          continue;
        }
        for (const pattern of include) {
          grants.push(
            toGrantInput({
              targetKind: "server",
              targetId: id,
              accountId: account.id,
              serverId: id,
              toolPattern: pattern,
              mode: "include",
            }),
          );
        }
        for (const pattern of exclude) {
          grants.push(
            toGrantInput({
              targetKind: "server",
              targetId: id,
              accountId: account.id,
              serverId: id,
              toolPattern: pattern,
              mode: "exclude",
            }),
          );
        }
      }
      continue;
    }
    const kept = preserve.filter((grant) => "Server" in grant.target && grant.target.Server === id);
    if (kept.length > 0) {
      grants.push(...kept.map((grant) => storedGrantToInput(grant, { omitAccountId: true })));
    } else {
      grants.push(toGrantInput({ targetKind: "server", targetId: id, serverId: id, mode: "all" }));
    }
  }
  for (const id of values.vmcpIds) {
    const kept = preserve.filter((grant) => "Vmcp" in grant.target && grant.target.Vmcp === id);
    if (kept.length > 0) {
      grants.push(...kept.map((grant) => storedGrantToInput(grant)));
    } else {
      grants.push(toGrantInput({ targetKind: "vmcp", targetId: id, mode: "all" }));
    }
  }
  const payload: KeyFormPayload = { name: values.name.trim(), grants };
  if (values.expiry !== "keep") payload.expiry_preset = values.expiry;
  return payload;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** `12 Dec 2026` in UTC, matching the table's date + year format. */
export function formatKeyDay(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return `${date.getUTCDate()} ${MONTHS[date.getUTCMonth()]} ${date.getUTCFullYear()}`;
}

function toolCountText(count: number | undefined): string {
  if (count === undefined) return "";
  return `${count} ${count === 1 ? "tool" : "tools"}`;
}

function GrantRow({
  kind,
  id,
  name,
  meta,
  tools,
  checked,
  disabled,
  mark,
  onToggle,
}: {
  kind: "server" | "vmcp";
  id: string;
  name: string;
  meta: string;
  tools: string;
  checked: boolean;
  disabled: boolean;
  mark?: ReactNode;
  onToggle: (checked: boolean) => void;
}) {
  return (
    <label
      className={cn(
        "flex min-h-11 cursor-pointer items-center gap-2.5 rounded-[9px] border border-white/[0.08] bg-white/[0.02] px-2.5 py-[7px] transition-colors hover:bg-white/[0.03]",
        disabled && "pointer-events-none opacity-50",
      )}
    >
      <Checkbox
        aria-label={`Grant ${name}`}
        data-testid={`key-form-grant-${kind}-${id}`}
        checked={checked}
        disabled={disabled}
        onCheckedChange={(value) => onToggle(value === true)}
      />
      {mark}
      <span className="min-w-0 flex-1">
        <span className="block truncate text-[13px]/[18px] font-medium text-ink" title={name}>
          {name}
        </span>
        <span
          className="block truncate text-[11px]/[16px] text-faint"
          data-testid={`key-form-meta-${kind}-${id}`}
        >
          {meta}
        </span>
      </span>
      {tools.length > 0 ? (
        <span className="shrink-0 text-[11px]/[16px] text-muted">{tools}</span>
      ) : null}
    </label>
  );
}

function AccountGrantList({
  serverId,
  serverName,
  accounts,
  rules,
  pending,
  onToggle,
  onSelectAll,
  onRuleChange,
}: {
  serverId: string;
  serverName: string;
  accounts: AccountOption[];
  rules: KeyAccountGrant[];
  pending: boolean;
  onToggle: (accountId: string, checked: boolean) => void;
  onSelectAll: (on: boolean) => void;
  onRuleChange: (accountId: string, field: "include" | "exclude", value: string) => void;
}) {
  const selected = accounts.filter((account) =>
    rules.some((rule) => rule.accountId === account.id),
  );
  const allSelected = selected.length === accounts.length;
  return (
    <div
      data-testid={`key-form-accounts-${serverId}`}
      className="ml-[26px] flex flex-col gap-1.5 rounded-[9px] border border-white/[0.06] bg-white/[0.015] p-2"
    >
      <div className="flex items-center justify-between gap-2 px-1">
        <span
          className="text-[11px]/[16px] text-faint"
          data-testid={`key-form-accounts-count-${serverId}`}
        >
          {selected.length} of {accounts.length} accounts
        </span>
        <button
          type="button"
          data-testid={`key-form-accounts-select-all-${serverId}`}
          disabled={pending}
          onClick={() => onSelectAll(!allSelected)}
          className="text-[11px]/[16px] font-medium text-muted hover:text-ink disabled:opacity-50"
        >
          {allSelected ? "Clear" : "Select all"}
        </button>
      </div>
      <ul className="flex flex-col gap-1.5" role="list" aria-label={`${serverName} accounts`}>
        {accounts.map((account) => {
          const rule = rules.find((item) => item.accountId === account.id);
          const checked = rule !== undefined;
          return (
            <li
              key={account.id}
              data-testid={`key-form-account-row-${account.id}`}
              className="rounded-[8px] border border-white/[0.08] bg-white/[0.03] p-2"
            >
              <div className="flex items-start gap-2">
                <Checkbox
                  aria-label={`Grant ${account.name}`}
                  data-testid={`key-form-account-${serverId}-${account.id}`}
                  checked={checked}
                  disabled={pending}
                  onCheckedChange={(value) => onToggle(account.id, value === true)}
                />
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span
                      className="truncate text-[12px]/[16px] font-semibold text-ink"
                      title={account.name}
                    >
                      {account.name}
                    </span>
                    {account.is_primary ? (
                      <span className="rounded-[4px] border border-white/14 px-1 py-px text-[9px]/[12px] font-semibold uppercase tracking-[0.06em] text-muted">
                        Primary
                      </span>
                    ) : null}
                    <span className="font-mono text-[10px]/[14px] text-faint">
                      {account.handle}
                    </span>
                    {!account.enabled ? (
                      <span className="text-[10px]/[14px] text-faint">· disabled</span>
                    ) : null}
                  </div>
                  {checked && rule !== undefined ? (
                    <div className="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-2">
                      <label className="flex flex-col gap-1">
                        <span className="text-[10px]/[14px] font-medium uppercase tracking-[0.06em] text-faint">
                          Include tools
                        </span>
                        <input
                          data-testid={`key-form-account-include-${account.id}`}
                          value={rule.include}
                          disabled={pending}
                          placeholder="list_designs, export_design"
                          onChange={(e) => onRuleChange(account.id, "include", e.target.value)}
                          className="h-8 w-full rounded-md border border-line bg-elevated px-2 font-mono text-[11px] text-ink outline-none placeholder:text-faint focus-visible:ring-2 focus-visible:ring-ring/40 disabled:opacity-50"
                        />
                      </label>
                      <label className="flex flex-col gap-1">
                        <span className="text-[10px]/[14px] font-medium uppercase tracking-[0.06em] text-faint">
                          Exclude tools
                        </span>
                        <input
                          data-testid={`key-form-account-exclude-${account.id}`}
                          value={rule.exclude}
                          disabled={pending}
                          placeholder="get_design"
                          onChange={(e) => onRuleChange(account.id, "exclude", e.target.value)}
                          className="h-8 w-full rounded-md border border-line bg-elevated px-2 font-mono text-[11px] text-ink outline-none placeholder:text-faint focus-visible:ring-2 focus-visible:ring-ring/40 disabled:opacity-50"
                        />
                      </label>
                      <p className="text-[10px]/[14px] text-faint sm:col-span-2">
                        Leave both blank to grant all tools of this account.
                      </p>
                    </div>
                  ) : null}
                </div>
              </div>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

export function KeyFormDialog({
  mode,
  initial,
  servers,
  vmcps,
  storedGrants = [],
  currentExpiresAt = null,
  pending,
  error,
  conflict = null,
  onSubmit,
  onClose,
}: {
  mode: "create" | "edit";
  initial: KeyFormValues;
  servers: KeyServerOption[];
  vmcps: KeyVmcpOption[];
  /** Stored rows for edit mode; preserved for kept targets. */
  storedGrants?: StoredGrant[];
  /** Legacy key's absolute expiry, shown in `Keep current expiry (<date>)`. */
  currentExpiresAt?: string | null;
  pending: boolean;
  error: string | null;
  /** Offered when a save hits `409 key_not_active`: Rotate or start a new key. */
  conflict?: { onRotate: () => void; onCreate: () => void } | null;
  onSubmit: (payload: KeyFormPayload) => void;
  onClose: () => void;
}) {
  const [values, setValues] = useState<KeyFormValues>(initial);
  const [nameError, setNameError] = useState<string | null>(null);
  const [grantsError, setGrantsError] = useState<string | null>(null);

  const expiryOptions: { value: ExpiryChoice; label: string }[] = [
    { value: "30d", label: expiryPresetLabel("30d") },
    { value: "90d", label: expiryPresetLabel("90d") },
    { value: "1y", label: expiryPresetLabel("1y") },
    { value: "never", label: expiryPresetLabel("never") },
  ];
  if (initial.expiry === "keep") {
    const current =
      currentExpiresAt !== null ? formatKeyDay(currentExpiresAt) : "after the current date";
    expiryOptions.unshift({ value: "keep", label: `Keep current expiry (${current})` });
  }

  function setSelected(kind: "server" | "vmcp", next: string[]): void {
    setGrantsError(null);
    setValues((prev) =>
      kind === "server" ? { ...prev, serverIds: next } : { ...prev, vmcpIds: next },
    );
  }

  function toggleId(id: string, checked: boolean): void {
    setGrantsError(null);
    setValues((prev) => {
      const serverIds = checked
        ? [...prev.serverIds.filter((item) => item !== id), id]
        : prev.serverIds.filter((item) => item !== id);
      const accountGrants = { ...(prev.accountGrants ?? {}) };
      if (!checked) delete accountGrants[id];
      return { ...prev, serverIds, accountGrants };
    });
  }

  function toggleVmcpId(id: string, checked: boolean): void {
    setSelected(
      "vmcp",
      checked
        ? [...values.vmcpIds.filter((item) => item !== id), id]
        : values.vmcpIds.filter((item) => item !== id),
    );
  }

  function setAll(kind: "server" | "vmcp", on: boolean): void {
    const ids = kind === "server" ? servers.map((row) => row.id) : vmcps.map((row) => row.id);
    setGrantsError(null);
    setValues((prev) => {
      if (kind === "server") {
        return {
          ...prev,
          serverIds: on ? ids : [],
          accountGrants: on ? (prev.accountGrants ?? {}) : {},
        };
      }
      return { ...prev, vmcpIds: on ? ids : [] };
    });
  }

  function toggleAccount(serverId: string, accountId: string, checked: boolean): void {
    setGrantsError(null);
    setValues((prev) => {
      const current = prev.accountGrants?.[serverId] ?? [];
      const next = checked
        ? current.some((item) => item.accountId === accountId)
          ? current
          : [...current, { accountId, include: "", exclude: "" }]
        : current.filter((item) => item.accountId !== accountId);
      return {
        ...prev,
        accountGrants: { ...(prev.accountGrants ?? {}), [serverId]: next },
      };
    });
  }

  function toggleAllAccounts(serverId: string, accounts: AccountOption[], on: boolean): void {
    setGrantsError(null);
    setValues((prev) => {
      const current = prev.accountGrants?.[serverId] ?? [];
      const next = on
        ? accounts.map(
            (account) =>
              current.find((item) => item.accountId === account.id) ?? {
                accountId: account.id,
                include: "",
                exclude: "",
              },
          )
        : [];
      return {
        ...prev,
        accountGrants: { ...(prev.accountGrants ?? {}), [serverId]: next },
      };
    });
  }

  function setAccountRule(
    serverId: string,
    accountId: string,
    field: "include" | "exclude",
    value: string,
  ): void {
    setValues((prev) => {
      const current = prev.accountGrants?.[serverId] ?? [];
      const existing = current.find((item) => item.accountId === accountId);
      const next =
        existing === undefined
          ? [
              ...current,
              {
                accountId,
                include: field === "include" ? value : "",
                exclude: field === "exclude" ? value : "",
              },
            ]
          : current.map((item) =>
              item.accountId === accountId
                ? field === "include"
                  ? { ...item, include: value }
                  : { ...item, exclude: value }
                : item,
            );
      return {
        ...prev,
        accountGrants: { ...(prev.accountGrants ?? {}), [serverId]: next },
      };
    });
  }

  function block(kind: "server" | "vmcp") {
    // One row shape per kind: servers carry transport/auth and a brand
    // tile; virtual MCPs carry their `/mcp/<slug>` endpoint (constraints:
    // Straye's `/virtual/<slug>` is an overridden deviation, ADR-005).
    const rows: {
      id: string;
      name: string;
      meta: string;
      tools: string;
      mark: ReactNode;
      accounts?: AccountOption[];
      onToggle: (checked: boolean) => void;
    }[] =
      kind === "server"
        ? servers.map((row) => ({
            id: row.id,
            name: row.name,
            meta: `${transportLabel(row.transport)} · ${authLabel(row.authMode)}${row.enabled ? "" : " · disabled"}`,
            tools: toolCountText(row.toolCount),
            accounts: row.accounts ?? [],
            mark: (
              <ServerIcon
                name={row.name}
                slug={row.slug}
                iconUrl={row.iconUrl}
                size={22}
                testId={`key-form-server-tile-${row.id}`}
              />
            ),
            onToggle: (checked) => toggleId(row.id, checked),
          }))
        : vmcps.map((row) => ({
            id: row.id,
            name: row.name,
            meta: `/mcp/${row.slug}${row.enabled ? "" : " · disabled"}`,
            tools: toolCountText(row.toolCount),
            mark: null,
            onToggle: (checked) => toggleVmcpId(row.id, checked),
          }));
    const selectedCount =
      kind === "server" ? values.serverIds.length : values.vmcpIds.length;
    const selectedIds = new Set(kind === "server" ? values.serverIds : values.vmcpIds);
    const accountGrants = values.accountGrants ?? {};
    const allSelected = rows.length > 0 && selectedCount === rows.length;
    const someSelected = selectedCount > 0 && !allSelected;
    const title = kind === "server" ? "MCP servers" : "Virtual MCPs";
    const selectAllLabel = kind === "server" ? "Select all MCP servers" : "Select all virtual MCPs";
    return (
      <div
        role="group"
        aria-label={title}
        data-testid={`key-form-block-${kind}`}
        className="flex flex-col gap-1.5 rounded-[10px] border border-white/[0.06] bg-white/[0.015] p-2.5"
      >
        <div className="flex items-center gap-2 px-1">
          <span className="text-xs/[16px] font-semibold text-ink">{title}</span>
          <span
            className="text-[11px]/[16px] text-faint"
            data-testid={`key-form-${kind}-count`}
          >
            {selectedCount} of {rows.length} selected
          </span>
          <label className="ml-auto flex cursor-pointer items-center gap-1.5 text-[11px]/[16px] text-muted">
            <Checkbox
              aria-label={selectAllLabel}
              data-testid={`key-form-select-all-${kind}`}
              checked={allSelected ? true : someSelected ? "indeterminate" : false}
              disabled={pending || rows.length === 0}
              onCheckedChange={(checked) => setAll(kind, checked === true)}
            />
            Select all
          </label>
        </div>
        {rows.length === 0 ? (
          <p className="px-1 py-1 text-[11px]/[16px] text-faint">
            {kind === "server" ? "No MCP servers yet." : "No virtual MCPs yet."}
          </p>
        ) : (
          <ul className="flex flex-col gap-1.5" role="list">
            {rows.map((row) => {
              const checked = selectedIds.has(row.id);
              const accounts = row.accounts ?? [];
              return (
                <li key={row.id} className="flex flex-col gap-1.5">
                  <GrantRow
                    kind={kind}
                    id={row.id}
                    name={row.name}
                    meta={row.meta}
                    tools={row.tools}
                    checked={checked}
                    disabled={pending}
                    onToggle={row.onToggle}
                    mark={row.mark}
                  />
                  {kind === "server" && checked && accounts.length > 1 ? (
                    <AccountGrantList
                      serverId={row.id}
                      serverName={row.name}
                      accounts={accounts}
                      rules={accountGrants[row.id] ?? []}
                      pending={pending}
                      onToggle={(accountId, on) => toggleAccount(row.id, accountId, on)}
                      onSelectAll={(on) => toggleAllAccounts(row.id, accounts, on)}
                      onRuleChange={(accountId, field, value) =>
                        setAccountRule(row.id, accountId, field, value)
                      }
                    />
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    );
  }

  const directTools = servers
    .filter((row) => values.serverIds.includes(row.id))
    .reduce((sum, row) => sum + (row.toolCount ?? 0), 0);
  const endpointTools = vmcps
    .filter((row) => values.vmcpIds.includes(row.id))
    .reduce((sum, row) => sum + (row.toolCount ?? 0), 0);
  const hasServers = values.serverIds.length > 0;
  const hasVmcps = values.vmcpIds.length > 0;
  const missingAccountServers = servers.filter(
    (row) =>
      values.serverIds.includes(row.id) &&
      (row.accounts?.length ?? 0) > 1 &&
      ((values.accountGrants ?? {})[row.id] ?? []).length === 0,
  );
  let summary: string | null = null;
  if (hasServers && hasVmcps) {
    summary = `A server and a virtual MCP that exposes it are both granted: this key reaches ${endpointTools} tools through the endpoint, or ${directTools} directly.`;
  } else if (hasServers) {
    summary = `This key reaches ${directTools} tools directly.`;
  } else if (hasVmcps) {
    summary = `This key reaches ${endpointTools} tools through virtual MCP endpoints.`;
  }

  function submit(): void {
    const name = values.name.trim();
    if (name.length === 0) {
      setNameError("Name is required.");
      return;
    }
    if (name.length > NAME_MAX) {
      setNameError(`Name must be ${NAME_MAX} characters or fewer.`);
      return;
    }
    if (missingAccountServers.length > 0) {
      setGrantsError(
        `Select at least one account for ${missingAccountServers.map((row) => row.name).join(", ")}.`,
      );
      return;
    }
    if (values.serverIds.length === 0 && values.vmcpIds.length === 0) {
      setGrantsError(EMPTY_GRANTS_MESSAGE);
      return;
    }
    onSubmit(keyFormToPayload(values, mode, storedGrants, servers));
  }

  const title = mode === "create" ? "Create virtual key" : "Edit virtual key";
  const subtitle =
    mode === "create"
      ? "Name the key, choose how long it lives, then grant accounts and tools per account."
      : "Saves the name, expiry and grants together.";

  return (
    <DialogShell
      title={title}
      subtitle={
        <p className="-mt-0.5 text-[13px]/[18px] text-muted" data-testid="key-form-subtitle">
          {subtitle}
        </p>
      }
      testId="key-form-modal"
      onClose={onClose}
      titleClassName="leading-[24px] tracking-[-0.2px]"
      panelClassName="flex max-h-[calc(100dvh-32px)] w-full max-w-[560px] flex-col gap-0 overflow-hidden rounded-2xl border-white/10 bg-elevated p-0"
      headerClassName="shrink-0 px-6 pt-[22px] pb-4"
      dismissOnOutsideClick={false}
    >
      <form
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
        className="flex min-h-0 flex-1 flex-col"
        data-testid="key-form"
      >
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-6 pb-4">
          {error !== null && (
            <Alert variant="destructive" role="alert" data-testid="key-form-error">
              {error}
            </Alert>
          )}

          {error !== null && conflict !== null ? (
            <div className="flex flex-wrap items-center gap-2" data-testid="key-form-conflict-actions">
              <Button
                type="button"
                variant="outline"
                data-testid="key-form-conflict-rotate"
                disabled={pending}
                onClick={conflict.onRotate}
                className="text-[12px]/[16px] font-medium"
              >
                Rotate {values.name.trim().length > 0 ? values.name.trim() : "this"} key
              </Button>
              <Button
                type="button"
                variant="outline"
                data-testid="key-form-conflict-create"
                disabled={pending}
                onClick={conflict.onCreate}
                className="text-[12px]/[16px] font-medium"
              >
                Create a new key
              </Button>
            </div>
          ) : null}

          <div className="flex flex-col gap-1.5">
            <Label
              htmlFor="key-form-name"
              className="text-[13px]/[18px] font-medium text-label"
            >
              Name
            </Label>
            <input
              id="key-form-name"
              data-testid="key-form-name"
              value={values.name}
              autoFocus
              maxLength={NAME_MAX}
              placeholder="Design ops"
              aria-invalid={nameError !== null || undefined}
              onChange={(e) => {
                setNameError(null);
                setValues((prev) => ({ ...prev, name: e.target.value }));
              }}
              className="h-10 w-full rounded-lg border border-line bg-glass px-3 text-[13px] text-ink outline-none placeholder:text-faint focus-visible:ring-2 focus-visible:ring-ring/40"
            />
            {nameError !== null ? (
              <p className="text-[11px]/[16px] text-destructive" role="alert" data-testid="key-form-name-error">
                {nameError}
              </p>
            ) : (
              <p className="text-[11px]/[16px] text-faint">how you will recognise this key</p>
            )}
          </div>

          <div className="flex flex-col gap-1.5">
            <Label
              htmlFor="key-form-expires"
              className="text-[13px]/[18px] font-medium text-label"
            >
              Expires
            </Label>
            <Select
              value={values.expiry}
              disabled={pending}
              onValueChange={(value) =>
                setValues((prev) => ({ ...prev, expiry: value as ExpiryChoice }))
              }
            >
              <SelectTrigger id="key-form-expires" data-testid="key-form-expires">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {expiryOptions.map((option) => (
                  <SelectItem
                    key={option.value}
                    value={option.value}
                    data-testid={`key-form-expires-${option.value}`}
                  >
                    {option.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <p className="text-[11px]/[16px] text-faint">
              a key with no expiry stays live until revoked
            </p>
          </div>

          <div className="flex flex-col gap-2">
            <div className="flex flex-col gap-1">
              <span className="text-[13px]/[18px] font-medium text-label">Grants</span>
              <p className="text-[11px]/[16px] text-faint">
                account checklist per server, then per-account tool rules
              </p>
            </div>
            {block("server")}
            {block("vmcp")}
            {missingAccountServers.length > 0 ? (
              <p
                className="text-[11px]/[16px] text-destructive"
                role="status"
                data-testid="key-form-accounts-error"
              >
                Select at least one account for{" "}
                {missingAccountServers.map((row) => row.name).join(", ")}.
              </p>
            ) : null}
            {grantsError !== null ? (
              <p
                className="text-[11px]/[16px] text-destructive"
                role="alert"
                data-testid="key-form-grants-error"
              >
                {grantsError}
              </p>
            ) : null}
            {summary !== null ? (
              <p
                className="text-[11px]/[16px] text-faint"
                aria-live="polite"
                data-testid="key-form-summary"
              >
                {summary}
              </p>
            ) : null}
          </div>
        </div>

        <div className="flex shrink-0 items-center justify-end gap-2 border-t border-white/[0.08] px-6 py-3.5">
          <Button
            type="button"
            variant="ghost"
            data-testid="key-form-cancel"
            onClick={onClose}
            disabled={pending}
            className="text-[12px]/[16px] font-medium"
          >
            Cancel
          </Button>
          <Button
            type="submit"
            data-testid="key-form-submit"
            disabled={pending || missingAccountServers.length > 0}
            className="text-[12px]/[16px] font-semibold"
          >
            {mode === "create" ? "Create key" : "Save changes"}
          </Button>
        </div>
      </form>
    </DialogShell>
  );
}

