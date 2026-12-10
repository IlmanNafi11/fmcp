import { useState, type ReactNode } from "react";
import type { VmcpRuleMode, VmcpRuleRow, VmcpView } from "../../api/virtual";

/**
 * Create/edit form for a Virtual MCP (plan 04 Task 3).
 *
 * Fields: slug, name, description (all optional on the wire — blanks are
 * omitted by `toVmcpInput`). Rules editor: one row per
 * (server, pattern, include/exclude); the server select is fed from
 * `GET /api/mcp-servers` by the page and passed in as `servers`. Rules
 * are saved separately (`PUT /:id/tools`) after the VMCP itself exists,
 * so the form reports both pieces and the page persists them in order.
 *
 * Layout follows the plan-04 rule: labels wrap their controls; native
 * selects/inputs only. Every interactive element has a `data-testid`.
 */

const inputClass = "w-full rounded-md border border-line px-2 py-1.5 text-sm";
const labelClass = "block text-sm font-medium";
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
    <label className={labelClass}>
      {label}
      <div className="mt-1">{children}</div>
      {hint && <span className={hintClass}>{hint}</span>}
    </label>
  );
}

/** Minimal server shape the rules editor needs (id + display label). */
export interface VmcpServerOption {
  id: string;
  slug: string;
  name: string;
}

/** FormState for a brand-new VMCP. */
export function blankVmcpForm(): { slug: string; name: string; description: string; rules: VmcpRuleRow[] } {
  return { slug: "", name: "", description: "", rules: [blankRule()] };
}

export function blankRule(): VmcpRuleRow {
  return { serverId: "", toolPattern: "", mode: "include" };
}

/** FormState from a stored VMCP view (edit). Rules prefill from `tools`. */
export function formFromVmcp(vmcp: VmcpView): {
  slug: string;
  name: string;
  description: string;
  rules: VmcpRuleRow[];
} {
  return {
    slug: vmcp.slug,
    name: vmcp.name,
    description: vmcp.description ?? "",
    rules:
      vmcp.tools.length > 0
        ? vmcp.tools.map((rule) => ({
            serverId: rule.server_id,
            toolPattern: rule.tool_pattern,
            mode: rule.mode,
          }))
        : [blankRule()],
  };
}

export function VmcpForm({
  initial,
  servers,
  submitLabel,
  pending,
  onSubmit,
}: {
  initial: { slug: string; name: string; description: string; rules: VmcpRuleRow[] };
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
  const [form, setForm] = useState(initial);

  const set = <K extends keyof typeof form>(key: K, value: (typeof form)[K]) =>
    setForm((prev) => ({ ...prev, [key]: value }));

  const setRule = (index: number, patch: Partial<VmcpRuleRow>) =>
    setForm((prev) => ({
      ...prev,
      rules: prev.rules.map((rule, i) => (i === index ? { ...rule, ...patch } : rule)),
    }));

  const addRule = () => setForm((prev) => ({ ...prev, rules: [...prev.rules, blankRule()] }));
  const removeRule = (index: number) =>
    setForm((prev) => ({ ...prev, rules: prev.rules.filter((_, i) => i !== index) }));

  return (
    <form
      className="space-y-4"
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit(form);
      }}
    >
      <div className="grid gap-4 sm:grid-cols-2">
        <Field label="Slug" hint="Lowercase letters, digits, single hyphens (max 40).">
          <input
            data-testid="vmcp-form-slug"
            className={inputClass}
            placeholder="writing"
            value={form.slug}
            onChange={(e) => set("slug", e.target.value)}
            required
          />
        </Field>
        <Field label="Name">
          <input
            data-testid="vmcp-form-name"
            className={inputClass}
            placeholder="Writing stack"
            value={form.name}
            onChange={(e) => set("name", e.target.value)}
            required
          />
        </Field>
      </div>

      <Field label="Description">
        <input
          data-testid="vmcp-form-description"
          className={inputClass}
          placeholder="Optional description"
          value={form.description}
          onChange={(e) => set("description", e.target.value)}
        />
      </Field>

      <div>
        <p className="text-sm font-medium">Tool rules</p>
        <p className={hintClass}>
          Patterns are globs matched against raw tool names (`*`, `?`, `**`). Include beats
          exclude for the same tool.
        </p>
        <div className="mt-2 space-y-2">
          {form.rules.map((rule, index) => (
            <div key={index} className="flex flex-wrap items-end gap-2" data-testid="vmcp-rule-row">
              <label className={`${labelClass} min-w-40 flex-1`}>
                Server
                <select
                  data-testid="vmcp-rule-server"
                  className={`${inputClass} mt-1`}
                  value={rule.serverId}
                  onChange={(e) => setRule(index, { serverId: e.target.value })}
                >
                  <option value="">Select a server…</option>
                  {servers.map((server) => (
                    <option key={server.id} value={server.id}>
                      {server.name} ({server.slug})
                    </option>
                  ))}
                </select>
              </label>
              <label className={`${labelClass} min-w-36 flex-1`}>
                Tool pattern
                <input
                  data-testid="vmcp-rule-pattern"
                  className={`${inputClass} mt-1 font-mono`}
                  placeholder="echo_*"
                  value={rule.toolPattern}
                  onChange={(e) => setRule(index, { toolPattern: e.target.value })}
                />
              </label>
              <label className={labelClass}>
                Mode
                <select
                  data-testid="vmcp-rule-mode"
                  className={`${inputClass} mt-1`}
                  value={rule.mode}
                  onChange={(e) => setRule(index, { mode: e.target.value as VmcpRuleMode })}
                >
                  <option value="include">Include</option>
                  <option value="exclude">Exclude</option>
                </select>
              </label>
              <button
                type="button"
                data-testid="vmcp-rule-remove"
                className="rounded-md border border-line px-2 py-1.5 text-sm text-red-700 hover:bg-red-50"
                onClick={() => removeRule(index)}
              >
                Remove
              </button>
            </div>
          ))}
        </div>
        <button
          type="button"
          data-testid="vmcp-rule-add"
          className="mt-2 rounded-md border border-line px-2 py-1 text-sm hover:bg-black/5"
          onClick={addRule}
        >
          Add rule
        </button>
      </div>

      <button
        type="submit"
        data-testid="vmcp-form-submit"
        disabled={pending}
        className="rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-white disabled:opacity-50"
      >
        {pending ? "Saving…" : submitLabel}
      </button>
    </form>
  );
}
