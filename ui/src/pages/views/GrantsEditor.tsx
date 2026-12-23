import { useMemo, useState } from "react";
import type { GrantGroup, VmcpRuleMode } from "../../api/virtual";
import { isExactToolName } from "../../api/virtual";
import { useServerTools } from "../../api/servers";
import { useVmcpPreview } from "../../api/virtual";
import { LoadingState } from "@/components/LoadingState";
import { ToolPicker, type PickerChip, type PickerTool } from "@/components/ToolPicker";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { VmcpServerOption } from "../../api/virtual";

/**
 * Per-key grants editor (plan 04 Task 3, picker Task 11).
 *
 * Grants are edited as GROUPS (`GrantGroup`): one per
 * (target, server scope). A server target scopes to that server in
 * the wire mapper; a VMCP target splits into one group per
 * contributing server (from the preview's `server_id`) plus an
 * unscoped legacy group. Seeded from `GET /api/virtual-keys/:id/grants`
 * by the page (`initialGroups`), so scoped grants and legacy globs
 * open exactly as stored; saving replaces the whole set.
 */

interface GrantGroupState extends GrantGroup {
  /** Which pattern list the picker currently edits; both sides persist. */
  activeMode: Exclude<VmcpRuleMode, never>;
  /** Stable React key (not serialized): index keys remount editors on removal. */
  clientId: string;
}

function blankGroup(): GrantGroupState {
  return {
    targetKind: "server",
    targetId: "",
    serverId: null,
    all: true,
    include: [],
    exclude: [],
    activeMode: "include",
    clientId: crypto.randomUUID(),
  };
}

function toGroupState(group: GrantGroup): GrantGroupState {
  return { ...group, activeMode: "include", clientId: crypto.randomUUID() };
}

function serverLabel(servers: VmcpServerOption[], id: string | null): string {
  if (id === null) return "All servers in VMCP (legacy-wide)";
  return servers.find((server) => server.id === id)?.name ?? id;
}

function ServerTargetGroupEditor({
  group,
  index,
  disabled,
  onChange,
}: {
  group: GrantGroupState;
  index: number;
  disabled: boolean;
  onChange: (patch: Partial<GrantGroupState>) => void;
}) {
  const toolsQuery = useServerTools(group.targetId.length > 0 ? group.targetId : null);
  return (
    <GroupBody
      group={group}
      index={index}
      disabled={disabled}
      onChange={onChange}
      tools={toolsQuery.data?.tools ?? []}
      stale={toolsQuery.data?.stale ?? false}
      loading={toolsQuery.isPending}
      error={toolsQuery.isError}
    />
  );
}

function VmcpTargetGroupEditor({
  group,
  servers,
  scopeOptions,
  index,
  disabled,
  onChange,
}: {
  group: GrantGroupState;
  servers: VmcpServerOption[];
  /** Member server ids of the selected VMCP, from its stored rules. */
  scopeOptions: ReadonlySet<string>;
  index: number;
  disabled: boolean;
  onChange: (patch: Partial<GrantGroupState>) => void;
}) {
  const previewQuery = useVmcpPreview(group.targetId.length > 0 ? group.targetId : null);
  const tools = useMemo<PickerTool[]>(() => {
    const all = previewQuery.data?.tools ?? [];
    const scoped =
      group.serverId === null
        ? all
        : all.filter((tool) => tool.server_id === group.serverId);
    return scoped.map((tool) => ({ name: tool.tool }));
  }, [previewQuery.data, group.serverId]);

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-2">
        <Label htmlFor={`grant-group-${index}-scope`}>Server scope</Label>
        <Select
          value={group.serverId ?? "__unscoped__"}
          disabled={disabled}
          onValueChange={(value) =>
            // Patterns were picked against the old scope's tools: reset
            // so a same-named tool on the new scope never inherits them.
            onChange({
              serverId: value === "__unscoped__" ? null : value,
              include: [],
              exclude: [],
              all: true,
            })
          }
        >
          <SelectTrigger
            id={`grant-group-${index}-scope`}
            data-testid={`grant-group-${index}-scope`}
            className="w-64"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="__unscoped__">All servers in VMCP (legacy-wide)</SelectItem>
            {servers
              .filter((server) => scopeOptions.has(server.id))
              .map((server) => (
                <SelectItem key={server.id} value={server.id}>
                  {server.name} ({server.slug})
                </SelectItem>
              ))}
          </SelectContent>
        </Select>
        {group.serverId !== null ? (
          <span className="text-xs text-muted">{serverLabel(servers, group.serverId)}</span>
        ) : null}
      </div>
      <GroupBody
        group={group}
        index={index}
        disabled={disabled}
        onChange={onChange}
        tools={tools}
        stale={
          group.serverId === null
            ? Object.values(previewQuery.data?.stale_by_server ?? {}).some(Boolean)
            : previewQuery.data?.stale_by_server[group.serverId] === true
        }
        loading={previewQuery.isPending}
        error={previewQuery.isError}
      />
    </div>
  );
}

