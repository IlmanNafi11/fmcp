import { useMemo, useState, type ReactNode } from "react";
import { useQueries } from "@tanstack/react-query";
import { X } from "lucide-react";
import type { VmcpServerOption, VmcpToolInput, VmcpView } from "../../../api/virtual";
import { isExactToolName, toVmcpToolInput } from "../../../api/virtual";
import { serverToolsQuery, type ServerToolDef } from "../../../api/servers";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { ServerIcon } from "../servers/ServerIcon";
import { ToolGroup } from "./ToolGroup";
import { cn } from "@/lib/utils";

/**
 * Create/Update dialog (`docs/design/specs/virtual-mcp.md` → Create
 * dialog): 600px surface, Name + Slug on row 1 (slug derived from name
 * until edited, locked `/mcp/` prefix, resolved endpoint in a 10px mono
 * line), Description with a `<n> / 200` counter, attached account rows
 * (`role="list"`, remove disabled at one) + "Add another server", one
 * `ToolGroup` per attached account, the live `<exposed> of <total>
 * selected` summary, and a pinned footer with the Enable switch, Cancel
 * and the primary action.
 *
 * Selection model: an empty selection means every tool of that account, so
 * it submits `{ server_id, tool_pattern: "*", mode: "include" }` for a
 * single-account server or `{ account_id, tool_pattern: "*", mode:
 * "include" }` for an explicit account (spec → "nothing checked in a
 * group means every tool of that server is exposed"; building-blocks
 * direction rule). One submit sends the VMCP fields, `enabled` and the
 * full rule list in one POST/PUT.
 */

export interface AttachedServerState {
  serverId: string;
  /** Explicit account for a multi-account server; omitted for the implicit primary. */
  accountId?: string;
  /** Checked tool names; empty = every tool of this server. */
  selected: string[];
}

/** Stable key for one attached account group (server-only when implicit). */
export function attachedGroupKey(entry: AttachedServerState): string {
  return entry.accountId !== undefined && entry.accountId.length > 0
    ? `${entry.serverId}:${entry.accountId}`
    : entry.serverId;
}

interface AccountPickerOption {
  value: string;
  testId: string;
  label: string;
  serverId: string;
  accountId?: string;
}

/** One attached server's snapshot, as the dialog loads it. */
interface ServerToolsEntry {
  names: string[];
  tools: ServerToolDef[];
  loading: boolean;
  error: boolean;
}

export interface VmcpFormValues {
  slug: string;
  name: string;
  description: string;
  enabled: boolean;
  attached: AttachedServerState[];
}

/** Initial dialog state for a new VMCP: no servers attached yet. */
export function blankVmcpDialog(): VmcpFormValues {
  return { slug: "", name: "", description: "", enabled: true, attached: [] };
}

/**
 * Initial dialog state from a stored VMCP: exact includes prefill as
 * checked tools, an `include *` rule prefill as "every tool" (empty
 * selection), and one attached row per distinct server in rule order.
 */
export function dialogFromVmcp(
  vmcp: VmcpView,
  servers: VmcpServerOption[] = [],
): VmcpFormValues {
  const serverById = new Map(servers.map((server) => [server.id, server]));
  const byGroup = new Map<string, AttachedServerState>();
  for (const rule of vmcp.tools) {
    const serverId = rule.server_id.trim();
    if (serverId.length === 0) continue;
    const accounts = serverById.get(serverId)?.accounts ?? [];
    let accountId: string | undefined;
    if (accounts.length > 1) {
      const explicit = rule.account_id?.trim() ?? "";
      accountId =
        explicit.length > 0
          ? explicit
          : (accounts.find((account) => account.is_primary) ?? accounts[0])?.id;
    }
    const entryTemplate: AttachedServerState =
      accountId !== undefined && accountId.length > 0
        ? { serverId, accountId, selected: [] }
        : { serverId, selected: [] };
    const key = attachedGroupKey(entryTemplate);
    let entry = byGroup.get(key);
    if (entry === undefined) {
      entry = entryTemplate;
      byGroup.set(key, entry);
    }
    if (
      rule.mode === "include" &&
      rule.tool_pattern.trim() !== "*" &&
      isExactToolName(rule.tool_pattern)
    ) {
      const pattern = rule.tool_pattern.trim();
      if (!entry.selected.includes(pattern)) entry.selected.push(pattern);
    }
  }
  // A group whose only rule was `include *` has an empty selection,
  // which already means "every tool".
  return {
    slug: vmcp.slug,
    name: vmcp.name,
    description: vmcp.description ?? "",
    enabled: vmcp.enabled,
    attached: [...byGroup.values()],
  };
}

