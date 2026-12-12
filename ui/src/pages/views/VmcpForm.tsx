import { useState, type ReactNode } from "react";
import type {
  VmcpGroup,
  VmcpRuleMode,
  VmcpRuleRow,
  VmcpView,
} from "../../api/virtual";
import { groupsToVmcpInputs, isExactToolName } from "../../api/virtual";
import { useServerTools } from "../../api/servers";
import { LoadingState } from "@/components/LoadingState";
import { ToolPicker, type PickerChip } from "@/components/ToolPicker";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

/**
 * Create/edit form for a Virtual MCP (plan 04 Task 3, picker Task 11).
 *
 * Fields: slug, name, description (all optional on the wire — blanks
 * are omitted by `toVmcpInput`). Rules are edited as one GROUP per
 * upstream server (`VmcpGroup`): pick a server, then check the exact
 * tools to include/exclude from its live snapshot; non-exact legacy
 * globs (and names missing from the snapshot) stay visible as
 * removable chips so they round-trip untouched. Rules are saved
 * separately (`PUT /:id/tools`) after the VMCP itself exists, so the
 * form reports both pieces and the page persists them in order.
 *
 * The page-facing `onSubmit` shape is unchanged (`rules: VmcpRuleRow[]`)
 * — derived from the groups via the same mapper the save uses, so a
 * group-less page never needs to know about picker state.
 */
const hintClass = "mt-1 text-xs text-muted";

function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: ReactNode;
}) {
  return (
    <Label className="block">
      {label}
      <div className="mt-1">{children}</div>
      {hint && <span className={hintClass}>{hint}</span>}
    </Label>
  );
}

/** Minimal server shape the rules editor needs (id + display label). */
export interface VmcpServerOption {
  id: string;
  slug: string;
  name: string;
}

interface VmcpGroupState extends VmcpGroup {
  /** Which pattern list the picker currently edits; both sides persist. */
  activeMode: VmcpRuleMode;
  /** Stable React key (not serialized): index keys remount editors on removal. */
  clientId: string;
}

function blankGroup(): VmcpGroupState {
  return {
    serverId: "",
    include: [],
    exclude: [],
    activeMode: "include",
    clientId: crypto.randomUUID(),
  };
}

function toGroupState(group: VmcpGroup): VmcpGroupState {
  return { ...group, activeMode: "include", clientId: crypto.randomUUID() };
}

/** FormState for a brand-new VMCP. */
export function blankVmcpForm(): {
  slug: string;
  name: string;
  description: string;
  groups: VmcpGroup[];
} {
  return { slug: "", name: "", description: "", groups: [blankGroup()] };
}

/** FormState from a stored VMCP view (edit). Groups prefill from `tools`. */
export function formFromVmcp(vmcp: VmcpView): {
  slug: string;
  name: string;
  description: string;
  groups: VmcpGroup[];
} {
  const byServer = new Map<string, VmcpGroup>();
  for (const rule of vmcp.tools) {
    let group = byServer.get(rule.server_id);
    if (group === undefined) {
      group = { serverId: rule.server_id, include: [], exclude: [] };
      byServer.set(rule.server_id, group);
    }
    if (rule.mode === "include") group.include.push(rule.tool_pattern);
    else group.exclude.push(rule.tool_pattern);
  }
  return {
    slug: vmcp.slug,
    name: vmcp.name,
    description: vmcp.description ?? "",
    groups: byServer.size > 0 ? [...byServer.values()] : [blankGroup()],
  };
}

/** Groups → legacy rule rows for the page contract (same mapper as save). */
function groupsToRows(groups: VmcpGroupState[]): VmcpRuleRow[] {
  return groupsToVmcpInputs(groups).map((input) => ({
    serverId: input.server_id,
    toolPattern: input.tool_pattern,
    mode: input.mode,
  }));
}