function GroupBody({
  group,
  index,
  disabled,
  onChange,
  tools,
  stale,
  loading,
  error,
}: {
  group: GrantGroupState;
  index: number;
  disabled: boolean;
  onChange: (patch: Partial<GrantGroupState>) => void;
  tools: PickerTool[];
  stale: boolean;
  loading: boolean;
  error: boolean;
}) {
  const availableNames = new Set(tools.map((tool) => tool.name));
  const activePatterns = group.activeMode === "include" ? group.include : group.exclude;
  const otherPatterns = group.activeMode === "include" ? group.exclude : group.include;

  const chips: PickerChip[] = group.all
    ? []
    : activePatterns
        .filter(
          (pattern) =>
            pattern !== "*" && (!isExactToolName(pattern) || !availableNames.has(pattern)),
        )
        .map((pattern) => ({ pattern, mode: group.activeMode }));

  const selected = new Set(
    activePatterns.filter(
      (pattern) =>
        pattern !== "*" && isExactToolName(pattern) && availableNames.has(pattern),
    ),
  );

  function setActivePatterns(next: string[]): void {
    if (group.activeMode === "include") onChange({ include: next });
    else onChange({ exclude: next });
  }

  function toggleTool(name: string): void {
    if (activePatterns.includes(name)) {
      setActivePatterns(activePatterns.filter((pattern) => pattern !== name));
    } else {
      setActivePatterns([...activePatterns, name]);
    }
  }

  /** One state update for Select-all/Clear-visible (see ToolPicker). */
  function toggleTools(names: string[], checked: boolean): void {
    if (checked) {
      setActivePatterns([...activePatterns, ...names.filter((n) => !activePatterns.includes(n))]);
    } else {
      setActivePatterns(activePatterns.filter((p) => !names.includes(p)));
    }
  }

  function setAllTools(checked: boolean): void {
    if (checked) {
      onChange({ include: [...new Set([...group.include.filter((p) => p !== "*"), "*"])] });
    } else {
      onChange({ include: group.include.filter((p) => p !== "*") });
    }
  }

  const modeButtonClass = (mode: VmcpRuleMode): string =>
    `min-h-10 rounded-md border px-3 py-1.5 text-sm ${
      group.activeMode === mode
        ? "border-accent bg-accent/10 font-medium text-accent"
        : "border-line hover:bg-glass"
    }`;

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-3">
        <div className="flex items-center gap-2">
          <Checkbox
            id={`grant-group-${index}-all`}
            data-testid={`grant-group-${index}-all`}
            disabled={disabled}
            checked={group.all}
            onCheckedChange={(checked) =>
              checked === true
                ? onChange({ all: true, include: [], exclude: [] })
                : onChange({ all: false })
            }
          />
          <Label htmlFor={`grant-group-${index}-all`}>All tools</Label>
        </div>

        {!group.all ? (
          <>
            <div className="flex gap-1" role="group" aria-label="Grant mode">
              <button
                type="button"
                disabled={disabled}
                aria-pressed={group.activeMode === "include"}
                data-testid={`grant-group-${index}-mode-include`}
                className={modeButtonClass("include")}
                onClick={() => onChange({ activeMode: "include" })}
              >
                Include
              </button>
              <button
                type="button"
                disabled={disabled}
                aria-pressed={group.activeMode === "exclude"}
                data-testid={`grant-group-${index}-mode-exclude`}
                className={modeButtonClass("exclude")}
                onClick={() => onChange({ activeMode: "exclude" })}
              >
                Exclude
              </button>
            </div>
            {group.include.length > 0 && group.exclude.length > 0 ? (
              <Badge variant="warning" data-testid={`grant-group-${index}-mixed`}>
                Mixed rules
              </Badge>
            ) : null}
            <div className="flex items-center gap-2">
              <Checkbox
                id={`grant-group-${index}-all-tools`}
                data-testid={`grant-group-${index}-all-tools`}
                disabled={disabled}
                checked={group.include.includes("*")}
                onCheckedChange={(checked) => setAllTools(checked === true)}
              />
              <Label htmlFor={`grant-group-${index}-all-tools`}>All tools (include *)</Label>
            </div>
          </>
        ) : null}
        {stale ? (
          <Badge variant="warning" data-testid={`grant-group-${index}-stale`}>
            Stale snapshot
          </Badge>
        ) : null}
      </div>

      {!group.all ? (
        loading ? (
          <LoadingState variant="table" rows={2} data-testid={`grant-group-${index}-loading`} />
        ) : (
          <>
            <ToolPicker
              tools={tools}
              selected={selected}
              onToggle={toggleTool}
              onToggleMany={toggleTools}
              chips={chips}
              onRemoveChip={(pattern) =>
                setActivePatterns(activePatterns.filter((p) => p !== pattern))
              }
              disabled={disabled || (group.activeMode === "include" && group.include.includes("*"))}
              resetKey={`${group.clientId}:${group.targetKind}:${group.targetId}:${group.serverId ?? ""}`}
              testId={`grant-group-${index}-picker`}
              emptyHint={
                error
                  ? "Could not load this target's tools — existing patterns are kept as-is below."
                  : "No tools available for this scope yet."
              }
            />
            {otherPatterns.length > 0 ? (
              <p className="text-xs text-muted">
                {group.activeMode === "include" ? "Exclude" : "Include"} side also has{" "}
                {otherPatterns.length} pattern{otherPatterns.length === 1 ? "" : "s"} — switch
                mode to edit.
              </p>
            ) : null}
          </>
        )
      ) : null}
    </div>
  );
}