/**
 * Dialog state → PUT/POST body: one include rule per server, with a
 * single `*` when the group has nothing checked or every tool checked.
 * `knownTools` is the fetched snapshot per server so "all checked" can be
 * recognised; an unknown snapshot with a non-empty selection still sends
 * the exact names.
 */
export function dialogToVmcpPayload(
  values: VmcpFormValues,
  knownTools: Record<string, string[]>,
): {
  slug: string;
  name: string;
  description: string;
  enabled: boolean;
  tools: VmcpToolInput[];
} {
  const tools: VmcpToolInput[] = [];
  for (const attached of values.attached) {
    const names = knownTools[attached.serverId] ?? [];
    const allSelected =
      attached.selected.length === 0 ||
      (names.length > 0 && names.every((name) => attached.selected.includes(name)));
    const rule = (toolPattern: string): VmcpToolInput =>
      attached.accountId !== undefined && attached.accountId.length > 0
        ? toVmcpToolInput({
            accountId: attached.accountId,
            toolPattern,
            mode: "include",
          })
        : toVmcpToolInput({
            serverId: attached.serverId,
            toolPattern,
            mode: "include",
          });
    if (allSelected) {
      tools.push(rule("*"));
    } else {
      for (const name of attached.selected) {
        tools.push(rule(name));
      }
    }
  }
  return {
    slug: values.slug.trim(),
    name: values.name.trim(),
    description: values.description.trim(),
    enabled: values.enabled,
    tools,
  };
}

/** Name → slug, the same derivation the Servers form uses. */
export function vmcpSlugify(name: string): string {
  return name
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40);
}

const FIELD_ERROR_CLASS = "mt-1 text-[11px]/[16px] text-destructive";

function Field({
  label,
  hint,
  counter,
  error,
  children,
}: {
  label: string;
  hint?: ReactNode;
  counter?: ReactNode;
  error?: string;
  children: ReactNode;
}) {
  return (
    <div>
      <div className="flex items-baseline justify-between gap-2">
        <span className="text-[13px]/[18px] font-medium text-label">{label}</span>
        {counter}
      </div>
      <div className="mt-1">{children}</div>
      {error !== undefined ? (
        <p className={FIELD_ERROR_CLASS} role="alert">
          {error}
        </p>
      ) : hint !== undefined ? (
        <p className="mt-1 text-[11px]/[16px] text-faint">{hint}</p>
      ) : null}
    </div>
  );
}

/** One attached account row: 24px mark, server + account name, `<n> tools`, remove. */
function AttachedServerRow({
  server,
  accountId,
  accountName,
  accountHandle,
  count,
  disabled,
  canRemove,
  onRemove,
}: {
  server: VmcpServerOption;
  accountId?: string;
  accountName?: string;
  accountHandle?: string;
  /** Snapshot tool count; `undefined` while the snapshot loads. */
  count: number | undefined;
  disabled: boolean;
  canRemove: boolean;
  onRemove: () => void;
}) {
  const hasAccount = accountId !== undefined && accountId.length > 0;
  const groupId = hasAccount ? `${server.id}-${accountId}` : server.id;
  const accountLabel =
    accountName !== undefined && accountName.length > 0 ? accountName : accountId;
  const label =
    hasAccount && accountLabel !== undefined
      ? `${server.name} · ${accountLabel}`
      : server.name;
  const title =
    accountHandle !== undefined && accountHandle.length > 0
      ? `${label} (${accountHandle})`
      : label;
  return (
    <li
      className="flex h-10 items-center gap-2.5 rounded-lg border border-line bg-glass px-2.5"
      data-testid={`vmcp-attached-${groupId}`}
      title={title}
    >
      <ServerIcon name={server.name} slug={server.slug} size={24} />
      <span className="min-w-0 flex-1 truncate text-[13px] text-ink">
        {server.name}
        {hasAccount && accountLabel !== undefined ? (
          <span className="text-muted"> · {accountLabel}</span>
        ) : null}
      </span>
      <span className="shrink-0 font-mono text-[11px] text-faint">
        {count === undefined ? "… tools" : `${count} tools`}
      </span>
      <button
        type="button"
        aria-label={`Remove ${label}`}
        data-testid={`vmcp-attached-remove-${groupId}`}
        disabled={disabled || !canRemove}
        onClick={onRemove}
        className="inline-flex size-7 items-center justify-center rounded-md text-muted hover:bg-glass-strong hover:text-ink disabled:cursor-not-allowed disabled:opacity-40"
      >
        <X className="size-3.5" aria-hidden="true" />
      </button>
    </li>
  );
}