function VmcpGroupEditor({
  group,
  servers,
  index,
  disabled,
  onChange,
  onRemove,
}: {
  group: VmcpGroupState;
  servers: VmcpServerOption[];
  index: number;
  disabled: boolean;
  onChange: (patch: Partial<VmcpGroupState>) => void;
  onRemove: () => void;
}) {
  const toolsQuery = useServerTools(group.serverId.length > 0 ? group.serverId : null);
  const available = toolsQuery.data?.tools ?? [];
  const availableNames = new Set(available.map((tool) => tool.name));

  const activePatterns = group.activeMode === "include" ? group.include : group.exclude;
  const otherPatterns = group.activeMode === "include" ? group.exclude : group.include;
  const allTools = group.include.includes("*");

  // Chips: patterns that cannot be checkboxes in the active list —
  // non-exact globs, or exact names absent from the snapshot. `*` is
  // the All-tools toggle state, never a chip. The inactive side's
  // patterns are not shown here (they belong to the other mode list).
  const chips: PickerChip[] = activePatterns
    .filter((pattern) => pattern !== "*" && (!isExactToolName(pattern) || !availableNames.has(pattern)))
    .map((pattern) => ({ pattern, mode: group.activeMode }));

  const selected = new Set(
    activePatterns.filter((pattern) => pattern !== "*" && isExactToolName(pattern) && availableNames.has(pattern)),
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
        : "border-line hover:bg-black/5"
    }`;

  return (
    <div className="space-y-2 rounded-md border border-line p-3" data-testid={`vmcp-group-${index}`}>
      <div className="flex flex-wrap items-end gap-2">
        <div className="min-w-44 flex-1">
          <Label htmlFor={`vmcp-group-${index}-server-input`}>Server</Label>
          <Select
            value={group.serverId || undefined}
            disabled={disabled}
            onValueChange={(value) =>
              // New server = new tool universe: reset picked patterns
              // instead of silently re-targeting them to this server.
              onChange({ serverId: value, include: [], exclude: [] })
            }
          >
            <SelectTrigger
              id={`vmcp-group-${index}-server-input`}
              data-testid="vmcp-rule-server"
              className="mt-1 w-full"
            >
              <SelectValue placeholder="Select a server…" />
            </SelectTrigger>
            <SelectContent>
              {servers.map((server) => (
                <SelectItem key={server.id} value={server.id}>
                  {server.name} ({server.slug})
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>

        <div className="flex gap-1" role="group" aria-label="Rule mode">
          <button
            type="button"
            disabled={disabled}
            aria-pressed={group.activeMode === "include"}
            data-testid={`vmcp-group-${index}-mode-include`}
            className={modeButtonClass("include")}
            onClick={() => onChange({ activeMode: "include" })}
          >
            Include
          </button>
          <button
            type="button"
            disabled={disabled}
            aria-pressed={group.activeMode === "exclude"}
            data-testid={`vmcp-group-${index}-mode-exclude`}
            className={modeButtonClass("exclude")}
            onClick={() => onChange({ activeMode: "exclude" })}
          >
            Exclude
          </button>
        </div>

        {group.include.length > 0 && group.exclude.length > 0 ? (
          <Badge variant="warning" data-testid={`vmcp-group-${index}-mixed`}>
            Mixed rules
          </Badge>
        ) : null}

        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={disabled}
          data-testid="vmcp-rule-remove"
          className="text-red-700 hover:bg-red-50"
          onClick={onRemove}
        >
          Remove
        </Button>
      </div>

      {group.serverId.length === 0 ? (
        <p className="text-sm text-muted">Select a server to pick its tools.</p>
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <div className="flex items-center gap-2">
              <Checkbox
                id={`vmcp-group-${index}-all`}
                data-testid={`vmcp-group-${index}-all`}
                disabled={disabled}
                checked={allTools}
                onCheckedChange={(checked) => setAllTools(checked === true)}
              />
              <Label htmlFor={`vmcp-group-${index}-all`}>All tools (include *)</Label>
            </div>
            {toolsQuery.data?.stale ? (
              <Badge variant="warning" data-testid={`vmcp-group-${index}-stale`}>
                Stale snapshot
              </Badge>
            ) : null}
          </div>

          {toolsQuery.isPending ? (
            <LoadingState variant="table" rows={2} data-testid={`vmcp-group-${index}-loading`} />
          ) : (
            <ToolPicker
              tools={available}
              selected={selected}
              onToggle={toggleTool}
              onToggleMany={toggleTools}
              chips={chips}
              onRemoveChip={(pattern) =>
                setActivePatterns(activePatterns.filter((p) => p !== pattern))
              }
              disabled={disabled || (group.activeMode === "include" && allTools)}
              testId={`vmcp-group-${index}-picker`}
              emptyHint={
                toolsQuery.isError
                  ? "No tool snapshot for this server yet — it is fetched when the server connects. Existing patterns below are kept as-is."
                  : "This server reports no tools in its snapshot."
              }
            />
          )}
          {otherPatterns.length > 0 ? (
            <p className="text-xs text-muted">
              {group.activeMode === "include" ? "Exclude" : "Include"} side also has{" "}
              {otherPatterns.length} pattern{otherPatterns.length === 1 ? "" : "s"} — switch mode
              to edit.
            </p>
          ) : null}
        </>
      )}
    </div>
  );
}

export function VmcpForm({
  initial,
  servers,
  submitLabel,
  pending,
  onSubmit,
}: {
  initial: { slug: string; name: string; description: string; groups: VmcpGroup[] };
  servers: VmcpServerOption[];
  submitLabel: string;
  pending: boolean;
  onSubmit: (form: {
    slug: string;
    name: string;
    description: string;
    rules: VmcpRuleRow[];
  }) => void;
}) {
  const [form, setForm] = useState(() => ({
    slug: initial.slug,
    name: initial.name,
    description: initial.description,
    groups: initial.groups.map(toGroupState),
  }));

  const set = <K extends keyof typeof form>(key: K, value: (typeof form)[K]) =>
    setForm((prev) => ({ ...prev, [key]: value }));

  const setGroup = (index: number, patch: Partial<VmcpGroupState>) =>
    setForm((prev) => ({
      ...prev,
      groups: prev.groups.map((group, i) => (i === index ? { ...group, ...patch } : group)),
    }));

  const addGroup = () => setForm((prev) => ({ ...prev, groups: [...prev.groups, blankGroup()] }));
  const removeGroup = (index: number) =>
    setForm((prev) => ({ ...prev, groups: prev.groups.filter((_, i) => i !== index) }));

  return (
    <form
      className="space-y-4"
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit({
          slug: form.slug,
          name: form.name,
          description: form.description,
          rules: groupsToRows(form.groups),
        });
      }}
    >
      <div className="grid gap-4 sm:grid-cols-2">
        <Field label="Slug" hint="Lowercase letters, digits, single hyphens (max 40).">
          <Input
            data-testid="vmcp-form-slug"
            placeholder="writing"
            value={form.slug}
            onChange={(e) => set("slug", e.target.value)}
            required
          />
        </Field>
        <Field label="Name">
          <Input
            data-testid="vmcp-form-name"
            placeholder="Writing stack"
            value={form.name}
            onChange={(e) => set("name", e.target.value)}
            required
          />
        </Field>
      </div>

      <Field label="Description">
        <Input
          data-testid="vmcp-form-description"
          placeholder="Optional description"
          value={form.description}
          onChange={(e) => set("description", e.target.value)}
        />
      </Field>

      <div>
        <p className="text-sm font-medium">Tool rules</p>
        <p className={hintClass}>
          One group per server. Check the tools to include or exclude from each server&apos;s live
          snapshot; include beats exclude for the same tool.
        </p>
        <div className="mt-2 space-y-3">
          {form.groups.map((group, index) => (
            <VmcpGroupEditor
              key={group.clientId}
              group={group}
              servers={servers}
              index={index}
              disabled={pending}
              onChange={(patch) => setGroup(index, patch)}
              onRemove={() => removeGroup(index)}
            />
          ))}
        </div>
        <Button
          type="button"
          variant="outline"
          size="sm"
          data-testid="vmcp-rule-add"
          className="mt-2"
          onClick={addGroup}
        >
          Add server group
        </Button>
      </div>

      <Button type="submit" data-testid="vmcp-form-submit" disabled={pending}>
        {pending ? "Saving…" : submitLabel}
      </Button>
    </form>
  );
}