export function GrantsEditor({
  servers,
  vmcps,
  initialGroups,
  pending,
  onSave,
}: {
  servers: VmcpServerOption[];
  vmcps: VmcpServerOption[];
  /** Stored grants seeded by the page from `useKeyGrants` (D1). */
  initialGroups: GrantGroup[];
  pending: boolean;
  onSave: (groups: GrantGroup[]) => void;
}) {
  const [groups, setGroups] = useState<GrantGroupState[]>(() =>
    initialGroups.length > 0 ? initialGroups.map(toGroupState) : [blankGroup()],
  );

  const setGroup = (index: number, patch: Partial<GrantGroupState>) =>
    setGroups((prev) =>
      prev.map((group, i) => (i === index ? { ...group, ...patch } : group)),
    );

  const addGroup = () => setGroups((prev) => [...prev, blankGroup()]);
  const removeGroup = (index: number) =>
    setGroups((prev) => prev.filter((_, i) => i !== index));

  return (
    <form
      className="space-y-3"
      onSubmit={(e) => {
        e.preventDefault();
        onSave(
          groups.map((group) => ({
            targetKind: group.targetKind,
            targetId: group.targetId,
            serverId: group.serverId,
            all: group.all,
            include: group.include,
            exclude: group.exclude,
          })),
        );
      }}
    >
      <p className="text-xs text-muted" data-testid="grants-editor-hint">
        Grants only narrow visibility. Saving replaces this key&apos;s whole grant set — groups
        without a target are dropped, and a key with no grants sees no tools.
      </p>

      <div className="space-y-3">
        {groups.map((group, index) => {
          const options = group.targetKind === "server" ? servers : vmcps;
          return (
            <div
              key={group.clientId}
              className="space-y-2 rounded-md border border-line p-3"
              data-testid="grant-row"
            >
              <div className="flex flex-wrap items-end gap-2">
                <div>
                  <Label htmlFor={`grant-group-${index}-kind`}>Target kind</Label>
                  <Select
                    value={group.targetKind}
                    disabled={pending}
                    onValueChange={(value) =>
                      setGroup(index, {
                        targetKind: value as GrantGroup["targetKind"],
                        targetId: "",
                        serverId: null,
                        all: true,
                        include: [],
                        exclude: [],
                      })
                    }
                  >
                    <SelectTrigger
                      id={`grant-group-${index}-kind`}
                      data-testid="grant-target-kind"
                      className="mt-1 w-40"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="server">Server</SelectItem>
                      <SelectItem value="vmcp">Virtual MCP</SelectItem>
                    </SelectContent>
                  </Select>
                </div>
                <div className="min-w-44 flex-1">
                  <Label htmlFor={`grant-group-${index}-target`}>
                    {group.targetKind === "server" ? "Server" : "Virtual MCP"}
                  </Label>
                  <Select
                    value={group.targetId || undefined}
                    disabled={pending}
                    onValueChange={(value) =>
                      // New target = new tool universe: reset picked
                      // patterns instead of silently re-targeting them.
                      setGroup(index, {
                        targetId: value,
                        // VMCP switch clears the scope too: carrying the
                        // previous VMCP's server scope would silently
                        // re-target it (/ship Important).
                        serverId: group.targetKind === "server" ? value : null,
                        include: [],
                        exclude: [],
                        all: true,
                      })
                    }
                  >
                    <SelectTrigger
                      id={`grant-group-${index}-target`}
                      data-testid="grant-target"
                      className="mt-1 w-full"
                    >
                      <SelectValue
                        placeholder={
                          options.length === 0
                            ? `No ${group.targetKind === "server" ? "servers" : "virtual MCPs"} yet`
                            : "Select target…"
                        }
                      />
                    </SelectTrigger>
                    <SelectContent>
                      {options.map((option) => (
                        <SelectItem key={option.id} value={option.id}>
                          {option.name} ({option.slug})
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={pending}
                  data-testid="grant-remove"
                  className="text-red-700 hover:bg-red-50"
                  onClick={() => removeGroup(index)}
                >
                  Remove
                </Button>
              </div>

              {group.targetId.length === 0 ? (
                <p className="text-sm text-muted">Select a target to configure its tools.</p>
              ) : group.targetKind === "server" ? (
                <ServerTargetGroupEditor
                  group={group}
                  index={index}
                  disabled={pending}
                  onChange={(patch) => setGroup(index, patch)}
                />
              ) : (
                <VmcpTargetGroupEditor
                  group={group}
                  servers={servers}
                  scopeOptions={
                    new Set(
                      vmcps.find((vmcp) => vmcp.id === group.targetId)?.memberServerIds ?? [],
                    )
                  }
                  index={index}
                  disabled={pending}
                  onChange={(patch) => setGroup(index, patch)}
                />
              )}
            </div>
          );
        })}
      </div>

      <div className="flex gap-2">
        <Button type="button" variant="outline" data-testid="grant-add" onClick={addGroup}>
          Add grant
        </Button>
        <Button type="submit" data-testid="grants-save" disabled={pending}>
          {pending ? "Saving…" : "Save grants"}
        </Button>
      </div>
    </form>
  );
}