/** One attached account's ToolGroup, fed by the dialog's one snapshot. */
function AttachedServerGroup({
  server,
  accountId,
  accountName,
  entry,
  selected,
  disabled,
  onChange,
}: {
  server: VmcpServerOption;
  accountId?: string;
  accountName?: string;
  entry: ServerToolsEntry;
  selected: string[];
  disabled: boolean;
  onChange: (next: string[]) => void;
}) {
  return (
    <ToolGroup
      serverId={server.id}
      serverName={server.name}
      serverSlug={server.slug}
      accountId={accountId}
      accountName={accountName}
      tools={entry.tools}
      loading={entry.loading}
      error={entry.error}
      selected={selected}
      disabled={disabled}
      onChange={onChange}
    />
  );
}

export function VirtualMcpFormDialog({
  mode,
  initial,
  servers,
  endpointBase,
  pending,
  error,
  slugError,
  onSubmit,
  onClose,
}: {
  mode: "create" | "edit";
  initial: VmcpFormValues;
  servers: VmcpServerOption[];
  /** Deployment origin; the endpoint line renders `<endpointBase>/mcp/<slug>`. */
  endpointBase: string;
  pending: boolean;
  error: string | null;
  slugError: string | null;
  onSubmit: (values: VmcpFormValues, knownTools: Record<string, string[]>) => void;
  onClose: () => void;
}) {
  const [values, setValues] = useState<VmcpFormValues>(initial);
  const [slugTouched, setSlugTouched] = useState(mode === "edit");
  const [localError, setLocalError] = useState<string | null>(null);

  const serverById = useMemo(() => {
    const map = new Map<string, VmcpServerOption>();
    for (const server of servers) map.set(server.id, server);
    return map;
  }, [servers]);

  // One query per distinct attached server, shared by every account group
  // of that server. The observer indexes move with the attach list, so a
  // removed server drops its subscription and a re-attached one reuses the
  // same cache entry.
  const attachedServerIds = useMemo(() => {
    const ids: string[] = [];
    for (const entry of values.attached) {
      if (!ids.includes(entry.serverId)) ids.push(entry.serverId);
    }
    return ids;
  }, [values.attached]);
  const toolsQueries = useQueries({
    queries: attachedServerIds.map((serverId) => serverToolsQuery(serverId)),
  });
  const serverTools = new Map<string, ServerToolsEntry>();
  attachedServerIds.forEach((serverId, index) => {
    const query = toolsQueries[index];
    if (query === undefined) return;
    const tools = query.data?.tools ?? [];
    serverTools.set(serverId, {
      names: tools.map((tool) => tool.name),
      tools,
      loading: query.isPending,
      error: query.isError,
    });
  });
  const knownTools: Record<string, string[]> = {};
  for (const [serverId, entry] of serverTools) knownTools[serverId] = entry.names;

  const attachedKeys = new Set(values.attached.map(attachedGroupKey));
  // The picker lists connected accounts/servers not yet attached; a server
  // with no live snapshot has no tool count to show and is left out.
  const pickerOptions: AccountPickerOption[] = [];
  for (const server of servers) {
    if (server.toolCount === undefined) continue;
    const accounts = server.accounts ?? [];
    if (accounts.length > 1) {
      for (const account of accounts) {
        const key = `${server.id}:${account.id}`;
        if (attachedKeys.has(key)) continue;
        pickerOptions.push({
          value: `account:${account.id}`,
          testId: `vmcp-form-add-account-${account.id}`,
          label: `${server.name} — ${account.name} (${account.handle}) — ${server.toolCount} tools`,
          serverId: server.id,
          accountId: account.id,
        });
      }
    } else {
      if (attachedKeys.has(server.id)) continue;
      pickerOptions.push({
        value: `server:${server.id}`,
        testId: `vmcp-form-add-server-${server.id}`,
        label: `${server.name} — ${server.toolCount} tools`,
        serverId: server.id,
      });
    }
  }

  // Summary is summed across groups: an empty selection counts every tool.
  let exposed = 0;
  let total = 0;
  for (const attached of values.attached) {
    const names = knownTools[attached.serverId] ?? [];
    total += names.length;
    exposed += attached.selected.length === 0 ? names.length : attached.selected.length;
  }

  function setField<K extends "name" | "slug" | "description">(key: K, value: string): void {
    setLocalError(null);
    setValues((prev) => ({
      ...prev,
      [key]: value,
      slug: key === "name" && !slugTouched ? vmcpSlugify(value) : prev.slug,
    }));
  }

  function attachOption(value: string): void {
    const option = pickerOptions.find((item) => item.value === value);
    if (option === undefined) return;
    const next: AttachedServerState =
      option.accountId !== undefined && option.accountId.length > 0
        ? { serverId: option.serverId, accountId: option.accountId, selected: [] }
        : { serverId: option.serverId, selected: [] };
    const key = attachedGroupKey(next);
    setValues((prev) =>
      prev.attached.some((entry) => attachedGroupKey(entry) === key)
        ? prev
        : { ...prev, attached: [...prev.attached, next] },
    );
  }

  function removeGroup(key: string): void {
    setValues((prev) => ({
      ...prev,
      attached: prev.attached.filter((entry) => attachedGroupKey(entry) !== key),
    }));
  }

  function setSelected(key: string, selected: string[]): void {
    setValues((prev) => ({
      ...prev,
      attached: prev.attached.map((entry) =>
        attachedGroupKey(entry) === key ? { ...entry, selected } : entry,
      ),
    }));
  }

  function submit(): void {
    if (values.attached.length === 0) {
      setLocalError("Attach at least one server or account");
      return;
    }
    onSubmit(values, knownTools);
  }

  const endpointLine = `${endpointBase.replace(/\/+$/, "")}/mcp/${values.slug || "…"}`;
  const canSubmit = values.attached.length > 0 && !pending;

  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
      className="flex min-h-0 flex-1 flex-col"
      data-testid="vmcp-form"
    >
      <div className="flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto px-6 pb-4 pt-0">
        {error !== null && (
          <Alert variant="destructive" role="alert" data-testid="vmcp-form-error">
            {error}
          </Alert>
        )}

        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <Field label="Name">
            <input
              data-testid="vmcp-form-name"
              aria-label="Name"
              placeholder="Design and docs"
              value={values.name}
              autoFocus
              maxLength={64}
              onChange={(e) => setField("name", e.target.value)}
              className="h-10 w-full rounded-lg border border-line bg-glass px-3 text-[13px] text-ink outline-none placeholder:text-faint focus-visible:ring-2 focus-visible:ring-ring/40"
              required
            />
          </Field>
          <Field label="Slug" error={slugError ?? undefined}>
            <div
              className={cn(
                "flex h-10 items-center rounded-lg border bg-glass pl-3 focus-within:ring-2 focus-within:ring-ring/40",
                slugError !== null ? "border-destructive/60" : "border-line",
              )}
            >
              <span className="font-mono text-[13px] text-faint">/mcp/</span>
              <input
                data-testid="vmcp-form-slug"
                aria-label="Slug"
                placeholder="design"
                value={values.slug}
                aria-invalid={slugError !== null || undefined}
                onChange={(e) => {
                  setSlugTouched(true);
                  setField("slug", e.target.value);
                }}
                className="h-full min-w-0 flex-1 bg-transparent pr-3 font-mono text-[13px] text-ink outline-none placeholder:text-faint"
                required
              />
            </div>
          </Field>
        </div>
        <p
          className="-mt-1 font-mono text-[10px]/[14px] text-faint"
          data-testid="vmcp-form-endpoint"
          title={endpointLine}
        >
          {endpointLine}
        </p>

        <Field
          label="Description"
          counter={
            <span
              className={cn(
                "font-mono text-[11px]",
                values.description.length > 200 ? "text-destructive" : "text-faint",
              )}
              data-testid="vmcp-form-description-counter"
            >
              {values.description.length} / 200
            </span>
          }
        >
          <textarea
            data-testid="vmcp-form-description"
            aria-label="Description"
            placeholder="Optional description"
            value={values.description}
            rows={2}
            onChange={(e) => setField("description", e.target.value)}
            className="h-16 w-full resize-none rounded-lg border border-line bg-glass px-3 py-2 text-[13px] text-ink outline-none placeholder:text-faint focus-visible:ring-2 focus-visible:ring-ring/40"
          />
        </Field>

        <div>
          <div className="flex items-baseline justify-between gap-2">
            <span className="text-[13px]/[18px] font-medium text-label">Accounts</span>
            <span className="text-[11px]/[16px] text-faint">
              {values.attached.length} attached · one group per account
            </span>
          </div>
          {values.attached.length === 0 ? (
            <p
              className={localError !== null ? FIELD_ERROR_CLASS : "mt-1 text-[11px]/[16px] text-faint"}
              role={localError !== null ? "alert" : undefined}
              data-testid="vmcp-form-no-servers"
            >
              {localError ?? "Attach at least one server or account"}
            </p>
          ) : (
            <ul className="mt-1.5 flex flex-col gap-1.5" role="list" data-testid="vmcp-form-servers">
              {values.attached.map((entry) => {
                const server = serverById.get(entry.serverId);
                if (server === undefined) return null;
                const key = attachedGroupKey(entry);
                const account =
                  entry.accountId !== undefined
                    ? server.accounts?.find((item) => item.id === entry.accountId)
                    : undefined;
                return (
                  <AttachedServerRow
                    key={key}
                    server={server}
                    accountId={entry.accountId}
                    accountName={account?.name ?? entry.accountId}
                    accountHandle={account?.handle}
                    count={serverTools.get(entry.serverId)?.names.length}
                    disabled={pending}
                    canRemove={values.attached.length > 1}
                    onRemove={() => removeGroup(key)}
                  />
                );
              })}
            </ul>
          )}
          <div className="mt-2 flex items-center gap-2">
            {/* Shared `Select` (Radix), not a native `<select>`: the picker
                is a one-shot action, so it stays controlled-empty and the
                chosen account appears as an attached row above.
                It must be CONTROLLED at `""`, never `undefined`: an
                uncontrolled Radix Select commits its chosen item, keeps it
                rendered inside the (unmounted) content fragment, and
                reports that item as selected — with every account attached
                the next option then painted its check mark. */}
            <Select
              value=""
              disabled={pending || pickerOptions.length === 0}
              onValueChange={(value) => attachOption(value)}
            >
              <SelectTrigger
                data-testid="vmcp-form-add-server"
                aria-label="Add another server"
                className="h-8 min-h-8 w-auto gap-1.5 px-2 text-xs"
              >
                <SelectValue placeholder="+ Add another server" />
              </SelectTrigger>
              <SelectContent align="start">
                {pickerOptions.map((option) => (
                  <SelectItem
                    key={option.value}
                    value={option.value}
                    data-testid={option.testId}
                  >
                    {option.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        </div>

        <div>
          <div className="flex items-baseline justify-between gap-2">
            <span className="text-[13px]/[18px] font-medium text-label">Tool rules</span>
            <span
              className="font-mono text-[11px] text-faint"
              aria-live="polite"
              data-testid="vmcp-form-summary"
            >
              {exposed} of {total} selected
            </span>
          </div>
          <p className="mt-1 text-[11px]/[16px] text-faint">
            One group per account. Nothing checked in a group exposes every tool of that account.
          </p>
          <div className="mt-2 flex flex-col gap-2" data-testid="vmcp-form-groups">
            {values.attached.map((entry) => {
              const server = serverById.get(entry.serverId);
              const tools = serverTools.get(entry.serverId);
              if (server === undefined || tools === undefined) return null;
              const key = attachedGroupKey(entry);
              const account =
                entry.accountId !== undefined
                  ? server.accounts?.find((item) => item.id === entry.accountId)
                  : undefined;
              return (
                <AttachedServerGroup
                  key={key}
                  server={server}
                  accountId={entry.accountId}
                  accountName={account?.name ?? entry.accountId}
                  entry={tools}
                  selected={entry.selected}
                  disabled={pending}
                  onChange={(next) => setSelected(key, next)}
                />
              );
            })}
          </div>
        </div>
      </div>

      <div className="flex shrink-0 items-center justify-between gap-3 border-t border-white/10 px-6 py-3.5">
        <div className="flex items-center gap-2.5">
          <button
            type="button"
            role="switch"
            aria-checked={values.enabled}
            aria-label="Enable endpoint"
            data-testid="vmcp-form-enabled"
            disabled={pending}
            onClick={() => setValues((prev) => ({ ...prev, enabled: !prev.enabled }))}
            className="console-switch"
          >
            <span aria-hidden="true" />
          </button>
          <div className="leading-tight">
            <p className="text-xs/[16px] font-medium text-label">Enable endpoint</p>
            <p className="text-[10px]/[14px] text-faint">
              {values.enabled ? "Served at its endpoint on save." : "Saved, but serves nothing."}
            </p>
          </div>
        </div>
        <div className="flex items-center gap-2">
          <Button type="button" variant="outline" onClick={onClose} disabled={pending}>
            Cancel
          </Button>
          <Button
            type="submit"
            data-testid="vmcp-form-submit"
            disabled={!canSubmit}
            className="bg-ink text-black hover:bg-ink/90"
          >
            {pending ? "Saving…" : mode === "create" ? "Create endpoint" : "Save changes"}
          </Button>
        </div>
      </div>
    </form>
  );
}

